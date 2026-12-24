//! 오래된 문답을 작은 모델이 줄여 적은 기억. 앞의 문답을 모두 보내지 않고도 맥락을 잇는다.
//! 모델은 새 문답의 글만 주고 앱이 뒤에 붙인다. 앞의 글을 다시 쓰게 하면 되풀이할수록 내용이 빠지거나 달라진다.
//!
//! 작업 폴더의 `idea-board/memory.json` 하나다. 담은 문답의 해시를 함께 적어, 담은 뒤에 문답이 바뀌었으면 쓰지 않는다.
//! 자료를 보낸 질문은 문장을 빼고 답만 넘긴다. 그래야 나중에 참조를 중단해도 그 문장이 기억을 거쳐 나가지 않는다.

use crate::ai::{self, Ai, Failure, Job, WITHHELD};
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
    system_prompt: "너는 새 문답의 내용을 빠뜨리지 않고 적는 기록자다.",
    claude_model: "claude-haiku-5-5",
    codex_model: "gpt-6-luna",
    // 쓰는 글은 문답 30개까지라 대화가 길어져도 늘지 않는다. 다음 질문이 나온 뒤에 따로 불러 답하기를 막지 않는다.
    timeout: Duration::from_secs(60),
};
/// 기억을 함께 보낼 때만 대화의 지시문 뒤에 덧붙인다.
pub const RECALL_PROMPT: &str = include_str!("recall-prompt.md");
/// 끝난 문답이 이만큼 쌓이기 전에는 기억을 만들지 않는다.
const FIRST: usize = 8;
/// 담지 않은 문답이 이만큼 쌓일 때마다 이어 적는다.
const EVERY: usize = 5;
/// 한 번에 담을 문답. 더 쌓였으면 오래된 것부터 나눠 담는다.
const MOST: usize = 30;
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
    /// 새로 남길 것이 없으면 비어 있다.
    added: String,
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
    Ok(kept.filter(|memory| turns.get(..memory.count).is_some_and(|covered| seal(covered) == memory.seal)).unwrap_or_default())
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

/// 앞의 글은 그대로 두고 새 글만 뒤에 붙인다.
fn append(before: &str, added: &str) -> String {
    match (before, added.trim()) {
        (before, "") => before.to_string(),
        ("", added) => added.to_string(),
        (before, added) => format!("{before}\n\n{added}"),
    }
}

/// 사람이 고친 기억. 비우면 지금까지의 문답은 다시 담지 않고, 뒤에 나눈 문답부터 새로 적는다.
/// count는 고치기 시작할 때 담겨 있던 문답이다. 그 뒤에 붙은 글은 고친 글에 없으므로 다시 담게 한다.
#[tauri::command(async)]
pub fn save_memory(app: AppHandle, topic: String, text: String, count: usize) -> Result<Shown, String> {
    let turns = done_turns(&app, &topic)?;
    let mut memory = load(&app, &topic, &turns)?;
    if text.trim().is_empty() {
        memory.text.clear();
        memory.count = turns.len();
    } else {
        memory.text = text;
        memory.count = memory.count.min(count);
    }
    memory.seal = seal(&turns[..memory.count]);
    store::save(&memory_file(&app, &topic)?, &memory)?;
    Ok(show(memory, &turns))
}

/// 담지 않은 문답을 오래된 것부터 한 묶음 담는다. 때가 됐을 때만 화면이 부르고, 돌려준 due가 아직 true면 이어서 부른다.
#[tauri::command]
pub async fn remember(app: AppHandle, ai: Ai, call: u64, topic: String) -> Result<Shown, Failure> {
    let turns = done_turns(&app, &topic)?;
    let before = load(&app, &topic, &turns)?;
    let count = turns.len().min(before.count + MOST);
    let new: Vec<Value> = turns[before.count..count]
        .iter()
        .map(|turn| {
            let question = if turn.ask.material.is_some() { WITHHELD } else { &turn.ask.question };
            json!({ "question": question, "answer": turn.answer })
        })
        .collect();
    let name = workspace::read_all(&app, &topic)?.title;
    let request = json!({ "topic": name, "memory": before.text, "turns": new });
    let raw: RawMemory = ai::ask(app.clone(), &REMEMBERING, String::new(), ai, call, request).await?;
    // 기다리는 동안 사람이 기억을 고쳤거나 담은 문답이 바뀌었으면 버린다.
    let now = done_turns(&app, &topic)?;
    let kept = load(&app, &topic, &now)?;
    let memory = Memory { text: append(&before.text, &raw.added), count, seal: seal(&turns[..count]) };
    if kept != before || now.get(..count).is_none_or(|covered| seal(covered) != memory.seal) {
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

#[cfg(test)]
mod tests {
    use super::append;

    #[test]
    fn appending_never_changes_what_was_written() {
        let before = " 사람이  고친 글.\n\n둘째 문단 ";
        assert_eq!(append(before, "\n새 글\n"), format!("{before}\n\n새 글"));
        assert_eq!(append(before, " \n"), before);
        assert_eq!(append("", "새 글"), "새 글");
    }
}
