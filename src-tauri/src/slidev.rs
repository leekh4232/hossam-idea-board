//! Slidev의 마크다운을 실제 슬라이드의 차례로 엮는다. 실행하지 않고 글로만 읽는다.
//!
//! 규칙은 공식 문서(sli.dev/guide/syntax, sli.dev/features/importing-slides)에서, 문서에 없는 세부는
//! 공개 소스(slidevjs/slidev의 packages/parser/src/core.ts, fs.ts)에서 확인해 옮겼다.
//! 설정(frontmatter)은 YAML 전체가 아니라 맨 바깥의 `이름: 값` 한 줄만 읽고, 그렇게 읽을 수 없으면 알린다.

use crate::folder::natural;
use crate::guard;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::rc::Rc;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

/// 서로를 여러 번 불러오는 파일에서 끝없이 늘어나지 않게 하는 한도. 재지 않고 정했다.
const MAX_SLIDES: usize = 1000;
const MAX_LOADS: usize = 500;
const MAX_CHARS: usize = 500_000;

#[derive(Default)]
struct Settings {
    src: Option<String>,
    layout: Option<String>,
    title: Option<String>,
    hidden: bool,
    /// 차례에 영향을 주는 설정을 읽지 못했다.
    unclear: bool,
}

/// 파일 안의 슬라이드 하나.
pub struct Parsed {
    /// 설정까지 든 원문.
    raw: String,
    pub content: String,
    pub title: String,
    settings: Settings,
}

impl Parsed {
    pub fn layout(&self) -> Option<&str> {
        self.settings.layout.as_deref()
    }
}

/// 발표에 나오는 슬라이드 하나.
#[derive(Clone)]
pub struct Slide {
    pub file: String,
    pub raw: String,
    pub content: String,
    pub title: String,
    pub layout: Option<String>,
}

pub struct Deck {
    pub slides: Vec<Slide>,
    /// 읽지 않았거나 읽지 못한 것.
    pub notes: Vec<String>,
    /// 읽은 파일. 한 번씩만 있다.
    pub files: Vec<String>,
}

/* ---------- 파일 하나 나누기 ---------- */

pub fn parse(text: &str) -> Vec<Parsed> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let mut slides = Vec::new();
    let (mut start, mut n, mut in_comment) = (0, 0, false);
    let mut cut = |start: &mut usize, end: usize| {
        if *start != end {
            slides.push(parse_slide(&lines[*start..end]));
            *start = end + 1;
        }
    };
    while n < lines.len() {
        let line = lines[n].trim_end();
        if in_comment {
            in_comment = ends_in_comment(lines[n], true);
        } else if line.starts_with("---") {
            cut(&mut start, n);
            // 바로 아래에 글이 있으면 설정이다. 닫는 줄까지가 다음 슬라이드의 앞부분이 된다.
            if line.as_bytes().get(3) != Some(&b'-') && lines.get(n + 1).is_some_and(|next| !next.trim().is_empty()) {
                start = n;
                n += 1;
                while n < lines.len() && lines[n].trim_end() != "---" {
                    n += 1;
                }
            }
        } else if let Some(fence) = fence_start(line) {
            // 닫히지 않은 코드 블록은 코드 블록으로 보지 않는다.
            n = (n + 1..lines.len()).find(|&end| fence_ends(lines[end], fence)).unwrap_or(n);
        } else {
            in_comment = ends_in_comment(lines[n], false);
        }
        n += 1;
    }
    if start < lines.len() {
        cut(&mut start, lines.len());
    }
    slides
}

/// 코드 블록을 여는 줄이면 들여쓰기까지 든 여는 표시.
pub fn fence_start(line: &str) -> Option<&str> {
    let body = line.trim_start();
    let indent = &line[..line.len() - body.len()];
    let mark = body.chars().next()?;
    let run = body.len() - body.trim_start_matches(mark).len();
    let opens = match mark {
        '`' => !body[run..].contains('`'),
        '~' => is_shallow(indent),
        _ => false,
    };
    (run >= 3 && opens).then(|| &line[..indent.len() + run])
}

fn is_shallow(indent: &str) -> bool {
    indent.len() <= 3 && indent.bytes().all(|c| c == b' ')
}

pub fn fence_ends(line: &str, opening: &str) -> bool {
    let fence = opening.trim_start();
    let indent = &opening[..opening.len() - fence.len()];
    let rest = if is_shallow(indent) {
        let body = line.trim_start_matches(' ');
        is_shallow(&line[..line.len() - body.len()]).then_some(body)
    } else {
        line.strip_prefix(indent)
    };
    let Some(run) = rest.map(str::trim_end) else { return false };
    run.len() >= fence.len() && run.chars().all(|c| fence.starts_with(c))
}

fn ends_in_comment(mut line: &str, mut inside: bool) -> bool {
    loop {
        let mark = if inside { "-->" } else { "<!--" };
        let Some(at) = line.find(mark) else { return inside };
        line = &line[at + mark.len()..];
        inside = !inside;
    }
}

/// 코드 블록 밖의 줄.
pub fn outside_code(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut outside = Vec::new();
    let mut n = 0;
    while n < lines.len() {
        match fence_start(lines[n]).and_then(|fence| (n + 1..lines.len()).find(|&end| fence_ends(lines[end], fence))) {
            Some(end) => n = end,
            None => outside.push(lines[n]),
        }
        n += 1;
    }
    outside
}

fn parse_slide(lines: &[&str]) -> Parsed {
    static YAML_BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^\s*```ya?ml(.*?)```").unwrap());
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").unwrap());
    let raw = lines.join("\n");
    let end = lines[0].starts_with("---").then(|| (1..lines.len()).find(|&n| lines[n].trim_end() == "---")).flatten();
    let (settings, content) = if let Some(end) = end {
        (read_settings(&lines[1..end]), lines[end + 1..].join("\n"))
    } else if let Some(found) = YAML_BLOCK.captures(&raw) {
        (read_settings(&found[1].lines().collect::<Vec<_>>()), raw[found[0].len()..].to_string())
    } else {
        (Settings::default(), raw.clone())
    };
    let mut content = content.trim();
    // 맨 끝의 주석은 발표 노트다.
    if let Some(note) = COMMENT.find_iter(content).last().filter(|note| note.end() == content.len()) {
        content = content[..note.start()].trim();
    }
    let title = settings.title.clone().or_else(|| heading(content)).unwrap_or_default();
    Parsed { content: content.to_string(), title, settings, raw }
}

fn heading(content: &str) -> Option<String> {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#+ (.*)$").unwrap());
    let mut in_comment = false;
    for line in outside_code(content) {
        let skip = in_comment;
        in_comment = ends_in_comment(line, in_comment);
        if let Some(found) = HEADING.captures(line).filter(|_| !skip) {
            return Some(found[1].split("<!--").next().unwrap_or_default().trim().to_string());
        }
    }
    None
}

fn read_settings(lines: &[&str]) -> Settings {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^["']?([\w-]+)["']?\s*:(?:\s+(.*))?$"#).unwrap());
    let mut settings = Settings::default();
    let first = lines.iter().map(|line| line.trim_start()).find(|line| !line.is_empty()).unwrap_or_default();
    // 설정 자리에 주석을 적으면 Slidev는 그 설정을 모두 버린다.
    if first.starts_with("<!--") {
        return settings;
    }
    settings.unclear = first.starts_with('{');
    let mut name = None;
    for line in lines {
        let Some(found) = LINE.captures(line) else { continue };
        let (key, value) = (&found[1], found.get(2).map_or("", |value| value.as_str()));
        if !["src", "layout", "title", "name", "hide", "disabled"].contains(&key) {
            continue;
        }
        let Some(value) = scalar(value) else {
            settings.unclear |= ["src", "hide", "disabled"].contains(&key);
            continue;
        };
        match key {
            "src" => settings.src = value,
            "layout" => settings.layout = value,
            "title" => settings.title = value,
            "name" => name = value,
            _ => settings.hidden |= value.is_some(),
        }
    }
    settings.title = settings.title.take().or(name);
    settings
}

/// 한 줄로 적은 값. 비었거나 거짓이면 Some(None), 여러 줄이나 묶음처럼 여기에서 읽지 않는 모양이면 None이다.
fn scalar(value: &str) -> Option<Option<String>> {
    let value = value.trim();
    if let Some(quote) = value.chars().next().filter(|c| ['"', '\''].contains(c)) {
        let (inside, rest) = value[1..].split_once(quote)?;
        let ends = rest.trim().is_empty() || rest.trim_start().starts_with('#');
        return ends.then(|| Some(inside.to_string()).filter(|inside| !inside.is_empty()));
    }
    if value.starts_with(['|', '>', '&', '*', '!', '{', '[']) {
        return None;
    }
    let value = if value.starts_with('#') { "" } else { value.split(" #").next().unwrap_or_default().trim_end() };
    let falsy = ["", "~", "0", "false", "False", "FALSE", "null", "Null", "NULL"].contains(&value);
    Some((!falsy).then(|| value.to_string()))
}

/* ---------- 불러온 파일까지 엮기 ---------- */

/// entry는 등록한 폴더 기준의 경로이고, read가 그 경로의 글을 준다. markdown은 별표로 불러올 때 견줄 파일의 목록이다.
pub fn weave(entry: &str, markdown: &[String], read: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<Deck, String> {
    let deck = Deck { slides: Vec::new(), notes: Vec::new(), files: Vec::new() };
    let mut weaver = Weaver { base: dir_of(entry), markdown, read, parsed: HashMap::new(), deck, loads: 0, chars: 0, full: false };
    weaver.load(entry, None, None, &[])?;
    let Weaver { mut deck, full, .. } = weaver;
    if full {
        deck.notes.push(format!("슬라이드가 많거나 서로를 여러 번 불러와 일부만 읽었습니다. 슬라이드 {MAX_SLIDES}장, 불러오기 {MAX_LOADS}번, 글 {MAX_CHARS}자까지 읽습니다. 이어질 자리가 실제와 다를 수 있습니다."));
    }
    deck.notes.extend(left_out(&deck.slides));
    Ok(deck)
}

struct Weaver<'a> {
    /// `/`로 시작하는 경로의 기준. 처음 여는 파일이 있는 폴더다.
    base: &'a str,
    markdown: &'a [String],
    read: &'a mut dyn FnMut(&str) -> Result<String, String>,
    parsed: HashMap<String, Rc<Vec<Parsed>>>,
    deck: Deck,
    loads: usize,
    chars: usize,
    full: bool,
}

impl Weaver<'_> {
    /// layout은 불러온 쪽의 설정이며 불러온 파일의 것보다 앞선다. chain은 여기까지 오면서 연 파일이다.
    fn load(&mut self, file: &str, range: Option<&str>, layout: Option<&str>, chain: &[String]) -> Result<(), String> {
        self.loads += 1;
        if self.loads > MAX_LOADS || self.deck.slides.len() >= MAX_SLIDES {
            self.full = true;
            return Ok(());
        }
        let slides = match self.parsed.get(file) {
            Some(slides) => slides.clone(),
            None => {
                let text = (self.read)(file)?;
                self.chars += text.chars().count();
                if self.chars > MAX_CHARS {
                    self.full = true;
                    return Ok(());
                }
                let slides = Rc::new(parse(&text));
                self.parsed.insert(file.into(), slides.clone());
                self.deck.files.push(file.into());
                slides
            }
        };
        let wanted = numbers(slides.len(), range);
        if wanted.is_empty() && !slides.is_empty() {
            self.deck.notes.push(format!("「{file}」에서 고른 번호({})의 슬라이드가 없습니다.", range.unwrap_or_default()));
        }
        for n in wanted {
            self.put(file, n, &slides[n - 1], layout, chain);
        }
        Ok(())
    }

    fn put(&mut self, file: &str, n: usize, slide: &Parsed, layout: Option<&str>, chain: &[String]) {
        let settings = &slide.settings;
        if settings.unclear {
            self.deck.notes.push(format!("「{file}」의 {n}번째 슬라이드에는 앱이 읽지 못하는 모양의 설정이 있어, 차례가 실제와 다를 수 있습니다."));
        }
        if settings.hidden {
            return;
        }
        let layout = layout.or(settings.layout.as_deref());
        let Some(src) = &settings.src else {
            if self.deck.slides.len() >= MAX_SLIDES {
                self.full = true;
                return;
            }
            let Parsed { raw, content, title, .. } = slide;
            self.deck.slides.push(Slide {
                file: file.into(),
                raw: raw.trim().into(),
                content: content.clone(),
                title: title.clone(),
                layout: layout.map(String::from),
            });
            return;
        };
        let mut parts = src.split('#');
        let (path, range) = (parts.next().unwrap_or_default().replace('\\', "/"), parts.next());
        let targets = match path.strip_prefix('/') {
            Some(path) => join(self.base, path),
            None => join(dir_of(file), &path),
        };
        let targets = targets.and_then(|target| if target.contains(['*', '?', '[', '{']) { self.matching(&target, file) } else { Ok(vec![target]) });
        let targets = targets.unwrap_or_else(|reason| {
            self.deck.notes.push(format!("「{file}」이 불러오는 「{src}」을 읽지 않았습니다. {reason}"));
            Vec::new()
        });
        let below: Vec<String> = chain.iter().cloned().chain([file.to_string()]).collect();
        for target in targets {
            let read = if below.contains(&target) {
                Err("서로를 불러와 돌고 돕니다.".into())
            } else if !is_markdown(&target) {
                Err("MD 파일만 읽습니다.".into())
            } else {
                self.load(&target, range, layout, &below)
            };
            if let Err(reason) = read {
                self.deck.notes.push(format!("「{file}」이 불러오는 「{target}」을 읽지 않았습니다. {reason}"));
            }
        }
    }

    /// 별표처럼 여러 파일을 가리키는 모양에 맞는 파일. 불러오는 파일 자신은 뺀다.
    fn matching(&self, pattern: &str, from: &str) -> Result<Vec<String>, String> {
        let whole = |text: &str| text.nfc().collect::<String>();
        let pattern = glob(&whole(pattern)).ok_or("파일을 고르는 모양을 읽지 못했습니다.")?;
        let mut found: Vec<String> = self.markdown.iter().filter(|path| *path != from && pattern.is_match(&whole(path))).cloned().collect();
        if found.is_empty() {
            return Err("맞는 MD 파일이 없습니다.".into());
        }
        found.sort_by(|a, b| natural(a, b));
        Ok(found)
    }
}

pub fn is_markdown(path: &str) -> bool {
    let path = path.to_lowercase();
    path.ends_with(".md") || path.ends_with(".markdown")
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// 등록한 폴더 안의 경로로 합친다. 밖으로 나가거나 읽지 않는 이름을 지나면 그 까닭이다.
fn join(dir: &str, path: &str) -> Result<String, String> {
    let mut names: Vec<&str> = dir.split('/').filter(|name| !name.is_empty()).collect();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." => {
                names.pop().ok_or("등록한 폴더 밖의 파일입니다.")?;
            }
            name => match guard::excluded(OsStr::new(name)) {
                Some(reason) => return Err(reason),
                None => names.push(name),
            },
        }
    }
    Ok(names.join("/"))
}

/// `2,5-7`이나 `3-`에서 고른 번호. 없으면 모두다. 읽을 수 없는 부분은 Slidev처럼 건너뛴다.
fn numbers(total: usize, range: Option<&str>) -> Vec<usize> {
    let range = range.unwrap_or_default();
    if ["", "all", "*"].contains(&range) {
        return (1..=total).collect();
    }
    let mut picked = BTreeSet::new();
    for part in range.split([',', ';']) {
        let (first, last) = match part.split_once('-') {
            Some((first, last)) => (first.trim().parse().ok(), if last.trim().is_empty() { Some(total) } else { last.trim().parse().ok() }),
            None => (part.trim().parse().ok(), part.trim().parse().ok()),
        };
        if let (Some(first @ 1..), Some(last)) = (first, last) {
            picked.extend(first..=total.min(last));
        }
    }
    picked.into_iter().collect()
}

fn glob(pattern: &str) -> Option<Regex> {
    let mut regex = String::from("^");
    let mut rest = pattern;
    let mut depth = 0;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '*' if rest.starts_with("*/") => {
                regex.push_str("(?:[^/]+/)*");
                rest = &rest[2..];
            }
            '*' => regex.push_str("[^/]*"),
            '?' => regex.push_str("[^/]"),
            '[' => {
                let (inside, after) = rest.split_once(']')?;
                let (not, inside) = inside.strip_prefix(['!', '^']).map_or(("", inside), |inside| ("^", inside));
                let inside: String = inside.chars().flat_map(|c| if c == '-' { vec![c] } else { regex::escape(&c.to_string()).chars().collect() }).collect();
                regex.push_str(&format!("[{not}{inside}]"));
                rest = after;
            }
            '{' => {
                regex.push_str("(?:");
                depth += 1;
            }
            '}' if depth > 0 => {
                regex.push(')');
                depth -= 1;
            }
            ',' if depth > 0 => regex.push('|'),
            c => regex.push_str(&regex::escape(&c.to_string())),
        }
    }
    regex.push('$');
    Regex::new(&regex).ok()
}

/// 이름을 부를 수 있는 컴포넌트. Slidev에 늘 있는 v-click 같은 것은 뺀다.
pub fn components(slides: &[Slide]) -> BTreeSet<String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<([A-Z][A-Za-z0-9]*|[a-z][a-z0-9]*(?:-[a-z0-9]+)+)\b").unwrap());
    let mut names = BTreeSet::new();
    for line in slides.iter().flat_map(|slide| outside_code(&slide.content)) {
        names.extend(NAME.captures_iter(line).map(|found| found[1].to_string()).filter(|name| !name.starts_with("v-")));
    }
    names
}

/// MD가 아니어서 읽지 않은 참조를 알린다.
fn left_out(slides: &[Slide]) -> Vec<String> {
    let lines: Vec<&str> = slides.iter().flat_map(|slide| outside_code(&slide.content)).collect();
    let count = |marks: &[&str]| lines.iter().filter(|line| marks.iter().any(|mark| line.contains(mark))).count();
    let (snippets, images) = (count(&["<<<"]), count(&["![", "<img"]));
    let names: Vec<String> = components(slides).into_iter().collect();
    let mut notes = Vec::new();
    if snippets > 0 {
        notes.push(format!("코드 조각을 불러오는 줄 {snippets}개의 코드는 읽지 않았습니다."));
    }
    if images > 0 {
        notes.push(format!("그림이 든 줄 {images}개의 그림은 읽지 않았습니다."));
    }
    if !names.is_empty() {
        notes.push(format!("컴포넌트의 내용은 읽지 않았습니다: {}", names.join(", ")));
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weave_all(files: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
        let markdown: Vec<String> = files.iter().map(|(path, _)| path.to_string()).collect();
        let mut read = |path: &str| files.iter().find(|(name, _)| *name == path).map(|(_, text)| text.to_string()).ok_or("없음".to_string());
        let deck = weave(files[0].0, &markdown, &mut read).unwrap();
        (deck.slides.into_iter().map(|slide| slide.title).collect(), deck.notes)
    }

    #[test]
    fn separators_in_code_comments_and_settings_are_not_slides() {
        let text = "---\ntheme: seriph\ntitle: 처음\n---\n\n# 가\n\n---\nlayout: center\n---\n\n# 나\n\n```md\n---\n# 아님\n---\n```\n\n<!--\n---\n노트\n-->\n\n---\n\n```yaml\nlayout: quote\n```\n\n# 다";
        let slides = parse(text);
        let seen: Vec<(&str, Option<&str>)> = slides.iter().map(|slide| (slide.title.as_str(), slide.layout())).collect();
        assert_eq!(seen, [("처음", None), ("나", Some("center")), ("다", Some("quote"))]);
        assert!(slides[1].content.ends_with("```"), "노트는 내용에서 뺀다");
    }

    #[test]
    fn imports_ranges_hidden_slides_and_loops_follow_slidev() {
        let (titles, notes) = weave_all(&[
            ("deck/slides.md", "# 1\n\n---\nsrc: ./pages/a.md#2,3-9 # 일부\n---\n\n무시할 글\n\n---\nhide: true\n---\n\n# 숨김\n\n---\nsrc: /pages/b.md\n---\n\n---\nsrc: ./pages/c*.md\n---\n\n---\n\n# 끝"),
            ("deck/pages/a.md", "# a1\n\n---\n\n# a2\n\n---\ndisabled: true\n---\n\n# a3\n\n---\n\n# a4"),
            ("deck/pages/b.md", "# b1\n\n---\nsrc: ../slides.md\n---\n\n---\nsrc: ../../../밖.md\n---\n\n---\nsrc: ../node_modules/x.md\n---"),
            ("deck/pages/c10.md", "# c10"),
            ("deck/pages/c2.md", "# c2"),
        ]);
        assert_eq!(titles, ["1", "a2", "a4", "b1", "c2", "c10", "끝"]);
        assert_eq!(notes.len(), 3, "{notes:?}");
    }

    #[test]
    fn a_pattern_matches_names_whose_korean_is_taken_apart() {
        let name = "deck/\u{1112}\u{116c}\u{110b}\u{1174}1.md";
        let (titles, _) = weave_all(&[("deck/slides.md", "# 1\n\n---\nsrc: ./회의*.md\n---"), (name, "# 안")]);
        assert_eq!(titles, ["1", "안"]);
    }
}
