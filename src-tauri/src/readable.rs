//! 앱 없이도 읽을 수 있게 작업 폴더의 `idea-board/`에 두는 `보드.md`와 `대화.md`.
//!
//! 앱은 이 파일을 다시 읽어 들이지 않는다. 사람이 고쳤으면 덮어쓰지 않도록 이름을 바꿔 남긴다.
//! 고쳤는지는 마지막 줄에 적어 둔 해시로 안다. 원래 내용은 모두 JSON에 있으므로 쓰지 못해도 알리지 않는다.

use crate::source::now_millis;
use crate::store;
use crate::workspace;
use regex::{Captures, Regex};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::AppHandle;

/// 마지막으로 바뀐 뒤 이만큼 조용하면 쓴다. 바뀔 때마다 쓰면 동기화 프로그램이 쉬지 못한다.
const WAIT: Duration = Duration::from_secs(5);
const NOTE: &str = "> 앱이 저절로 만드는 파일입니다. 여기에서 고쳐도 앱에 반영되지 않습니다. 고친 파일은 이름을 바꿔 남기고 새로 만듭니다.";
const MARK: &str = "<!-- hossam-idea-board ";

/// 쓸 대화의 번호와 쓸 때.
static DUE: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
static WRITING: Mutex<()> = Mutex::new(());

/// 잠시 뒤에 쓴다. 그사이에 또 부르면 그때부터 다시 기다린다.
pub fn later(app: &AppHandle, topic: &str) {
    if DUE.lock().unwrap().get_or_insert_default().insert(topic.into(), Instant::now() + WAIT).is_some() {
        return;
    }
    let (app, topic) = (app.clone(), topic.to_string());
    thread::spawn(move || loop {
        // 기다리거나 쓰는 동안 잠금을 쥐지 않도록 시각만 꺼내 온다.
        let at = DUE.lock().unwrap().get_or_insert_default().get(&topic).copied();
        let Some(at) = at else { return };
        let left = at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            DUE.lock().unwrap().get_or_insert_default().remove(&topic);
            let _ = write(&app, &topic);
            return;
        }
        thread::sleep(left);
    });
}

/// 앱을 끌 때, 기다리던 것을 바로 쓴다.
pub fn flush(app: &AppHandle) {
    let due = DUE.lock().unwrap().take().unwrap_or_default();
    for topic in due.keys() {
        let _ = write(app, topic);
    }
}

fn write(app: &AppHandle, topic: &str) -> Result<(), String> {
    let _one = WRITING.lock().unwrap();
    let inner = workspace::inner(app, topic)?;
    let topic = serde_json::to_value(workspace::read_all(app, topic)?).map_err(|e| e.to_string())?;
    put(&inner, "보드", &board(&topic))?;
    put(&inner, "대화", &talk(&topic))
}

/// 앱이 쓴 그대로가 아니면 이름을 바꿔 남긴 뒤 쓴다. 내용이 같으면 쓰지 않는다.
fn put(dir: &Path, name: &str, body: &str) -> Result<(), String> {
    let path = dir.join(format!("{name}.md"));
    let text = sealed(body);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        // 링크가 가리키는 곳을 읽거나 바꾸지 않는다. 링크도 사람이 둔 것이라 그대로 둔다.
        if meta.is_symlink() {
            return Ok(());
        }
        let now = store::read(&path, store::MAX_FILE).ok().and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default();
        // 윈도우의 편집기나 Git이 줄 끝만 바꾼 것은 사람이 고친 것이 아니다.
        let now = now.replace("\r\n", "\n");
        if now == text {
            return Ok(());
        }
        if !is_ours(&now) {
            fs::rename(&path, dir.join(format!("{name}-직접 고친 것-{}.md", now_millis()))).map_err(|e| e.to_string())?;
        }
    }
    store::save_bytes(&path, text.as_bytes())
}

fn sealed(body: &str) -> String {
    format!("{body}\n{MARK}{} -->\n", store::hash(body.as_bytes()))
}

fn is_ours(text: &str) -> bool {
    text.rfind(MARK).and_then(|at| text[..at].strip_suffix('\n')).is_some_and(|body| sealed(body) == text)
}

/// 한 줄로 만들고, 글자가 마크다운의 문법으로 읽히지 않게 한다. 화면의 mdText(ui/export.js)와 같은 글자를 고른다.
fn line(value: &Value) -> String {
    static SYNTAX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\\`*\[\]~<_]|&#?\w+;|^[#+\-=>]|^\d+[.)]|#+$").unwrap());
    let text = value.as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let escape = |found: &Captures| {
        let (at, what) = (found.get(0).unwrap(), &found[0]);
        // 낱말 안의 _는 문법이 아니므로 주소가 깨지지 않게 둔다.
        if what == "_" && letter(text[..at.start()].chars().next_back()) && letter(text[at.end()..].chars().next()) {
            return what.into();
        }
        let digits = what.trim_end_matches(['.', ')']);
        if digits.len() < what.len() { format!("{digits}\\{}", &what[digits.len()..]) } else { format!("\\{what}") }
    };
    SYNTAX.replace_all(&text, escape).into_owned()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn board(topic: &Value) -> String {
    let mut out = format!("# {}\n\n{NOTE}\n", line(&topic["title"]));
    let mut part = |name: String, items: &Value| {
        out.push_str(&format!("\n## {name}\n\n"));
        // 단계가 아무리 깊어도 제목의 여섯 단계에 걸리지 않게 목록으로만 들여 쓴다. 건너뛴 단계는 화면(ui/app.js)처럼 한 단계로 본다.
        let mut deepest = 0;
        for item in list(items) {
            let depth = item["depth"].as_u64().unwrap_or(0).min(deepest) as usize;
            deepest = depth as u64 + 1;
            let from = match item["imported"]["who"].as_str() {
                Some("me") => " (가져온 대화의 내 말)",
                Some("ai") => " (가져온 대화의 AI 제안)",
                Some(_) => " (가져온 대화, 발화자 불명)",
                None => "",
            };
            out.push_str(&format!("{}- {}{from}\n", "  ".repeat(depth), line(&item["text"])));
        }
    };
    for group in list(&topic["groups"]) {
        part(line(&group["name"]), &group["items"]);
    }
    if list(&topic["pending"]).next().is_some() {
        part("미분류".into(), &topic["pending"]);
    }
    out
}

fn talk(topic: &Value) -> String {
    let mut out = format!("# {}: 대화\n\n{NOTE}\n", line(&topic["title"]));
    for (n, turn) in list(&topic["talk"]["turns"]).enumerate() {
        out.push_str(&format!("\n## {}. {}\n\n", n + 1, line(&turn["ask"]["question"])));
        let answer = turn["answer"].as_str().unwrap_or_default();
        out.push_str(&answer.lines().map(|text| line(&text.into())).collect::<Vec<_>>().join("  \n"));
        out.push('\n');
        let cited: Vec<String> = list(&turn["ask"]["material"]["sent"])
            .filter(|piece| piece["text"].is_string())
            .map(|piece| format!("{}, {}", line(&piece["name"]), line(&piece["place"])))
            .collect();
        if !cited.is_empty() {
            out.push_str(&format!("\n질문의 근거: {}\n", cited.join(" / ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_edited_by_hand_is_not_ours() {
        let text = sealed("# 제목\n\n- 글\n");
        assert!(is_ours(&text));
        assert!(!is_ours(&text.replace("글", "고친 글")));
        assert!(!is_ours(&format!("{text}덧붙인 글\n")));
        assert!(!is_ours("# 제목\n"));
    }

    #[test]
    fn a_file_saved_with_windows_line_ends_is_still_ours() {
        let dir = std::env::temp_dir().join(format!("hossam-readable-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("보드.md"), sealed("# 제목\n\n- 글\n").replace('\n', "\r\n")).unwrap();
        let written = put(&dir, "보드", "# 제목\n\n- 새 글\n");
        let names: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.file_name()).collect();
        let now = fs::read_to_string(dir.join("보드.md"));
        fs::remove_dir_all(&dir).unwrap();
        written.unwrap();
        assert_eq!((names.len(), now.unwrap()), (1, sealed("# 제목\n\n- 새 글\n")));
    }

    /// 화면의 mdText(ui/export.js)와 같은 글이 문법으로 읽히지 않아야 한다.
    #[test]
    fn text_is_not_read_as_markdown() {
        for (text, out) in [
            ("1. 첫째", r"1\. 첫째"), ("2) 둘째", r"2\) 둘째"), ("_기울임_ my_name", r"\_기울임\_ my_name"), ("&lt; R&D", r"\&lt; R&D"),
            ("C #", r"C \#"), ("# 제목", r"\# 제목"), ("a*b <i>", r"a\*b \<i>"), ("3.14", r"3\.14"), ("-", r"\-"),
        ] {
            assert_eq!(line(&text.into()), out);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_file_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("hossam-readable-link-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("바깥.md"), "바깥 글").unwrap();
        std::os::unix::fs::symlink(dir.join("바깥.md"), dir.join("보드.md")).unwrap();
        let written = put(&dir, "보드", "# 제목\n");
        let left = (fs::symlink_metadata(dir.join("보드.md")).unwrap().is_symlink(), fs::read_to_string(dir.join("바깥.md")).unwrap(), fs::read_dir(&dir).unwrap().count());
        fs::remove_dir_all(&dir).unwrap();
        written.unwrap();
        assert_eq!(left, (true, "바깥 글".into(), 2));
    }
}
