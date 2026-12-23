//! 고른 글로 초안을 만들고, 사람이 고친 편집본을 보관한다.
//!
//! AI의 답은 절과 항목으로만 받는다. 마크다운은 화면(ui/make.js)이 짠다.
//! 편집본 하나가 `drafts/<주제의 번호>/<편집본의 번호>.json` 하나다. 주제 파일과 따로 두는 까닭은 자료와 같다.

use crate::ai::{self, tidy, Ai, Failure, Job, IMPORTED_PROMPT};
use crate::evidence::{self, Budget, Passage};
use crate::read::Who;
use crate::source;
use crate::store::{self, Kept};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use tauri::AppHandle;

pub const MAKING: Job = Job {
    prompt: include_str!("make-prompt.md"),
    schema: include_str!("make-schema.json"),
    schema_file: "make-schema.json",
    system_prompt: "너는 고른 글을 업무 초안으로 엮는 편집자다.",
    claude_model: "claude-sonnet-5-6",
    codex_model: "gpt-6.2-sol",
    timeout: Duration::from_secs(90),
};
/// 한 번에 보낼 글의 양. 넘으면 앱이 덜어 내지 않고 사람이 줄이게 한다.
const LIMIT: Budget = Budget { chars: 12000, pieces: 200 };
const DRAFTS: &str = "drafts";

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
    id: String,
    kind: Kind,
    title: String,
    made_at: u64,
    ai: Ai,
    /// 사람이 고친 글. 근거의 번호는 sent의 차례(1부터)다.
    text: String,
    sent: Vec<Passage>,
    /// 만들 때 고른 그룹과 그 내용. 그 뒤로 보드가 바뀌었는지 보는 데만 쓴다.
    groups: Vec<String>,
    board: String,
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
    let more = if passages.iter().any(|passage| passage.who.is_some()) { IMPORTED_PROMPT } else { "" };
    let mut made: Made = ai::ask(app, &MAKING, more.into(), ai, call, request).await?;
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
    store::list_kept(&store::kept_dir(&app, DRAFTS, &topic)?)
}

#[tauri::command(async)]
pub fn save_draft(app: AppHandle, topic: String, draft: Draft) -> Result<(), String> {
    store::save(&store::kept_file(&app, DRAFTS, &topic, &draft.id)?, &draft)
}

#[tauri::command(async)]
pub fn delete_draft(app: AppHandle, topic: String, id: String) -> Result<(), String> {
    store::remove_kept(&store::kept_file(&app, DRAFTS, &topic, &id)?)
}
