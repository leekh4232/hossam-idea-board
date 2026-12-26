//! 고른 글로 초안을 만들고, 사람이 고친 편집본을 보관한다.
//!
//! AI의 답은 절과 항목으로만 받는다. 마크다운은 화면(ui/make.js)이 짠다.
//! 편집본 하나가 작업 폴더의 `idea-board/drafts/<편집본의 번호>.json`과, 글만 든 같은 이름의 `.md`다.
//! 글은 바깥에서 고칠 수 있다. 앱이 읽은 뒤에 바뀌었으면 덮어쓰지 않고 이름을 바꿔 남긴다.

use crate::ai::{self, tidy, Ai, Failure, Job};
use crate::evidence::{self, Budget, Passage};
use crate::read::Who;
use crate::source;
use crate::store::{self, Kept};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::time::Duration;
use tauri::AppHandle;

pub const MAKING: Job = Job {
    prompt: include_str!("make-prompt.md"),
    schema: include_str!("make-schema.json"),
    name: "make",
    system_prompt: "너는 고른 글을 업무 초안으로 엮는 편집자다.",
    claude_model: "claude-sonnet-5-6",
    codex_model: "gpt-6.2-sol",
    timeout: Duration::from_secs(90),
};
/// 한 번에 보낼 글의 양. 넘으면 앱이 덜어 내지 않고 사람이 줄이게 한다.
const LIMIT: Budget = Budget { chars: 12000, pieces: 200 };
pub const DRAFTS: &str = "drafts";

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Prompt,
    Doc,
    Slides,
    /// 등록한 폴더의 슬라이드에 이어 쓴 것. deck.rs가 만든다.
    Deck,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Style {
    List,
    Steps,
    Text,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mark {
    Evidence,
    Suggestion,
    Undecided,
}

#[derive(Serialize, Deserialize)]
struct Item {
    text: String,
    mark: Mark,
    basis: Vec<i64>,
}

#[derive(Serialize, Deserialize)]
struct Section {
    heading: String,
    style: Style,
    items: Vec<Item>,
    notes: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
pub struct Made {
    title: String,
    sections: Vec<Section>,
}

#[derive(Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    kind: Kind,
    title: String,
    made_at: u64,
    ai: Ai,
    /// 사람이 고친 글. 근거의 번호는 sent의 차례(1부터)다.
    /// 앞 버전에서 옮겨 온 것이 아니면 JSON에는 비워 두고 `.md`에 적는다.
    text: String,
    /// 앱이 마지막으로 읽거나 쓴 `.md`의 해시와 JSON의 표시(store.rs의 mark). `+`로 잇는다. 화면이 그대로 돌려준다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    seen: String,
    sent: Vec<Passage>,
    /// 만들 때 고른 그룹과 그 내용. 그 뒤로 보드가 바뀌었는지 보는 데만 쓴다.
    groups: Vec<String>,
    board: String,
}

/// 보드의 글이고 위치에 바로 위의 글이 적혀 있으면 true다. 위치는 화면(ui/make.js의 candidates)이 짠다.
fn is_nested(passage: &Passage) -> bool {
    passage.source.is_empty() && passage.place.contains("」 아래")
}

pub fn about_passages(passages: &[Passage]) -> String {
    ai::about_notes(passages.iter().any(|passage| passage.who.is_some()), passages.iter().any(is_nested))
}

/// passages는 화면에 보인 그대로다. 자료에서 온 것은 지금 이 AI로 보내도 된다고 확인된 것과 같을 때만 보낸다.
#[tauri::command]
pub async fn make_draft(
    app: AppHandle,
    ai: Ai,
    call: u64,
    topic: String,
    kind: Kind,
    title: String,
    passages: Vec<Passage>,
    undecided: Vec<String>,
) -> Result<Made, Failure> {
    check_sent(&app, &topic, ai, &passages, &[])?;
    let request = json!({
        "kind": kind, "topic": title, "evidence": evidence::numbered(&passages), "undecided": undecided,
    });
    let more = about_passages(&passages);
    let mut made: Made = ai::ask(app, &MAKING, more, ai, call, request).await?;
    made.title = tidy(&made.title, 80);
    made.sections.truncate(20);
    for section in &mut made.sections {
        section.heading = tidy(&section.heading, 80);
        tidy_items(&mut section.items, 12, &passages);
        tidy_items(&mut section.notes, 4, &passages);
    }
    made.sections.retain(|section| !section.items.is_empty());
    if made.sections.is_empty() {
        return Err(format!("{}가 초안의 내용을 주지 않았습니다.", ai.label()).into());
    }
    Ok(made)
}

/// 자료에서 온 글이 지금 이 AI로 보내도 된다고 확인된 것과 같고, 모두 한도 안인지 본다. shown은 보관하지 않고 화면에만 보인 글이다.
pub fn check_sent(app: &AppHandle, topic: &str, ai: Ai, passages: &[Passage], shown: &[Passage]) -> Result<(), String> {
    let allowed = source::allowed(app, topic, ai)?;
    let known = |passage: &Passage| passage.source.is_empty() || allowed.contains(passage) || shown.contains(passage);
    if !passages.iter().all(known) {
        return Err("고른 자료의 발췌가 화면에 보인 것과 달라 보내지 않았습니다. 만들기를 다시 열어 확인해 주세요.".into());
    }
    if !LIMIT.holds(passages) {
        return Err(format!("한 번에 {}개, {}자까지 보낼 수 있습니다. 보낼 글을 줄여 주세요.", LIMIT.pieces, LIMIT.chars));
    }
    Ok(())
}

/// 보내지 않은 번호는 버린다. 남은 번호가 없거나 과거의 AI 제안에 기댔으면 근거가 아니라 AI의 제안으로 본다.
fn tidy_items(items: &mut Vec<Item>, count: usize, sent: &[Passage]) {
    let from_ai = |n: &i64| sent[*n as usize - 1].who == Some(Who::Ai);
    for item in items.iter_mut() {
        item.text = tidy(&item.text, 600);
        item.basis = if item.mark == Mark::Evidence { evidence::known(&item.basis, sent.len()) } else { Vec::new() };
        if item.mark == Mark::Evidence && (item.basis.is_empty() || item.basis.iter().any(from_ai)) {
            item.mark = Mark::Suggestion;
            item.basis.clear();
        }
    }
    items.retain(|item| !item.text.is_empty());
    items.truncate(count);
}

#[tauri::command(async)]
pub fn list_drafts(app: AppHandle, topic: String) -> Result<Kept<Draft>, String> {
    let dir = store::kept_dir(&app, DRAFTS, &topic)?;
    let Kept { items, mut problems } = store::list_named::<Draft>(&dir)?;
    let mut drafts = Vec::new();
    for (id, mut draft) in items {
        // JSON에 적힌 번호는 꾸민 것일 수 있어, 폴더 밖을 가리키지 못하게 파일 이름의 번호만 쓴다.
        if draft.id != id {
            problems.push(format!("편집본의 번호가 파일 이름과 달라 열지 않았습니다. {id}.json"));
            continue;
        }
        draft.seen.clear();
        let head = store::mark(&draft);
        draft.seen = seen_of("", &head);
        match read_text(&dir.join(format!("{id}.md"))) {
            Ok(Some(text)) => {
                draft.seen = seen_of(&text, &head);
                draft.text = text;
            }
            Ok(None) if draft.text.is_empty() => problems.push(format!("편집본 「{}」의 글 파일이 없습니다.", draft.title)),
            Ok(None) => {}
            Err(why) => {
                problems.push(why);
                continue;
            }
        }
        drafts.push(draft);
    }
    Ok(Kept { items: drafts, problems })
}

fn seen_of(text: &str, head: &str) -> String {
    format!("{}+{head}", store::hash(text.as_bytes()))
}

/// 없으면 None이다. 폴더 밖을 가리키는 링크는 읽지 않는다.
fn read_text(path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Err(_) => Ok(None),
        Ok(meta) if !meta.is_file() => Err(format!("편집본의 글 파일이 링크나 폴더라 읽지 않았습니다. {}", path.display())),
        Ok(_) => {
            let text = store::read(path, store::MAX_FILE).and_then(|bytes| String::from_utf8(bytes).map_err(std::io::Error::other));
            text.map(Some).map_err(|e| format!("편집본의 글을 읽지 못했습니다. {}: {e}", path.display()))
        }
    }
}

/// 저장한 글의 해시와, 바깥에서 고친 것을 따로 남겼으면 그 이름.
#[derive(Serialize)]
pub struct SavedDraft {
    seen: String,
    aside: Option<String>,
}

#[tauri::command(async)]
pub fn save_draft(app: AppHandle, topic: String, draft: Draft) -> Result<SavedDraft, String> {
    write_draft(&store::kept_file(&app, DRAFTS, &topic, &draft.id)?, draft)
}

/// file은 편집본의 JSON이다. 바깥에서 고친 글이나 제목이 있으면 이름을 바꿔 남기고 쓴다.
fn write_draft(file: &Path, mut draft: Draft) -> Result<SavedDraft, String> {
    let path = file.with_extension("md");
    let text = std::mem::take(&mut draft.text);
    let before = std::mem::take(&mut draft.seen);
    let (seen_text, seen_head) = before.split_once('+').unwrap_or_default();
    let (hash, head) = (store::hash(text.as_bytes()), store::mark(&draft));
    let mut aside = Vec::new();
    let mut set_aside = |path: &Path, kind: &str| {
        let name = format!("{}-직접 고친 것-{}.{kind}", draft.id, source::now_millis());
        aside.push(name.clone());
        fs::rename(path, path.with_file_name(name)).map_err(|e| format!("{}: {e}", path.display()))
    };
    let now = read_text(&path)?.map(|now| store::hash(now.as_bytes()));
    if now.as_ref().is_some_and(|now| *now != hash && now != seen_text) {
        set_aside(&path, "md")?;
    }
    let now_head = store::load::<Draft>(file)?.data.map(|draft| store::mark(&draft));
    if now_head.as_ref().is_some_and(|now| *now != head && now != seen_head) {
        set_aside(file, "json")?;
    }
    if now.as_ref() != Some(&hash) {
        store::save_bytes(&path, text.as_bytes())?;
    }
    store::save(file, &draft)?;
    Ok(SavedDraft { seen: seen_of(&text, &head), aside: (!aside.is_empty()).then(|| aside.join(", ")) })
}

/// 화면이 읽은 뒤로 바깥에서 바뀌었으면 지우지 않는다.
#[tauri::command(async)]
pub fn delete_draft(app: AppHandle, topic: String, id: String, seen: String) -> Result<(), String> {
    remove_draft(&store::kept_file(&app, DRAFTS, &topic, &id)?, &seen)
}

fn remove_draft(file: &Path, seen: &str) -> Result<(), String> {
    let path = file.with_extension("md");
    let now = read_text(&path)?.unwrap_or_default();
    let head = store::load::<Draft>(file)?.data.map(|draft| store::mark(&draft));
    if head.is_some_and(|head| seen_of(&now, &head) != seen) {
        return Err(format!("다른 곳에서 고친 편집본이라 지우지 않았습니다. 필요 없으면 폴더에서 지워 주세요. {}", path.display()));
    }
    store::remove_kept(file)?;
    store::remove_kept(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft_of(text: &str, title: &str, seen: &str) -> Draft {
        serde_json::from_value(json!({
            "id": "d1", "kind": "doc", "title": title, "made_at": 1, "ai": "Codex", "text": text, "seen": seen, "sent": [], "groups": [], "board": "",
        })).unwrap()
    }

    #[test]
    fn a_draft_changed_elsewhere_is_neither_overwritten_nor_deleted() {
        let dir = std::env::temp_dir().join(format!("hossam-draft-{}", std::process::id()));
        let file = dir.join("d1.json");
        let first = write_draft(&file, draft_of("글", "제목", "")).unwrap();
        let again = write_draft(&file, draft_of("고친 글", "제목", &first.seen)).unwrap();
        // 다른 컴퓨터에서 글과 제목을 고친 모습.
        write_draft(&file, draft_of("저쪽의 글", "저쪽의 제목", &again.seen)).unwrap();
        let refused = remove_draft(&file, &again.seen).is_err();
        let clash = write_draft(&file, draft_of("이쪽의 글", "제목", &again.seen)).unwrap();
        let kept: String = fs::read_dir(&dir).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().contains("직접 고친 것")).map(|entry| fs::read_to_string(entry.path()).unwrap()).collect();
        let now = fs::read_to_string(file.with_extension("md")).unwrap();
        let removed = remove_draft(&file, &clash.seen).is_ok() && !file.exists();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!((first.aside, again.aside, clash.aside.is_some()), (None, None, true));
        assert!(kept.contains("저쪽의 글") && kept.contains("저쪽의 제목"), "{kept}");
        assert_eq!((now.as_str(), refused, removed), ("이쪽의 글", true, true));
    }
}
