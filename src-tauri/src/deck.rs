//! 등록한 폴더의 Slidev 슬라이드를 차례대로 읽고, 이어질 슬라이드의 초안을 받는다. 원본은 고치지 않는다.
//!
//! 보낼 것은 plan_deck이 정해 화면에 보이고, 화면에 보인 그대로일 때만 보낸다.
//! 만들기(make.rs)와 달리 AI가 마크다운을 쓰므로, 원본에 없는 컴포넌트와 실행되거나 원격에서 불러오는 것은 앱이 글자로 바꾼다.

use crate::ai::{self, tidy, Ai, Failure, Job, IMPORTED_PROMPT};
use crate::evidence::{self, Budget, Passage};
use crate::folder::{self, place, Folder};
use crate::guard;
use crate::make;
use crate::past::hide_secrets;
use crate::read::{visible, Who};
use crate::slidev::{self, Slide};
use crate::source::{name_for, read_whole};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

/// 제한 시간은 만들기와 같게 두었고 이 일로 재지는 않았다.
pub const CONTINUING: Job = Job {
    prompt: include_str!("deck-prompt.md"),
    schema: include_str!("deck-schema.json"),
    schema_file: "deck-schema.json",
    system_prompt: "너는 이미 있는 발표 자료에 이어질 슬라이드를 쓰는 편집자다.",
    claude_model: "claude-sonnet-5-6",
    codex_model: "gpt-6.2-sol",
    timeout: Duration::from_secs(90),
};
/// 이어 쓸 슬라이드에서 온 글의 표시. 자료의 번호가 들어갈 자리에 적는다.
pub const DECK: &str = "deck";
/// 제목의 차례, 마지막 몇 장, 관련된 앞 슬라이드에 나눠 쓰는 글자 수. 합쳐 8,000자이고 만들기의 나머지 4,000자는 보드와 자료의 몫이다.
const OUTLINE_CHARS: usize = 2000;
const TAIL_CHARS: usize = 4000;
const TAIL: usize = 3;
const RELATED: Budget = Budget { chars: 2000, pieces: 3 };
/// 제목의 차례를 줄일 때도 남기는 첫머리.
const OUTLINE_HEAD: usize = 5;
const MOST: usize = 12;
const MAX_MARKDOWN: usize = 4000;

/// 화면에 보여 준 것. 보내기 직전에 이것과 견주고 파일의 자리를 다시 본다.
#[derive(Clone)]
struct Ready {
    topic: String,
    root: String,
    files: Vec<String>,
    passages: Vec<Passage>,
    known: Known,
}

#[derive(Default)]
pub struct Planned(Mutex<Option<Ready>>);

/// 이어진 슬라이드가 어느 파일에서 왔는지.
#[derive(Serialize)]
struct Part {
    file: String,
    first: usize,
    last: usize,
}

#[derive(Serialize)]
pub struct Plan {
    count: usize,
    last: String,
    parts: Vec<Part>,
    notes: Vec<String>,
    passages: Vec<Passage>,
}

/// file은 처음 여는 파일의 번호다. title과 wanted(이어서 다룰 내용)는 관련된 앞 슬라이드를 고르는 데만 쓴다.
#[tauri::command(async)]
pub fn plan_deck(app: AppHandle, topic: String, id: String, file: u32, title: String, wanted: String) -> Result<Plan, String> {
    let folder = folder::load(&app, &topic, &id)?;
    let entry = folder.file(file)?.path.clone();
    let (slides, mut notes, files) = read_deck(&folder, &entry)?;
    let Some(end) = slides.last() else {
        return Err("보이는 슬라이드가 없어 이어 쓸 자리를 찾지 못했습니다.".into());
    };
    let last = name_of(slides.len(), end);
    let known = Known::of(&slides);
    let passages = choose(&entry, &slides, &known, &[(&wanted, 3.0), (&title, 1.0), (&end.title, 1.0)], &mut notes);
    let mut parts: Vec<Part> = Vec::new();
    for (slide, n) in slides.iter().zip(1..) {
        match parts.last_mut().filter(|part| part.file == slide.file) {
            Some(part) => part.last = n,
            None => parts.push(Part { file: slide.file.clone(), first: n, last: n }),
        }
    }
    let ready = Ready { topic, root: folder.root, files, passages: passages.clone(), known };
    *app.state::<Planned>().0.lock().unwrap() = Some(ready);
    Ok(Plan { count: slides.len(), last, parts, notes, passages })
}

fn read_deck(folder: &Folder, entry: &str) -> Result<(Vec<Slide>, Vec<String>, Vec<String>), String> {
    let root = Path::new(&folder.root);
    // 별표로 불러오는 파일은 지금 폴더에 있는 것에서 찾는다.
    let walk = folder::walk(root)?;
    let markdown: Vec<String> = walk.files.into_iter().map(|(path, _, _)| path).filter(|path| slidev::is_markdown(path)).collect();
    let mut read = |path: &str| read_whole(&place(&folder.root, path), root);
    let deck = slidev::weave(entry, &markdown, &mut read)?;
    let mut notes = deck.notes;
    if walk.cut {
        notes.push("폴더가 커서 일부만 살폈습니다. 별표(*)로 불러오는 파일이 빠졌을 수 있습니다.".into());
    }
    Ok((deck.slides, notes, deck.files))
}

fn name_of(n: usize, slide: &Slide) -> String {
    let title = tidy(&hide_secrets(&slide.title), 60);
    if title.is_empty() { format!("{n}번 슬라이드(제목 없음)") } else { format!("{n}번 슬라이드 「{title}」") }
}

/// 보낼 글을 고른다. 줄이거나 뺀 것은 notes에 적는다.
fn choose(entry: &str, slides: &[Slide], known: &Known, about: &[(&str, f64)], notes: &mut Vec<String>) -> Vec<Passage> {
    let passage = |n: usize, why: &str, text: String| Passage {
        source: DECK.into(),
        name: name_for(&slides[n].file),
        place: format!("{}, {why}", name_of(n + 1, &slides[n])),
        text,
        who: None,
    };
    let texts: Vec<String> = slides.iter().map(|slide| hide_secrets(&slide.raw)).collect();
    let mut tail = Vec::new();
    let mut left = TAIL_CHARS;
    for n in (0..slides.len()).rev().take(TAIL) {
        let size = texts[n].chars().count();
        if size > left && tail.is_empty() {
            notes.push(format!("마지막 슬라이드가 길어 앞의 {TAIL_CHARS}자만 넣었습니다."));
        } else if size > left {
            notes.push(format!("마지막 {TAIL}장의 원문이 {TAIL_CHARS}자를 넘어 {}장만 넣었습니다.", tail.len()));
            break;
        }
        tail.push(passage(n, "마지막 부분", texts[n].chars().take(left).collect()));
        left = left.saturating_sub(size);
    }
    tail.reverse();
    let before = slides.len() - tail.len();
    let earlier: Vec<Passage> = (0..before).map(|n| passage(n, "관련된 앞 슬라이드", texts[n].clone())).collect();
    let mut related = evidence::related(&earlier, about, &RELATED);
    related.sort_unstable();
    let outline = Passage {
        source: DECK.into(),
        name: name_for(entry),
        place: format!("전체 {}장의 제목 차례", slides.len()),
        text: outline(slides, known, notes),
        who: None,
    };
    [outline].into_iter().chain(related.into_iter().map(|n| earlier[n].clone())).chain(tail).collect()
}

fn outline(slides: &[Slide], known: &Known, notes: &mut Vec<String>) -> String {
    let mut lines: Vec<String> = slides.iter().zip(1..).map(|(slide, n)| name_of(n, slide)).collect();
    let mut size: usize = lines.iter().map(|line| line.chars().count() + 1).sum();
    let mut cut = 0;
    while size > OUTLINE_CHARS && lines.len() > OUTLINE_HEAD + cut {
        size -= lines[OUTLINE_HEAD + cut].chars().count() + 1;
        cut += 1;
    }
    if cut > 0 {
        let gap = format!("({}번부터 {}번까지는 줄임)", OUTLINE_HEAD + 1, OUTLINE_HEAD + cut);
        notes.push(format!("제목의 차례가 길어 {}번부터 {}번까지의 제목을 뺐습니다.", OUTLINE_HEAD + 1, OUTLINE_HEAD + cut));
        lines.splice(OUTLINE_HEAD..OUTLINE_HEAD + cut, [gap]);
    }
    let list = |names: &BTreeSet<String>| names.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
    lines.push(format!("쓰인 레이아웃: {}", list(&known.layouts)));
    if !known.components.is_empty() {
        lines.push(format!("쓰인 컴포넌트: {}", list(&known.components)));
    }
    lines.join("\n")
}

/* ---------- 초안 받기 ---------- */

#[derive(Serialize, Deserialize)]
struct NewSlide {
    layout: String,
    markdown: String,
    notes: String,
    basis: Vec<i64>,
    /// 보낸 글에 없는 내용을 AI가 더했다.
    suggested: bool,
    undecided: bool,
}

#[derive(Deserialize)]
struct RawDeck {
    title: String,
    slides: Vec<NewSlide>,
}

#[derive(Serialize)]
pub struct MadeDeck {
    title: String,
    slides: Vec<NewSlide>,
    /// 앱이 바꾼 것.
    changed: Vec<String>,
}

#[tauri::command]
pub async fn continue_deck(
    app: AppHandle,
    planned: State<'_, Planned>,
    ai: Ai,
    call: u64,
    topic: String,
    title: String,
    passages: Vec<Passage>,
    undecided: Vec<String>,
) -> Result<MadeDeck, Failure> {
    let ready = planned.0.lock().unwrap().clone().filter(|ready| ready.topic == topic);
    let ready = ready.ok_or_else(|| "이어 쓸 슬라이드를 다시 읽어 주세요.".to_string())?;
    if !passages.iter().any(|passage| passage.source == DECK) {
        return Err("이어 쓸 슬라이드의 글을 모두 빼서 보내지 않았습니다.".to_string().into());
    }
    make::check_sent(&app, &topic, ai, &passages, &ready.passages)?;
    for file in &ready.files {
        guard::resolve_in(Path::new(&ready.root), &place(&ready.root, file))?;
    }
    let request = json!({ "topic": title, "evidence": evidence::numbered(&passages), "undecided": undecided });
    let more = if passages.iter().any(|passage| passage.who.is_some()) { IMPORTED_PROMPT } else { "" };
    let RawDeck { title, mut slides } = ai::ask(app, &CONTINUING, more.into(), ai, call, request).await?;
    slides.truncate(MOST);
    slides.retain(|slide| !slide.markdown.trim().is_empty());
    if slides.is_empty() {
        return Err(format!("{}가 이어질 슬라이드를 주지 않았습니다.", ai.label()).into());
    }
    let mut changed = Vec::new();
    for (slide, n) in slides.iter_mut().zip(1..) {
        tidy_slide(slide, n, &passages, &ready.known, &mut changed);
    }
    Ok(MadeDeck { title: tidy(&title, 80), slides, changed })
}

/// 보내지 않은 번호와 과거의 AI 제안에 기댄 번호는 근거로 치지 않는다. 남은 근거가 없으면 AI의 제안이다.
fn tidy_slide(slide: &mut NewSlide, n: usize, sent: &[Passage], known: &Known, changed: &mut Vec<String>) {
    let numbers = evidence::known(&slide.basis, sent.len());
    let from_ai = |n: &i64| sent[*n as usize - 1].who == Some(Who::Ai);
    slide.suggested |= numbers.is_empty() || numbers.iter().any(from_ai);
    slide.basis = numbers.into_iter().filter(|n| !from_ai(n)).collect();
    if !known.layouts.contains(&slide.layout) {
        if !slide.layout.is_empty() {
            changed.push(format!("{n}번째 장: 원본에 없는 레이아웃 「{}」 대신 default를 넣음", tidy(&slide.layout, 40)));
        }
        slide.layout = "default".into();
    }
    if slide.markdown.chars().count() > MAX_MARKDOWN {
        changed.push(format!("{n}번째 장: {MAX_MARKDOWN}자를 넘는 뒷부분을 자름"));
        slide.markdown = slide.markdown.chars().take(MAX_MARKDOWN).collect();
    }
    let given = visible(slide.markdown.trim());
    slide.markdown = known.clean(&given);
    if slide.markdown.replace("\n\n", "\n") != given.replace("\n\n", "\n") {
        changed.push(format!("{n}번째 장: 실행되거나 원본에 없는 컴포넌트, 그림, 주소일 수 있는 것을 글자로 바꿈"));
    }
    let notes: String = visible(slide.notes.trim()).chars().take(MAX_MARKDOWN).collect();
    slide.notes = plain_marks(&notes.replace('<', "&lt;").replace('>', "&gt;"));
}

/// 앱이 붙이는 〔근거〕 표시와 섞이지 않게 한다.
fn plain_marks(text: &str) -> String {
    text.replace('〔', "[").replace('〕', "]")
}

/* ---------- 받은 마크다운에서 실행될 것 빼기 ---------- */

/// 원본에 쓰인 것. 이어질 슬라이드에도 이것만 쓴다.
#[derive(Clone)]
struct Known {
    layouts: BTreeSet<String>,
    components: BTreeSet<String>,
    /// 태그의 글자 그대로와, 그림의 주소.
    tags: BTreeSet<String>,
    images: BTreeSet<String>,
}

/// 원본에 있어도 새로 쓰지 않는 태그. 실행되거나, 뒤의 글을 삼키거나, 밖에서 불러올 수 있다.
const BANNED: [&str; 19] = [
    "script", "style", "iframe", "object", "embed", "link", "meta", "base", "svg", "math", "pre", "textarea", "template",
    "form", "input", "video", "audio", "source", "title",
];
const PLAIN: [&str; 13] = ["br", "div", "span", "p", "b", "i", "strong", "em", "small", "sub", "sup", "v-click", "v-clicks"];
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^</?([A-Za-z][A-Za-z0-9-]*)((?:[^<>"']|"[^"]*"|'[^']*')*)>"#).unwrap());
static IMAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!\[(?:[^\]]*\]\(([^)]*)\))?").unwrap());

#[derive(PartialEq)]
enum Fate {
    Keep,
    /// 코드로 보이는 자리에서는 그대로 둔다.
    Unknown,
    Danger,
}

impl Known {
    fn of(slides: &[Slide]) -> Self {
        static SIMPLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w-]+$").unwrap());
        let layouts = slides.iter().filter_map(|slide| slide.layout.clone()).filter(|layout| SIMPLE.is_match(layout));
        let layouts = layouts.chain(["default".to_string()]).collect();
        let (mut tags, mut images) = (BTreeSet::new(), BTreeSet::new());
        for slide in slides {
            let text = slidev::outside_code(&slide.content).join("\n");
            tags.extend(text.match_indices('<').filter_map(|(at, _)| Some(TAG.find(&text[at..])?.as_str().to_string())));
            images.extend(IMAGE.captures_iter(&text).filter_map(|found| Some(found.get(1)?.as_str().to_string())));
        }
        Self { layouts, components: slidev::components(slides), tags, images }
    }

    fn clean(&self, markdown: &str) -> String {
        let lines: Vec<&str> = markdown.split('\n').collect();
        let mut blocks: Vec<String> = Vec::new();
        let mut plain: Vec<String> = Vec::new();
        let mut n = 0;
        while n < lines.len() {
            let fence = slidev::fence_start(lines[n]);
            let Some(fence) = fence.filter(|fence| fence.len() - fence.trim_start().len() <= 3 && !fence.starts_with('\t')) else {
                // 깊이 들여 쓴 표시는 Slidev와 마크다운이 다르게 읽어, 코드 블록으로 읽히지 않게 한다.
                let line = if fence.is_some() { lines[n].replacen('`', "&#96;", 1) } else { lines[n].to_string() };
                // 장을 나누는 줄로 읽히지 않게 한 칸 띄운다.
                plain.push(if line.starts_with("---") { format!(" {line}") } else { line });
                n += 1;
                continue;
            };
            self.flush(&mut plain, &mut blocks);
            let indent = &fence[..fence.len() - fence.trim_start().len()];
            let mut block = vec![format!("{fence}{}", fence_info(&lines[n][fence.len()..]))];
            n += 1;
            while n < lines.len() && !slidev::fence_ends(lines[n], fence) {
                // 덜 들여 쓴 줄에서 코드 블록이 끝난 것으로 읽히지 않게 한다.
                let inside = lines[n].trim().is_empty() || lines[n].starts_with(indent);
                block.push(if inside { lines[n].to_string() } else { format!("{indent}{}", lines[n]) });
                n += 1;
            }
            block.push(fence.to_string());
            blocks.push(block.join("\n"));
            n += 1;
        }
        self.flush(&mut plain, &mut blocks);
        // 태그 바로 아래의 코드 블록은 글자로 읽히지 않을 수 있어 늘 한 줄을 띄운다.
        plain_marks(&blocks.join("\n\n"))
    }

    fn flush(&self, plain: &mut Vec<String>, blocks: &mut Vec<String>) {
        let text = std::mem::take(plain).join("\n");
        let text = text.trim_matches('\n');
        if !text.is_empty() {
            blocks.push(self.clean_text(text));
        }
    }

    /// 코드 블록 밖의 글. {{ }}와 태그와 그림이 실행되거나 불러와지지 않게 한다.
    fn clean_text(&self, text: &str) -> String {
        let mut text = text.to_string();
        while text.contains("{{") {
            text = text.replace("{{", "{ {");
        }
        let image = |found: &Captures| {
            let known = found.get(1).is_some_and(|at| !at.as_str().contains("//") && self.images.contains(at.as_str()));
            if known { found[0].to_string() } else { format!("&#33;{}", &found[0][1..]) }
        };
        let text = IMAGE.replace_all(&text, image);
        let mut clean = String::new();
        let mut rest: &str = &text;
        while let Some(at) = rest.find('<') {
            clean.push_str(&rest[..at]);
            rest = &rest[at..];
            let in_code = clean.rsplit('\n').next().unwrap_or_default().matches('`').count() % 2 == 1;
            let keep = match TAG.captures(rest) {
                Some(tag) => match self.judge(&tag) {
                    Fate::Keep => {
                        clean.push_str(&tag[0]);
                        rest = &rest[tag[0].len()..];
                        continue;
                    }
                    fate => fate == Fate::Unknown && in_code,
                },
                None => rest[1..].starts_with([' ', '=', '-']) || rest[1..].starts_with(|c: char| c.is_ascii_digit()),
            };
            clean.push_str(if keep { "<" } else { "&lt;" });
            rest = &rest[1..];
        }
        clean + rest
    }

    fn judge(&self, tag: &Captures) -> Fate {
        static SAFE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^(?:\s+(?:class="[^"]*"|v-clicks?|at="[+-]?\d+"))*\s*/?$"#).unwrap());
        let (whole, name, rest) = (&tag[0], &tag[1], &tag[2]);
        if BANNED.contains(&name.to_lowercase().as_str()) || whole.contains("//") {
            Fate::Danger
        } else if self.tags.contains(whole) {
            Fate::Keep
        } else if !SAFE.is_match(rest) {
            Fate::Danger
        } else if PLAIN.contains(&name) || self.components.contains(name) {
            Fate::Keep
        } else {
            Fate::Unknown
        }
    }
}

/// 언어와 줄 강조만 남긴다. 나머지는 Slidev가 코드로 실행할 수 있다.
fn fence_info(info: &str) -> String {
    static SAFE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w+#.-]*\s*(?:\[[\w ./-]*\])?\s*(?:\{[\w,|*\s-]*\})?(?:\{lines:\s*true\})?$").unwrap());
    let info = info.trim();
    let language: String = info.chars().take_while(|&c| c.is_alphanumeric() || "+#.-_".contains(c)).collect();
    // 그림을 그리려고 글을 밖의 서버로 보내는 형식이다.
    if language.eq_ignore_ascii_case("plantuml") {
        "text".into()
    } else if SAFE.is_match(info) && !info.to_lowercase().contains("monaco") {
        info.into()
    } else {
        language
    }
}

/* ---------- 미리보기 ---------- */

#[derive(Serialize)]
pub struct Shown {
    title: String,
    layout: String,
    text: String,
}

/// 편집본을 슬라이드마다 나눈다. 화면은 글자로만 보인다.
#[tauri::command]
pub fn split_deck(text: String) -> Vec<Shown> {
    let slides = slidev::parse(&text);
    slides.into_iter().map(|slide| Shown { layout: slide.layout().unwrap_or("default").into(), title: slide.title, text: slide.content }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_original_uses_stays_live() {
        let content = "<Card title=\"가\" />\n\n![그림](/a.png)";
        let known = Known::of(&[Slide { file: "slides.md".into(), raw: content.into(), content: content.into(), title: String::new(), layout: Some("center".into()) }]);
        for same in ["# 제목\n\n- `Vec<T>` 1 < 2", "<Card title=\"가\" />", "<div class=\"p-3\">\n\n글\n\n</div>", "![그림](/a.png)", "```ts {1|2-3}\n<script>\n---\n{{ a }}\n```"] {
            assert_eq!(known.clean(same), same);
        }
        for live in ["<script>x</script>", "`<script>`", "<img src=\"https://x/y.png\">", "<div onclick=\"x\">", "<Other />", "<!-- 끝", "<<< @/a.ts"] {
            assert!(!known.clean(live).contains(live.split_at(2).0), "{live}");
        }
        assert_eq!(known.clean("{{{ x }}"), "{ { { x }}");
        assert!(!known.clean("![x](https://x/y.png)").contains("!["));
        assert_eq!(known.clean("가\n---\n나"), "가\n ---\n나");
        assert_eq!(known.clean("```js {monaco-run}\na"), "```js\na\n```");
    }
}
