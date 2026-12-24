//! 오래된 문답을 작은 모델이 300자쯤으로 이어 적은 기억. 앞의 문답을 모두 보내지 않고도 맥락을 잇는다.
//!
//! 작업 폴더의 `idea-board/memory.json` 하나다. 담은 문답의 해시를 함께 적어, 담은 뒤에 문답이 바뀌었으면 쓰지 않는다.
//! 자료를 보낸 질문은 문장을 빼고 답만 넘긴다. 그래야 나중에 참조를 중단해도 그 문장이 기억을 거쳐 나가지 않는다.

use crate::ai::{self, tidy, Ai, Failure, Job, WITHHELD};
use crate::evidence::{self, Budget, Passage};
use crate::store::{self, load_kept, Turn};
use crate::workspace;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use tauri::AppHandle;

pub const REMEMBERING: Job = Job {
    prompt: include_str!("memory-prompt.md"),
    schema: include_str!("memory-schema.json"),
    name: "memory",
    system_prompt: "너는 오래된 문답을 짧게 이어 적는 기록자다.",
    claude_model: "claude-haiku-5-5",
    codex_model: "gpt-6-luna",
    timeout: Duration::from_secs(30),
};
/// 기억을 함께 보낼 때만 대화의 지시문 뒤에 덧붙인다.
pub const RECALL_PROMPT: &str = include_str!("recall-prompt.md");
/// 끝난 문답이 이만큼 쌓이기 전에는 기억을 만들지 않는다.
const FIRST: usize = 8;
/// 담지 않은 문답이 이만큼 쌓일 때마다 이어 적는다.
const EVERY: usize = 5;
/// 한 번에 담을 문답. 문답이 이미 많은 대화에서 처음 만들 때만 넘는다.
const MOST: usize = 30;
/// 지시문의 약속(300자)보다 긴 것과 사람이 고친 것을 여기까지만 쓴다.
const MAX: usize = 500;
/// 기억이 있을 때 그대로 보낼 최근 문답의 최소 개수.
const RECENT: usize = 2;

#[derive(Default, PartialEq, Serialize, Deserialize)]
struct Memory {
    /// 비어 있으면 사람이 지운 것이다. 그때까지의 문답은 다시 담지 않는다.
    text: String,
    /// 앞에서부터 담은 문답의 개수.
    count: usize,
    /// 담은 문답의 해시.
    seal: String,
}

#[derive(Serialize)]
pub struct Shown {
    text: String,
    count: usize,
    /// 새로 이어 적을 때가 됐으면 true다.
    due: bool,
}

#[derive(Deserialize)]
struct RawMemory {
    memory: String,
}

fn memory_file(app: &AppHandle, topic: &str) -> Result<PathBuf, String> {
    Ok(workspace::inner(app, topic)?.join(workspace::MEMORY))
}

/// 답까지 끝난 문답.
fn done_turns(app: &AppHandle, topic: &str) -> Result<Vec<Turn>, String> {
    let turns = workspace::read_all(app, topic)?.talk.map(|talk| talk.turns).unwrap_or_default();
    Ok(turns.into_iter().filter(|turn| turn.done).collect())
}

fn seal(turns: &[Turn]) -> String {
    store::hash(json!(turns.iter().map(|turn| [&turn.ask.question, &turn.answer]).collect::<Vec<_>>()).to_string().as_bytes())
}

/// 담은 문답이 그대로인 기억. 아니면 빈 것이다.
fn load(app: &AppHandle, topic: &str, turns: &[Turn]) -> Result<Memory, String> {
    let kept: Option<Memory> = load_kept(&memory_file(app, topic)?)?;
    let same = kept.filter(|memory| turns.get(..memory.count).is_some_and(|covered| seal(covered) == memory.seal));
    Ok(same.map(|memory| Memory { text: tidy(&memory.text, MAX), ..memory }).unwrap_or_default())
}

fn show(memory: Memory, turns: &[Turn]) -> Shown {
    let due = turns.len() >= FIRST && turns.len() - memory.count >= EVERY;
    Shown { text: memory.text, count: memory.count, due }
}

#[tauri::command(async)]
pub fn load_memory(app: AppHandle, topic: String) -> Result<Shown, String> {
    let turns = done_turns(&app, &topic)?;
    Ok(show(load(&app, &topic, &turns)?, &turns))
}

/// 사람이 고친 기억. 비우면 지금까지의 문답은 다시 담지 않고, 뒤에 나눈 문답부터 새로 적는다.
#[tauri::command(async)]
pub fn save_memory(app: AppHandle, topic: String, text: String) -> Result<Shown, String> {
    let turns = done_turns(&app, &topic)?;
    let mut memory = load(&app, &topic, &turns)?;
    memory.text = tidy(&text, MAX);
    if memory.text.is_empty() {
        memory.count = turns.len();
    }
    memory.seal = seal(&turns[..memory.count]);
    store::save(&memory_file(&app, &topic)?, &memory)?;
    Ok(show(memory, &turns))
}

/// 담지 않은 문답을 이어 적는다. 때가 됐을 때만 화면이 부른다.
#[tauri::command]
pub async fn remember(app: AppHandle, ai: Ai, call: u64, topic: String) -> Result<Shown, Failure> {
    let turns = done_turns(&app, &topic)?;
    let before = load(&app, &topic, &turns)?;
    let new = &turns[before.count.max(turns.len().saturating_sub(MOST))..];
    let new: Vec<Value> = new
        .iter()
        .map(|turn| {
            let question = if turn.ask.material.is_some() { WITHHELD } else { &turn.ask.question };
            json!({ "question": question, "answer": turn.answer })
        })
        .collect();
    let name = workspace::read_all(&app, &topic)?.title;
    let request = json!({ "topic": name, "memory": before.text, "turns": new });
    let raw: RawMemory = ai::ask(app.clone(), &REMEMBERING, String::new(), ai, call, request).await?;
    let text = tidy(&raw.memory, MAX);
    if text.is_empty() {
        return Err(format!("{}가 이어 적은 글을 주지 않았습니다.", ai.label()).into());
    }
    // 기다리는 동안 사람이 기억을 고쳤거나 담은 문답이 바뀌었으면 버린다.
    let now = done_turns(&app, &topic)?;
    let kept = load(&app, &topic, &now)?;
    let memory = Memory { text, count: turns.len(), seal: seal(&turns) };
    if kept != before || now.get(..memory.count).is_none_or(|covered| seal(covered) != memory.seal) {
        return Ok(show(kept, &now));
    }
    store::save(&memory_file(&app, &topic)?, &memory)?;
    Ok(show(memory, &now))
}

/// 기억이 있으면 요청의 앞 문답을 줄인다. 담지 않은 문답과 최근 것은 그대로 보내고, 나머지에서는 방금 한 답과 가장 관련된 하나만 앞에 더한다.
/// most는 그대로 보낼 문답의 최대 개수다. 기억을 넣었으면 true다. 읽지 못하면 지금까지처럼 보낸다.
pub fn recall(app: &AppHandle, topic: &str, request: &mut Value, about: &[(&str, f64)], most: usize) -> bool {
    let Ok(turns) = done_turns(app, topic) else { return false };
    let Ok(memory) = load(app, topic, &turns) else { return false };
    if memory.text.is_empty() {
        return false;
    }
    let recent = (turns.len() - memory.count).clamp(RECENT, most).min(turns.len());
    let (old, recent) = turns.split_at(turns.len() - recent);
    let passage = |turn: &Turn| Passage { source: String::new(), name: String::new(), place: turn.ask.question.clone(), text: turn.answer.clone(), who: None };
    let related = evidence::related(&old.iter().map(passage).collect::<Vec<_>>(), about, &Budget { chars: 1000, pieces: 1 });
    let sent = related.first().map(|&n| &old[n]).into_iter().chain(recent);
    request["recent_turns"] = sent.map(said).collect();
    request["memory"] = json!(memory.text);
    true
}

/// 화면이 보내는 문답과 같은 모양. basis는 근거로 든 발췌이며, 지금 보내지 않는 것이면 ai.rs가 질문의 문장을 뺀다.
fn said(turn: &Turn) -> Value {
    let sent = turn.ask.material.iter().flat_map(|material| &material.sent);
    let basis: Vec<Value> = sent.filter_map(|piece| Some(json!({ "source": piece.source, "text": piece.text.as_ref()? }))).collect();
    json!({ "question": turn.ask.question, "answer": turn.answer, "basis": basis })
}
