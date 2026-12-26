//! 이 컴퓨터에 남은 Claude Code와 Codex의 작업 기록에서 주제와 관련된 것을 찾는다. 기록은 읽기만 한다.
//!
//! 기록은 몇 GB가 될 수 있어 한 줄씩 흘려 읽고, 찾은 작업의 짧은 글만 메모리에 남긴다.
//! 형식은 두 회사가 바꿀 수 있으므로, 아는 모양의 줄만 쓰고 나머지는 말없이 건너뛴다.

use crate::ai;
use crate::chat;
use regex::{bytes, Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::LazyLock;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};
use unicode_normalization::UnicodeNormalization;

const MAX_FOUND: usize = 12;
const MAX_LINES: usize = 5;
const MAX_LINE_CHARS: usize = 160;
const MAX_TERMS: usize = 16;
/// 주제의 낱말 가운데 이만큼(드문 낱말일수록 무겁게 셈)이 한 말 안에 함께 나와야 관련된 작업으로 본다.
const RELATED: f64 = 0.4;
/// 이보다 긴 줄은 대부분 도구 출력이나 그림이다.
const MAX_RECORD_LINE: usize = 4 * 1024 * 1024;

/// 마지막으로 시작한 검색의 번호. 이 번호가 아닌 검색은 스스로 멈춘다.
static LATEST: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize)]
pub struct Found {
    id: String,
    title: String,
    /// "Claude Code, Orca"처럼 어디서 한 작업인지.
    place: String,
    modified: u64,
    /// 화면에 보이고 그대로 보낼 글. 비밀번호처럼 보이는 값은 이미 가렸다.
    lines: Vec<String>,
}

/// words가 비어 있으면 topic과 관련된 작업을, 있으면 그 말이 모두 든 작업을 찾는다. 도중에 멈췄으면 None이다.
#[tauri::command]
pub async fn find_past(
    app: AppHandle,
    search: u64,
    topic: String,
    words: String,
) -> Result<Option<Vec<Found>>, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    LATEST.fetch_max(search, Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || find(&home, Search { run: search, latest: &LATEST }, &topic, &words))
        .await
        .map_err(|e| e.to_string())
}

/// 이보다 앞선 검색을 멈춘다.
#[tauri::command]
pub fn stop_past(search: u64) {
    LATEST.fetch_max(search, Ordering::SeqCst);
}

/// latest가 run이 아니게 되면 스스로 멈춘다.
#[derive(Clone, Copy)]
pub struct Search {
    pub run: u64,
    pub latest: &'static AtomicU64,
}

impl Search {
    fn stopped(self) -> bool {
        self.latest.load(Ordering::Relaxed) != self.run
    }
}

/// 낱말마다 한 자리씩 쓴 표시. best는 말 한 마디에서 가장 많이 나온 것, all은 기록 전체에서 나온 것이다.
#[derive(Default)]
pub struct Hit {
    best: u32,
    pub all: u32,
}

fn find(home: &Path, search: Search, topic: &str, words: &str) -> Option<Vec<Found>> {
    let by_words = !words.trim().is_empty();
    let terms = if by_words { word_terms(words) } else { topic_terms(topic) };
    if terms.is_empty() {
        return Some(Vec::new());
    }
    let records = record_files(home);
    let hits = each_record(&records, search, |record| hit(record, &terms, search))?;

    let weights: Vec<f64> = (0..terms.len())
        .map(|n| match hits.iter().filter(|(_, hit)| hit.all & (1 << n) != 0).count() {
            0 => 0.0,
            count => (1.0 + hits.len() as f64 / count as f64).ln(),
        })
        .collect();
    let total: f64 = weights.iter().sum();
    let known = weights.iter().filter(|weight| **weight > 0.0).count() as u32;
    let every = (1u32 << terms.len()) - 1;
    let mut ranked: Vec<(f64, &Record)> = hits
        .iter()
        .filter(|(_, hit)| {
            if by_words {
                hit.all == every
            } else {
                hit.best.count_ones() >= known.clamp(1, 2)
                    && weigh(hit.best, &weights) >= total * RELATED
            }
        })
        .map(|(n, hit)| (weigh(hit.best, &weights), &records[*n]))
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.modified.cmp(&a.1.modified)));

    let mut found = Vec::new();
    for (_, record) in ranked {
        if found.len() == MAX_FOUND {
            break;
        }
        found.extend(excerpt(record, &terms, &weights, search));
        if search.stopped() {
            return None;
        }
    }
    Some(found)
}

/// 화면과 다른 일이 느려지지 않도록 코어의 절반까지만, 많아도 넷만 쓴다.
/// 결과에는 기록의 차례를 함께 적는다. 차례대로 나오지는 않는다. 도중에 멈췄으면 None이다.
pub fn each_record<T: Send>(
    records: &[Record],
    search: Search,
    read: impl Fn(&Record) -> Option<T> + Sync,
) -> Option<Vec<(usize, T)>> {
    let threads = thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        while let Some((n, record)) = {
            let n = next.fetch_add(1, Ordering::Relaxed);
            records.get(n).map(|record| (n, record))
        } {
            if search.stopped() {
                break;
            }
            done.extend(read(record).map(|result| (n, result)));
        }
        done
    };
    let done = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect()
    });
    (!search.stopped()).then_some(done)
}

pub fn hit(record: &Record, terms: &[String], search: Search) -> Option<Hit> {
    let mut hit = Hit::default();
    let every = (1u32 << terms.len()) - 1;
    let usable = read_session(record, search, |event| {
        let text = match &event {
            Event::Title(text) | Event::Name(text) | Event::Human(text) | Event::Ai(text) => text,
            _ => return ControlFlow::Continue(()),
        };
        let mask = matches(text, terms);
        hit.all |= mask;
        if mask.count_ones() > hit.best.count_ones() {
            hit.best = mask;
        }
        // 한 마디에 모두 나왔으면 더 읽어도 달라지지 않는다.
        if mask == every { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    });
    usable.then_some(hit)
}

fn matches(text: &str, terms: &[String]) -> u32 {
    let lower = fold(text);
    terms
        .iter()
        .enumerate()
        .filter(|(_, term)| lower.contains(term.as_str()))
        .fold(0, |mask, (n, _)| mask | 1 << n)
}

fn weigh(mask: u32, weights: &[f64]) -> f64 {
    weights.iter().enumerate().filter(|(n, _)| mask & (1 << n) != 0).map(|(_, weight)| weight).sum()
}

/// 찾는 말이 든 문장을 뽑아 보낼 글을 만든다. 보일 글이 없으면 None이다.
fn excerpt(record: &Record, terms: &[String], weights: &[f64], search: Search) -> Option<Found> {
    let (mut place, mut title, mut name) = (None, None, None);
    let mut opening = None;
    let mut picks: Vec<(f64, usize, String)> = Vec::new();
    let mut count = 0;
    let usable = read_session(record, search, |event| {
        let (who, text) = match event {
            Event::Place(label) => {
                place = Some(label);
                return ControlFlow::Continue(());
            }
            Event::Title(text) => {
                title = Some(text);
                return ControlFlow::Continue(());
            }
            Event::Name(text) => {
                name = Some(text);
                return ControlFlow::Continue(());
            }
            Event::Human(text) => ("나", text),
            Event::Ai(text) => ("AI", text),
            _ => return ControlFlow::Continue(()),
        };
        // 줄을 나누거나 자르기 전에 가려야 값의 일부가 남지 않는다.
        for sentence in sentences(&hide_secrets(&text)) {
            count += 1;
            if opening.is_none() && who == "나" {
                opening = Some(sentence.clone());
            }
            let weight = weigh(matches(&sentence, terms), weights);
            let line = format!("{who}: {}", ai::tidy(&sentence, MAX_LINE_CHARS));
            if weight > 0.0 && !picks.iter().any(|(_, _, pick)| *pick == line) {
                picks.push((weight, count, line));
                if picks.len() > MAX_LINES {
                    let weakest = (0..picks.len()).min_by(|a, b| picks[*a].0.total_cmp(&picks[*b].0));
                    picks.remove(weakest.unwrap_or_default());
                }
            }
        }
        ControlFlow::Continue(())
    });
    if !usable {
        return None;
    }
    // 제목에만 찾는 말이 있으면 무슨 일이었는지 알 수 있게 첫 부탁을 보인다.
    if picks.is_empty() {
        picks.push((0.0, 0, format!("나: {}", ai::tidy(opening.as_ref()?, MAX_LINE_CHARS))));
    }
    picks.sort_by_key(|(_, order, _)| *order);
    let title = name.or(title).map(|title| hide_secrets(&title)).or(opening)?;
    let ai = record.source.label();
    Some(Found {
        id: record.id(),
        title: ai::tidy(&title, 60),
        place: place.flatten().map_or(ai.to_string(), |place: &str| format!("{ai}, {place}")),
        modified: record.modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
        lines: picks.into_iter().map(|(_, _, line)| line).collect(),
    })
}

/// 코드 블록과 표를 빼고 문장으로 나눈다.
fn sentences(text: &str) -> Vec<String> {
    let mut in_code = false;
    let mut sentences = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            in_code = !in_code;
        } else if !in_code && !line.starts_with('|') {
            let line = line.trim_start_matches(['-', '*', '#', '>', ' ']).replace("**", "");
            let parts = line.split_inclusive(". ").map(str::trim);
            sentences.extend(parts.filter(|part| part.chars().count() >= 6).map(String::from));
        }
    }
    sentences
}

/* ---------- 찾는 말 ---------- */

/// 찾을 때 견주는 모습. 맥의 파일 이름처럼 자모가 풀린 한글도 같은 글로 본다. 화면의 plainWords(ui/app.js)와 같다.
pub fn fold(text: &str) -> String {
    text.nfc().collect::<String>().to_lowercase()
}

pub fn word_terms(words: &str) -> Vec<String> {
    let mut terms: Vec<String> = words.split_whitespace().map(fold).collect();
    terms.sort();
    terms.dedup();
    terms.truncate(MAX_TERMS);
    terms
}

/// 주제에서 조사와 흔한 말을 떼어 낱말만 남긴다. 부분 일치로 찾으므로 정확한 원형이 아니어도 된다.
pub fn topic_terms(topic: &str) -> Vec<String> {
    const PARTICLES: &[&str] = &[
        "에서는", "으로는", "에서", "으로", "까지", "부터", "에게", "처럼", "보다", "을", "를", "은",
        "는", "의", "에", "로", "와", "과", "도", "만", "이", "가",
    ];
    const COMMON: &[&str] = &[
        "하는", "하고", "하기", "할까", "볼까", "해볼까", "열어", "싶은", "싶다", "싶어", "위한", "대한",
        "어떻게", "무엇", "무엇을", "그리고", "이번", "정리", "생각", "아이디어", "새로운", "만들기",
        "주제", "보드", "the", "and", "for", "with",
    ];
    let mut terms: Vec<String> = Vec::new();
    for word in fold(topic).split(|c: char| !c.is_alphanumeric()) {
        let stem = PARTICLES
            .iter()
            .filter_map(|particle| word.strip_suffix(particle))
            .find(|stem| stem.chars().count() >= 2)
            .unwrap_or(word);
        let common = COMMON.contains(&word) || COMMON.contains(&stem);
        if stem.chars().count() >= 2 && !common && !terms.iter().any(|term| term == stem) {
            terms.push(stem.to_string());
        }
    }
    terms.truncate(MAX_TERMS);
    terms
}

/* ---------- 기록 파일 ---------- */

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Claude,
    Codex,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Source::Claude => "Claude Code",
            Source::Codex => "Codex",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub source: Source,
    path: PathBuf,
    pub modified: SystemTime,
}

impl Record {
    pub fn id(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        // Codex는 일주일 넘게 쓰지 않은 기록을 압축한다. 압축되어도 같은 작업이다.
        name.trim_end_matches(".zst").trim_end_matches(".jsonl").to_string()
    }
}

/// Claude Code는 projects/<폴더>/<작업>.jsonl, Codex는 sessions/<년>/<월>/<일>/<작업>.jsonl[.zst]에 남긴다.
/// 더 깊은 곳에는 하위 에이전트의 기록과 도구 출력이 있어 보지 않는다.
pub fn record_files(home: &Path) -> Vec<Record> {
    let mut records = Vec::new();
    list_records(&home.join(".claude").join("projects"), Source::Claude, 1, &mut records);
    list_records(&home.join(".codex").join("sessions"), Source::Codex, 3, &mut records);
    records
}

/// 링크는 폴더든 파일이든 따라가지 않는다.
fn list_records(dir: &Path, source: Source, deeper: u32, records: &mut Vec<Record>) {
    if !fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let (Ok(kind), path) = (entry.file_type(), entry.path()) else { continue };
        if kind.is_dir() && deeper > 0 {
            list_records(&path, source, deeper - 1, records);
        } else if kind.is_file() && is_record(&path, source) {
            if let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) {
                records.push(Record { source, path, modified });
            }
        }
    }
}

fn is_record(path: &Path, source: Source) -> bool {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("jsonl") => true,
        // 압축하거나 푸는 중에는 둘 다 있을 수 있다.
        Some("zst") => source == Source::Codex && !path.with_extension("").exists(),
        _ => false,
    }
}

fn open(path: &Path) -> Option<Box<dyn BufRead>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // 목록을 만든 뒤에 링크로 바뀌었어도 따라가지 않는다.
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file: BufReader<File> = BufReader::with_capacity(256 * 1024, options.open(path).ok()?);
    if path.extension().is_some_and(|ext| ext == "zst") {
        let decoder = ruzstd::decoding::StreamingDecoder::new(file).ok()?;
        return Some(Box::new(BufReader::with_capacity(256 * 1024, decoder)));
    }
    Some(Box::new(file))
}

fn each_line(
    mut reader: Box<dyn BufRead>,
    search: Search,
    mut run: impl FnMut(&[u8]) -> ControlFlow<()>,
) {
    let mut line = Vec::new();
    let mut too_long = false;
    while !search.stopped() {
        // 읽다가 실패하면 여기까지 읽은 것만 쓴다.
        let Ok(chunk) = reader.fill_buf() else { return };
        if chunk.is_empty() {
            let _ = run(&line);
            return;
        }
        let end = memchr::memchr(b'\n', chunk);
        let part = &chunk[..end.unwrap_or(chunk.len())];
        too_long |= line.len() + part.len() > MAX_RECORD_LINE;
        if !too_long {
            line.extend_from_slice(part);
        }
        let used = part.len() + usize::from(end.is_some());
        reader.consume(used);
        if end.is_some() {
            if !too_long && run(&line).is_break() {
                return;
            }
            line.clear();
            too_long = false;
        }
    }
}

/* ---------- 기록에서 사람과 AI의 말만 고르기 ---------- */

pub enum Event {
    /// 작업한 폴더.
    Folder(String),
    /// 뒤에 오는 말의 시각.
    At(u64),
    /// 뒤에 오는 사람의 말이 이어지는 앞의 줄. 같은 줄에 둘이 이어지면 거기서 갈라진 것이다.
    After(String),
    /// 앞의 말을 되돌린 곳.
    Rewound,
    /// 다른 세션에서 갈라져 나왔다.
    Forked,
    /// 앞부분이 이 파일에 없고 다른 기록에 있다.
    Continued,
    Place(Option<&'static str>),
    /// AI가 지은 제목.
    Title(String),
    /// 사람이 지은 제목.
    Name(String),
    Human(String),
    Ai(String),
}

/// 사람이 대화하지 않고 프로그램이 부른 기록.
struct Automatic;

/// 쓸 수 있는 기록을 읽었으면 true다.
pub fn read_session(
    record: &Record,
    search: Search,
    mut run: impl FnMut(Event) -> ControlFlow<()>,
) -> bool {
    let Some(reader) = open(&record.path) else { return false };
    let (needle, parse): (&bytes::Regex, fn(&Value) -> Result<Vec<Event>, Automatic>) =
        match record.source {
            Source::Claude => (&CLAUDE_LINE, claude_events),
            Source::Codex => (&CODEX_LINE, codex_events),
        };
    let mut usable = true;
    each_line(reader, search, |line| {
        // JSON을 푸는 일이 느리므로 필요한 줄만 푼다. 문자열 안의 따옴표는 \"로 적혀 이 모양과 겹치지 않는다.
        if !needle.is_match(line) || memchr::memmem::find(line, TOOL_RESULT).is_some() {
            return ControlFlow::Continue(());
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return ControlFlow::Continue(());
        };
        match parse(&value) {
            Ok(events) => events.into_iter().try_for_each(&mut run),
            Err(Automatic) => {
                usable = false;
                ControlFlow::Break(())
            }
        }
    });
    usable && !search.stopped()
}

const TOOL_RESULT: &[u8] = br#""type":"tool_result""#;
static CLAUDE_LINE: LazyLock<bytes::Regex> = LazyLock::new(|| {
    bytes::Regex::new(r#""type":"(?:user|assistant|custom-title|ai-title)""#).unwrap()
});
static CODEX_LINE: LazyLock<bytes::Regex> = LazyLock::new(|| {
    bytes::Regex::new(
        r#""type":"(?:session_meta|UserMessage|AgentMessage|user_message|agent_message|thread_rolled_back)""#,
    )
    .unwrap()
});

fn claude_events(line: &Value) -> Result<Vec<Event>, Automatic> {
    let text = |key: &str| line[key].as_str().map(String::from);
    let kind = line["type"].as_str().unwrap_or_default();
    match kind {
        "custom-title" => return Ok(text("customTitle").map(Event::Name).into_iter().collect()),
        "ai-title" => return Ok(text("aiTitle").map(Event::Title).into_iter().collect()),
        "user" | "assistant" => {}
        _ => return Ok(Vec::new()),
    }
    let place = match line["entrypoint"].as_str() {
        Some("sdk-cli") => return Err(Automatic),
        Some("orca") => Some("Orca"),
        Some("cli") => Some("터미널"),
        Some("claude-vscode") => Some("VS Code"),
        Some("claude-desktop") => Some("클로드 데스크탑"),
        _ => None,
    };
    // 시스템이 넣은 안내, 압축한 요약, 하위 에이전트, 오류 문구는 나눈 말이 아니다.
    let marks = ["isMeta", "isCompactSummary", "isVisibleInTranscriptOnly", "isSidechain", "isApiErrorMessage"];
    let message = &line["message"];
    if marks.iter().any(|mark| line[mark] == true)
        || line["promptSource"] == "system"
        || message["model"] == "<synthetic>"
    {
        return Ok(Vec::new());
    }
    let said = said(&message["content"]);
    let event = if kind == "user" { human(said)?.map(Event::Human) } else { Some(Event::Ai(said)) };
    let after = text("parentUuid").filter(|_| matches!(event, Some(Event::Human(_)))).map(Event::After);
    let about = [text("cwd").map(Event::Folder), at(line), after];
    Ok([Event::Place(place)].into_iter().chain(about.into_iter().flatten()).chain(event).collect())
}

fn codex_events(line: &Value) -> Result<Vec<Event>, Automatic> {
    let payload = &line["payload"];
    if line["type"] == "session_meta" {
        if payload["source"] == "exec"
            || payload["source"].is_object()
            || payload["thread_source"] == "subagent"
        {
            return Err(Automatic);
        }
        let place = match payload["originator"].as_str() {
            Some("orca_desktop") => Some("Orca"),
            Some("codex-tui" | "codex_cli_rs") => Some("터미널"),
            Some("codex_vscode") => Some("VS Code"),
            _ => None,
        };
        let about = [
            payload["cwd"].as_str().map(|folder| Event::Folder(folder.into())),
            payload["forked_from_id"].is_string().then_some(Event::Forked),
            payload["history_base"].is_object().then_some(Event::Continued),
        ];
        return Ok([Event::Place(place)].into_iter().chain(about.into_iter().flatten()).collect());
    }
    let item = &payload["item"];
    let event = match (payload["type"].as_str(), item["type"].as_str()) {
        (Some("item_completed"), Some("UserMessage")) => human(said(&item["content"]))?.map(Event::Human),
        (Some("item_completed"), Some("AgentMessage")) if item["phase"] != "commentary" => {
            Some(Event::Ai(said(&item["content"])))
        }
        // 예전 기록의 모양.
        (Some("user_message"), _) => human(said(&payload["message"]))?.map(Event::Human),
        (Some("agent_message"), _) => Some(Event::Ai(said(&payload["message"]))),
        (Some("thread_rolled_back"), _) => Some(Event::Rewound),
        _ => None,
    };
    Ok(at(line).filter(|_| event.is_some()).into_iter().chain(event).collect())
}

fn at(line: &Value) -> Option<Event> {
    chat::millis(&line["timestamp"]).map(Event::At)
}

/// 내용은 글 하나이거나 조각의 목록이다. 생각, 도구 호출, 그림 조각에는 이 모양의 글이 없다.
fn said(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    let parts = content.as_array().into_iter().flatten();
    let texts = parts.filter(|part| part["type"] == "text" || part["type"] == "Text");
    texts.filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("\n")
}

/// 사람의 말 자리에 프로그램이 넣은 글을 뺀다.
fn human(text: String) -> Result<Option<String>, Automatic> {
    if ai::is_own_prompt(&text) {
        return Err(Automatic);
    }
    let text = without_notices(&REMINDER.replace_all(&text, "")).trim().to_string();
    let injected = TAG.is_match(&text) || text.starts_with("# AGENTS.md");
    Ok((!injected && !text.is_empty()).then_some(text))
}

const MAIL: &str = "──── From: ";
const MAIL_NOTE: &str = "[Agent mail. ";

/// Orca가 사용자 차례에 끼워 넣은 안내와 봇·워커의 메일을 빼고 사람이 쓴 줄만 남긴다.
/// 끝을 알 수 없는 안내를 만나면 그 뒤는 모두 뺀다. 사람의 글을 놓치는 편이 남의 글을 「나」로 보이는 것보다 낫다.
fn without_notices(text: &str) -> String {
    /// 이 줄부터는 사람이 쓴 글이 없다.
    const NOT_HUMAN: &[&str] = &[
        "This session is being continued from a previous conversation",
        "The user sent a new message while you were working",
        "[Orca sent this automation run",
        "[Orca: it is ",
        "[Orca: you are in your first run",
        // 봇이 워커에게 맡긴 일. 안내 뒤의 본문도 봇이 쓴 글이다.
        "You are working inside Orca",
    ];
    /// 뒤에 문서나 목록이 끝 표시 없이 붙는 안내.
    const WITH_BODY: &[&str] = &["[Your ", "[Orca rules update", "[Since your last message"];
    let starts = |line: &str, heads: &[&str]| heads.iter().any(|head| line.starts_with(head));

    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut kept = Vec::new();
    let mut n = 0;
    while let Some(line) = lines.get(n) {
        let rest = &lines[n + 1..];
        let skipped = if starts(line, NOT_HUMAN) {
            None
        } else if line.starts_with(MAIL) {
            mail_length(rest)
        } else if starts(line, WITH_BODY) {
            next_notice(rest)
        } else if line.starts_with("[Conversation context carried over") {
            rest.iter().position(|l| l.starts_with("[End of prior conversation")).map(|at| at + 1)
        } else if line.starts_with("[Orca: ") {
            notice_length(line, rest)
        } else {
            if !line.starts_with("[Request interrupted by user") {
                kept.push(*line);
            }
            Some(0)
        };
        match skipped {
            Some(count) => n += 1 + count,
            None => break,
        }
    }
    kept.join("\n")
}

fn next_notice(rest: &[&str]) -> Option<usize> {
    rest.iter().position(|line| {
        ["[Orca", "[Your ", MAIL].iter().any(|head| line.starts_with(head))
    })
}

/// 안내 한 줄 뒤에 「<<<」와 「>>>」로 묶은 자료가 바로 붙기도 하고, 안내의 대괄호가 그 뒤에서 닫히기도 한다.
fn notice_length(line: &str, rest: &[&str]) -> Option<usize> {
    let next = rest.first().copied().unwrap_or_default();
    let closed = line.ends_with(']');
    let Some(mark) = next.strip_prefix("<<<") else {
        return if closed && next.is_empty() { Some(0) } else { next_notice(rest) };
    };
    let end = rest.iter().position(|line| line.strip_prefix(">>>") == Some(mark))? + 1;
    if closed {
        return Some(end);
    }
    Some(end + rest[end..].iter().position(|line| line.ends_with(']'))? + 1)
}

/// 메일의 본문에도 비슷한 줄이 있을 수 있어 마지막 끝 표시까지 뺀다.
fn mail_length(rest: &[&str]) -> Option<usize> {
    let note = rest.iter().rposition(|line| line.starts_with(MAIL_NOTE) && line.ends_with(']'));
    let bar = |at: &usize| {
        let ruled = !rest[*at].is_empty() && rest[*at].chars().all(|c| c == '─');
        ruled && rest[at + 1..].iter().find(|l| !l.is_empty()).is_some_and(|l| l.starts_with("[Orca: "))
    };
    note.or_else(|| (0..rest.len()).rev().find(bar)).map(|at| at + 1)
}

static REMINDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<system-reminder>.*?</system-reminder>").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<[a-zA-Z][a-zA-Z_-]*[ >]").unwrap());

/* ---------- 가리기 ---------- */

pub const PRIVATE_KEY: &str =
    r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)";

/// 비밀번호, 토큰, 연락처처럼 보이는 값을 가린다. 모양으로만 찾으므로 다 가린다고 볼 수 없다.
pub fn hide_secrets(text: &str) -> String {
    let mut text = text.to_string();
    for (pattern, shown) in SECRETS.iter() {
        text = pattern.replace_all(&text, *shown).into_owned();
    }
    // 낱말로 보기 어려운 긴 글자열은 키일 수 있다.
    let hide_mixed = |found: &Captures| {
        let has = |test: fn(&u8) -> bool| found[0].as_bytes().iter().any(test);
        let mixed = has(u8::is_ascii_digit) && has(u8::is_ascii_alphabetic);
        if mixed { "(가림)".to_string() } else { found[0].to_string() }
    };
    LONG_WORD.replace_all(&text, hide_mixed).into_owned()
}

static LONG_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_+=-]{28,}").unwrap());
static SECRETS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (PRIVATE_KEY, "(가림)"),
        (r"\b(?:sk|pk|rk|gh[pousr]|github_pat|glpat|xox[a-z]|npm|hf)[-_][A-Za-z0-9_-]{12,}", "(가림)"),
        (r"\b(?:AKIA[0-9A-Z]{16}|AIza[A-Za-z0-9_-]{30,}|eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_.-]+)", "(가림)"),
        (r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}", "$1 (가림)"),
        (r"(://[^\s/:@]*:)[^\s/@]+@", "$1(가림)@"),
        (r"(?i)(--?(?:password|passwd|token|secret|api-?key)[ =])\S+", "$1(가림)"),
        (
            r#"(?i)((?:password|passwd|pwd|passcode|secret|token|api[ _-]?key|access[ _-]?key|비밀번호|비번|암호|토큰|인증 ?번호)["'`]?\s*(?:[:=]|은|는|이|가)\s*["'`]?)[!-~]{4,}"#,
            "$1(가림)",
        ),
        (r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+", "(가림)"),
        (r"\b01[016789][-. ]?\d{3,4}[-. ]?\d{4}\b", "(가림)"),
        (r"\b\d{6}-[1-8]\d{6}\b", "(가림)"),
        (r"\b(?:\d{4}[- ]){3}\d{4}\b", "(가림)"),
    ]
    .into_iter()
    .map(|(pattern, shown)| (Regex::new(pattern).unwrap(), shown))
    .collect()
});

#[cfg(test)]
mod tests {
    use super::*;

    /// 맥에서 만든 파일 이름과 복사한 글에는 한글의 자모가 풀려 있기도 하다.
    #[test]
    fn korean_is_found_whichever_way_it_is_composed() {
        let (whole, apart) = ("회의 기록", "\u{1112}\u{116c}\u{110b}\u{1174} \u{1100}\u{1175}\u{1105}\u{1169}\u{11a8}");
        for (text, words) in [(whole, apart), (apart, whole)] {
            assert_eq!(matches(text, &word_terms(words)), 0b11);
            assert_eq!(matches(text, &topic_terms(words)), 0b11);
        }
    }
}
