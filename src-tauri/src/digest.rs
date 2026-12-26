//! 가져온 대화를 핵심 생각, 결정, AI 제안, 남은 질문으로 정리한다. 길면 조각으로 나눠 정리한 뒤 합친다.
//!
//! 할 일을 처음에 모두 정해 두고(steps) 한 번에 한 단계씩만 부른다. 끝난 단계는 바로 보관하므로
//! 멈추거나 실패해도 남은 것부터 이어 갈 수 있다. 저절로 다시 부르지 않는다.
//! 정리 하나가 작업 폴더의 `idea-board/digests/<대화의 번호>.json` 하나다.

use crate::ai::{self, tidy, Ai, Failure, Job, TALK_MATERIAL};
use crate::evidence::{self, Passage};
use crate::read::Who;
use crate::source;
use crate::store::{self, Kept};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;
use tauri::AppHandle;

pub const DIGESTING: Job = Job {
    prompt: include_str!("digest-prompt.md"),
    schema: include_str!("digest-schema.json"),
    name: "digest",
    system_prompt: "너는 지난 대화에서 생각과 결정과 제안을 가려내는 정리자다.",
    claude_model: "claude-sonnet-5-6",
    codex_model: "gpt-6.2-sol",
    timeout: Duration::from_secs(60),
};
pub const MERGING: Job = Job {
    prompt: include_str!("merge-prompt.md"),
    schema: include_str!("merge-schema.json"),
    name: "merge",
    ..DIGESTING
};
pub const IMAGINING: Job = Job {
    prompt: include_str!("idea-prompt.md"),
    schema: include_str!("idea-schema.json"),
    name: "idea",
    system_prompt: "너는 남은 질문에서 새 생각을 이어 가도록 돕는 사람이다.",
    timeout: Duration::from_secs(30),
    ..DIGESTING
};
/// 한 번에 합칠 정리의 개수. 이보다 많으면 여러 번에 나눠 합치고, 그 횟수도 처음에 알린다.
const FAN_IN: usize = 4;
/// 단계 하나가 남기는 항목의 개수. 합칠 양이 끝없이 늘지 않게 한다.
const MOST: usize = 24;
pub const DIGESTS: &str = "digests";

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sort {
    Idea,
    Decision,
    Suggestion,
    Question,
}

#[derive(Clone, Serialize, Deserialize)]
struct Found {
    sort: Sort,
    text: String,
    /// 근거가 된 발화의 번호. sent의 차례(1부터)다.
    basis: Vec<i64>,
    /// 뒤의 말에서 뒤집혔거나 답이 나온 것.
    #[serde(default)]
    outdated: bool,
}

/// 합칠 때 어느 항목에도 들어가지 못한 것. steps[step].found[item]을 가리킨다.
#[derive(Serialize, Deserialize)]
struct Dropped {
    step: usize,
    item: usize,
    /// 합치는 AI가 답이 나왔거나 뒤집혔다고 본 것.
    outdated: bool,
}

/// AI를 한 번 부르는 일. parts가 비어 있으면 원문의 한 조각이고, 아니면 앞의 단계들을 합치는 일이다.
#[derive(Serialize, Deserialize)]
struct Step {
    /// 맡은 발화의 범위. sent의 차례(1부터)다.
    first: usize,
    last: usize,
    parts: Vec<usize>,
    /// 아직 하지 않았으면 없다.
    #[serde(default)]
    found: Option<Vec<Found>>,
    /// 원문 위치가 없어서, 또는 합칠 때 빠져서 남기지 않은 항목의 개수.
    #[serde(default)]
    lost: usize,
    /// 합칠 때 빠진 항목. 조각이거나, 이것을 적지 않던 앞 버전에서 합친 것이면 없다.
    #[serde(default)]
    dropped: Option<Vec<Dropped>>,
    #[serde(default)]
    ai: Option<Ai>,
}

#[derive(Serialize, Deserialize)]
pub struct Digest {
    /// 대화의 번호.
    id: String,
    made_at: u64,
    sent: Vec<Passage>,
    steps: Vec<Step>,
    /// 읽었을 때의 표시(store.rs의 mark). 화면이 그대로 돌려준다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    seen: String,
}

/// 정리를 저장한 결과. 바깥에서도 바뀌었으면 덮어쓰지 않고 이 이름으로 옆에 두었다. 사람이 이쪽을 고르면 뒤의 것을 save_digest로 쓴다.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ran {
    Ok(Digest),
    Conflict(String, Digest),
}

#[derive(Deserialize)]
struct RawDigest {
    items: Vec<Found>,
}

#[derive(Deserialize)]
struct Merged {
    text: String,
    from: Vec<i64>,
}

#[derive(Deserialize)]
struct RawMerge {
    items: Vec<Merged>,
    outdated: Vec<i64>,
}

/// 고른 발화로 할 일을 정한다. AI를 부르지 않고 보관하지도 않는다.
#[tauri::command(async)]
pub fn plan_digest(app: AppHandle, topic: String, id: String) -> Result<Digest, String> {
    let sent = source::chat_passages(&app, &topic, &id, None)?;
    if sent.is_empty() {
        return Err("고른 발화가 없습니다.".into());
    }
    let steps = plan(&sent);
    // 새로 정리하면 지금 폴더에 있는 정리를 바꾼다.
    let seen = seen_in(&store::kept_file(&app, DIGESTS, &topic, &id)?)?;
    Ok(Digest { id, made_at: source::now_millis(), sent, steps, seen })
}

fn load(file: &Path) -> Result<Option<Digest>, String> {
    Ok(store::load_kept(file)?.map(marked))
}

/// 폴더에 있는 것의 표시. 없으면 비어 있다.
fn seen_in(file: &Path) -> Result<String, String> {
    Ok(load(file)?.map(|digest| digest.seen).unwrap_or_default())
}

fn marked(mut digest: Digest) -> Digest {
    digest.seen.clear();
    digest.seen = store::mark(&digest);
    digest
}

/// 폴더의 것이 화면이 읽은 그대로일 때만 쓴다.
fn save(file: &Path, mut digest: Digest) -> Result<Ran, String> {
    let seen = std::mem::take(&mut digest.seen);
    if seen_in(file)? != seen {
        return Ok(Ran::Conflict(store::keep_copy(file, &digest)?, digest));
    }
    store::save(file, &digest)?;
    Ok(Ran::Ok(marked(digest)))
}

/// 바깥에서도 바뀐 정리를 화면의 것으로 바꾼다. 폴더에 있던 것은 사본으로 남긴다.
#[tauri::command(async)]
pub fn save_digest(app: AppHandle, topic: String, digest: Digest) -> Result<Ran, String> {
    replace(&store::kept_file(&app, DIGESTS, &topic, &digest.id)?, digest)
}

fn replace(file: &Path, mut digest: Digest) -> Result<Ran, String> {
    digest.seen.clear();
    if let Some(mut old) = load(file)? {
        digest.seen = std::mem::take(&mut old.seen);
        store::keep_copy(file, &old)?;
    }
    save(file, digest)
}

fn plan(sent: &[Passage]) -> Vec<Step> {
    let step = |first, last, parts| Step { first, last, parts, found: None, lost: 0, dropped: None, ai: None };
    let mut steps = Vec::new();
    let mut start = 0;
    while start < sent.len() {
        let mut end = start + 1;
        while end < sent.len() && TALK_MATERIAL.holds(&sent[start..=end]) {
            end += 1;
        }
        steps.push(step(start + 1, end, Vec::new()));
        start = end;
    }
    let mut level: Vec<usize> = (0..steps.len()).collect();
    while level.len() > 1 {
        let mut next = Vec::new();
        for parts in level.chunks(FAN_IN) {
            if let [only] = parts {
                next.push(*only);
                continue;
            }
            let (first, last) = (steps[parts[0]].first, steps[parts[parts.len() - 1]].last);
            next.push(steps.len());
            steps.push(step(first, last, parts.to_vec()));
        }
        level = next;
    }
    steps
}

/// 아직 하지 않은 첫 단계 하나를 하고 보관한다. 이 단계가 기대는 발화가 모두 이 AI로 보내도 된다고 확인된 그대로일 때만 보낸다.
#[tauri::command]
pub async fn run_digest(app: AppHandle, ai: Ai, call: u64, topic: String, mut digest: Digest) -> Result<Ran, Failure> {
    let Some(n) = digest.steps.iter().position(|step| step.found.is_none()) else { return Ok(Ran::Ok(digest)) };
    // AI를 부르기 전에도 보아, 쓰지 못할 정리에 사용량을 들이지 않는다.
    let file = store::kept_file(&app, DIGESTS, &topic, &digest.id)?;
    if seen_in(&file)? != digest.seen {
        return Ok(save(&file, digest)?);
    }
    let broken = || "정리하던 것을 읽지 못했습니다. 새로 정리해 주세요.".to_string();
    let Step { first, last, ref parts, .. } = digest.steps[n];
    let sent = first.checked_sub(1).and_then(|start| digest.sent.get(start..last)).ok_or_else(broken)?;
    check_allowed(&app, &topic, &digest.id, ai, sent)?;
    let (found, lost, dropped) = if parts.is_empty() {
        if !TALK_MATERIAL.holds(sent) {
            return Err(broken().into());
        }
        let count = digest.steps.iter().filter(|step| step.parts.is_empty()).count();
        let request = json!({ "lines": evidence::numbered(sent), "part": { "number": n + 1, "of": count } });
        let raw: RawDigest = ai::ask(app.clone(), &DIGESTING, String::new(), ai, call, request).await?;
        let (found, lost) = settle(raw.items, sent, first);
        (found, lost, None)
    } else {
        let mut items: Vec<(usize, usize, &Found)> = Vec::new();
        for &part in parts {
            let found = digest.steps.get(part).and_then(|step| step.found.as_ref()).ok_or_else(broken)?;
            items.extend(found.iter().enumerate().map(|(n, item)| (part, n, item)));
        }
        let list: Vec<Value> = items.iter().zip(1..).map(|((_, _, item), id)| {
            let places: Vec<&str> = item.basis.iter().filter_map(|&n| Some(digest.sent.get(n as usize - 1)?.place.as_str())).collect();
            json!({ "id": id, "sort": item.sort, "text": item.text, "places": places })
        }).collect();
        let (found, dropped) = if list.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let raw: RawMerge = ai::ask(app.clone(), &MERGING, String::new(), ai, call, json!({ "items": list })).await?;
            merge(raw, &items)
        };
        (found, dropped.len(), Some(dropped))
    };
    if found.is_empty() && lost > 0 {
        return Err(format!("{}가 원문 위치가 있는 정리를 주지 않았습니다.", ai.label()).into());
    }
    let step = &mut digest.steps[n];
    (step.found, step.lost, step.dropped, step.ai) = (Some(found), lost, dropped, Some(ai));
    Ok(save(&file, digest)?)
}

fn check_allowed(app: &AppHandle, topic: &str, id: &str, ai: Ai, sent: &[Passage]) -> Result<(), String> {
    let allowed = source::chat_passages(app, topic, id, Some(ai))?;
    if sent.iter().all(|passage| allowed.contains(passage)) {
        return Ok(());
    }
    Err(format!("{}로 보내도 된다고 확인한 내용과 달라 보내지 않았습니다. 보낼 내용을 다시 확인해 주세요.", ai.label()))
}

/// 갈래를 근거의 발화자에 맞춘다. 결정과 핵심 생각은 AI의 말에 기대지 못하고, 제안은 AI의 말에만 기댄다.
/// 근거가 하나도 남지 않은 항목은 버린다. first는 이 조각의 첫 번호다.
fn settle(items: Vec<Found>, sent: &[Passage], first: usize) -> (Vec<Found>, usize) {
    let total = items.len();
    let mut kept = Vec::new();
    for mut item in items {
        item.text = tidy(&item.text, 200);
        let numbers = evidence::known(&item.basis, sent.len());
        let by = |fits: &dyn Fn(Option<Who>) -> bool| -> Vec<i64> {
            numbers.iter().copied().filter(|&n| fits(sent[n as usize - 1].who)).collect()
        };
        let (mine, from_ai) = (by(&|who| who == Some(Who::Me)), by(&|who| who == Some(Who::Ai)));
        let not_ai = by(&|who| who != Some(Who::Ai));
        (item.sort, item.basis) = match item.sort {
            Sort::Question => (Sort::Question, numbers),
            Sort::Decision if !mine.is_empty() => (Sort::Decision, mine),
            Sort::Suggestion if !from_ai.is_empty() => (Sort::Suggestion, from_ai),
            _ if !not_ai.is_empty() => (Sort::Idea, not_ai),
            _ => (Sort::Suggestion, from_ai),
        };
        for n in &mut item.basis {
            *n += first as i64 - 1;
        }
        item.outdated = false;
        if !item.text.is_empty() && !item.basis.is_empty() {
            kept.push(item);
        }
    }
    kept.truncate(MOST);
    let lost = total - kept.len();
    (kept, lost)
}

/// 갈래와 근거는 AI의 답이 아니라 합친 항목의 것을 쓴다. 갈래가 다른 항목을 합쳤으면 첫 항목과 같은 것만 받아들인다.
/// items는 앞 단계의 번호, 그 단계에서의 차례, 항목이다.
fn merge(raw: RawMerge, items: &[(usize, usize, &Found)]) -> (Vec<Found>, Vec<Dropped>) {
    let old = |n: usize| items[n].2.outdated || raw.outdated.contains(&(n as i64 + 1));
    let mut used = vec![false; items.len()];
    let mut kept = Vec::new();
    for Merged { text, from } in raw.items {
        let text = tidy(&text, 200);
        let from: Vec<usize> = evidence::known(&from, items.len()).into_iter().map(|n| n as usize - 1).collect();
        let from: Vec<usize> = from.iter().copied().filter(|&n| !used[n] && items[n].2.sort == items[from[0]].2.sort).collect();
        if text.is_empty() || from.is_empty() || kept.len() == MOST {
            continue;
        }
        let mut basis: Vec<i64> = from.iter().flat_map(|&n| items[n].2.basis.clone()).collect();
        basis.sort_unstable();
        basis.dedup();
        kept.push(Found { sort: items[from[0]].2.sort, text, basis, outdated: from.iter().all(|&n| old(n)) });
        from.into_iter().for_each(|n| used[n] = true);
    }
    let left = (0..items.len()).filter(|&n| !used[n]);
    let dropped = left.map(|n| Dropped { step: items[n].0, item: items[n].1, outdated: old(n) }).collect();
    (kept, dropped)
}

#[derive(Deserialize)]
struct RawIdeas {
    ideas: Vec<String>,
}

/// 끝난 정리의 남은 질문 하나와 사람이 적은 답에서 아이디어를 받는다. 보관하지 않는다.
/// 질문은 steps[step].found[question]이다. 통합에서 빠진 질문도 고를 수 있어 단계까지 받는다. 지금 주제에서 이어 가면 title과 board가 있다.
#[tauri::command]
pub async fn imagine(
    app: AppHandle,
    ai: Ai,
    call: u64,
    topic: String,
    id: String,
    step: usize,
    question: usize,
    answer: String,
    title: Option<String>,
    board: Value,
) -> Result<Vec<String>, Failure> {
    let digest: Option<Digest> = store::load_kept(&store::kept_file(&app, DIGESTS, &topic, &id)?)?;
    let digest = digest.ok_or_else(|| "정리한 것이 없습니다.".to_string())?;
    let found = digest.steps.last().and_then(|step| step.found.as_ref()).ok_or_else(|| "정리가 아직 끝나지 않았습니다.".to_string())?;
    let asked = digest.steps.get(step).and_then(|step| step.found.as_ref()?.get(question)).ok_or_else(|| "고른 질문을 찾지 못했습니다.".to_string())?;
    // 정리한 항목은 고른 발화 전체에서 나온 것이라, 모두 확인된 그대로일 때만 보낸다.
    check_allowed(&app, &topic, &id, ai, &digest.sent)?;
    let lines: Vec<Passage> = asked.basis.iter().filter_map(|&n| digest.sent.get(n as usize - 1).cloned()).collect();
    let context: Vec<Value> = found.iter().map(|item| json!({ "sort": item.sort, "text": item.text })).collect();
    let more = ai::about_notes(ai::has_imported(&board), ai::has_nested(&board));
    let request = json!({
        "question": asked.text, "answer": answer, "lines": evidence::numbered(&lines), "context": context, "topic": title, "board": board,
    });
    let raw: RawIdeas = ai::ask(app, &IMAGINING, more, ai, call, request).await?;
    let ideas: Vec<String> = raw.ideas.iter().map(|idea| tidy(idea, 200)).filter(|idea| !idea.is_empty()).take(5).collect();
    if ideas.is_empty() {
        return Err(format!("{}가 아이디어를 주지 않았습니다.", ai.label()).into());
    }
    Ok(ideas)
}

#[tauri::command(async)]
pub fn list_digests(app: AppHandle, topic: String) -> Result<Kept<Digest>, String> {
    let Kept { items, problems } = store::list_kept(&store::kept_dir(&app, DIGESTS, &topic)?)?;
    Ok(Kept { items: items.into_iter().map(marked).collect(), problems })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_changed_elsewhere_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("hossam-digest-{}", std::process::id()));
        let file = dir.join("s1.json");
        let digest = |made_at: u64, seen: &str| Digest { id: "s1".into(), made_at, sent: Vec::new(), steps: Vec::new(), seen: seen.into() };
        let Ran::Ok(first) = save(&file, digest(1, "")).unwrap() else { panic!("빈 자리에 쓰지 못함") };
        let Ran::Ok(_) = save(&file, digest(2, &first.seen)).unwrap() else { panic!("읽은 그대로인데 쓰지 못함") };
        let Ran::Conflict(name, mine) = save(&file, digest(3, &first.seen)).unwrap() else { panic!("바깥의 것을 덮음") };
        let left = load(&file).unwrap().unwrap().made_at;
        let Ran::Ok(_) = replace(&file, mine).unwrap() else { panic!("고른 것을 쓰지 못함") };
        let now = load(&file).unwrap().unwrap().made_at;
        let files = std::fs::read_dir(&dir).unwrap().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(name.contains("s1.conflict-"), "{name}");
        // 화면의 것과 폴더에 있던 것이 하나씩 사본으로 남는다.
        assert_eq!((left, now, files), (2, 3, 3));
    }
}
