//! 내려받은 AI 대화를 읽어 발화마다 조각으로 나눈다. read.rs가 따로 띄운 프로세스 안에서만 부른다.
//!
//! 묶음의 구조는 두 회사의 공식 안내에 없고 실제 파일로 확인하지 못했다. 아래로 가정하고, 다르면 짐작하지 않고 멈춘다.
//! - 묶음은 ZIP이고 대화는 `conversations.json`이나 `conversations-000.json`처럼 번호가 붙은 파일에 있다.
//!   폴더 안에 있어도 된다. 이름이 다른 파일은 열지 않는다. 파일 하나는 대화의 목록(JSON 배열)이다.
//! - ChatGPT의 대화: `title`, `create_time`(초), `mapping`(번호 -> `parent`, `message`), `current_node`(마지막으로 보던 발화).
//!   발화는 `author.role`(user, assistant, system, tool)과 `content.content_type`, `content.parts`를 갖는다.
//! - Claude의 대화: `name`, `created_at`(ISO 시각), `chat_messages`(차례대로).
//!   발화는 `sender`(human, assistant)와 `content`(`type`이 text인 것의 `text`)나 `text`를 갖는다.

use crate::ai::tidy;
use crate::guard;
use crate::past::hide_secrets;
use crate::read::{self, Kind, Line, Piece, Reading, Who, TOO_LARGE};
use regex::Regex;
use serde::de::{Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::LazyLock;
use zip::ZipArchive;

/// 묶음 안의 대화 파일을 모두 풀었을 때의 크기. 흘려 읽으므로 메모리에는 한 대화만 올라간다.
const MAX_CHATS: u64 = 500 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;
const UNKNOWN: &str = "알아볼 수 없는 구조라 읽지 않았습니다. 필요한 대화를 MD나 TXT 파일로 저장해 고르거나, 글을 직접 붙여 넣어 주세요.";
const NO_CHATS: &str = "묶음에서 대화 파일(conversations.json)을 찾지 못했습니다. 필요한 대화를 MD나 TXT 파일로 저장해 고르거나, 글을 직접 붙여 넣어 주세요.";
const NOT_OPENED: &str = "묶음을 열지 못했습니다. 망가졌거나 암호가 걸린 파일일 수 있습니다.";

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Service {
    #[serde(rename = "ChatGPT")]
    ChatGpt,
    Claude,
    #[serde(rename = "Claude Code")]
    ClaudeCode,
    Codex,
}

/// 목록에 보일 대화 하나. file과 at은 묶음 안의 자리다.
#[derive(Serialize, Deserialize)]
pub struct Head {
    pub file: String,
    pub at: usize,
    pub service: Service,
    pub title: String,
    /// 대화를 시작한 때. 묶음에서 읽지 못했으면 없다.
    pub time: Option<u64>,
}

#[derive(Serialize, Deserialize)]
pub struct Listing {
    pub chats: Vec<Head>,
    /// 구조를 알아볼 수 없어 목록에 넣지 않은 대화.
    pub skipped: usize,
}

/// 읽을 묶음과, 하나만 읽을 때의 자리.
#[derive(Serialize, Deserialize)]
pub struct Wanted {
    pub path: String,
    pub file: String,
    pub at: usize,
}

/// 대화의 본문은 읽고 바로 버린다.
#[derive(Deserialize)]
struct RawHead {
    title: Option<Value>,
    name: Option<Value>,
    create_time: Option<Value>,
    created_at: Option<Value>,
    mapping: Option<IgnoredAny>,
    chat_messages: Option<IgnoredAny>,
}

pub fn list(path: &str) -> Result<Listing, String> {
    let mut listing = Listing { chats: Vec::new(), skipped: 0 };
    open_each(path, |file, json| {
        let heads: Vec<RawHead> = serde_json::from_reader(json)?;
        for (at, head) in heads.into_iter().enumerate() {
            let (service, title, time) = match head {
                RawHead { mapping: Some(_), title, create_time, .. } => (Service::ChatGpt, title, create_time),
                RawHead { chat_messages: Some(_), name, created_at, .. } => (Service::Claude, name, created_at),
                _ => {
                    listing.skipped += 1;
                    continue;
                }
            };
            let title = tidy(&hide_secrets(&read::visible(title.as_ref().and_then(Value::as_str).unwrap_or_default())), 120);
            let title = if title.is_empty() { "제목 없는 대화".into() } else { title };
            listing.chats.push(Head { file: file.into(), at, service, title, time: time.as_ref().and_then(millis) });
        }
        Ok(())
    })?;
    if listing.chats.is_empty() {
        return Err(UNKNOWN.into());
    }
    Ok(listing)
}

pub fn one(wanted: &Wanted) -> Result<Reading, String> {
    let mut found = None;
    open_each(&wanted.path, |file, json| {
        if file == wanted.file {
            found = serde_json::Deserializer::from_reader(json).deserialize_seq(Nth(wanted.at))?;
        }
        Ok(())
    })?;
    let chat = found.ok_or(UNKNOWN)?;
    if chat["mapping"].is_object() { chatgpt(&chat) } else { claude(&chat) }
}

/// 목록의 몇 번째 하나만 메모리에 올린다.
struct Nth(usize);

impl<'de> Visitor<'de> for Nth {
    type Value = Option<Value>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("대화의 목록")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Option<Value>, A::Error> {
        for _ in 0..self.0 {
            if seq.next_element::<IgnoredAny>()?.is_none() {
                return Ok(None);
            }
        }
        let found = seq.next_element()?;
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(found)
    }
}

/// 대화가 든 파일만 이름의 차례로 연다. 디스크에 풀지 않고, 묶음의 다른 파일은 열지 않는다.
fn open_each(path: &str, mut work: impl FnMut(&str, &mut dyn Read) -> serde_json::Result<()>) -> Result<(), String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|/)conversations(?:-\d+)?\.json$").unwrap());
    let mut left = MAX_CHATS;
    let mut read_one = |name: &str, from: &mut dyn Read| {
        let mut json = BufReader::new(from.take(left + 1));
        let result = work(name, &mut json);
        left = json.get_ref().limit().checked_sub(1).ok_or(TOO_LARGE)?;
        result.map_err(|_| UNKNOWN.to_string())
    };
    let mut file = guard::open(Path::new(path), None)?;
    if !path.to_lowercase().ends_with(".zip") {
        return read_one("", &mut file);
    }
    let mut zip = ZipArchive::new(BufReader::new(file)).map_err(|_| NOT_OPENED)?;
    if zip.len() > MAX_ENTRIES {
        return Err(TOO_LARGE.into());
    }
    let names = zip.file_names().filter_map(Result::ok).map(String::from);
    let mut names: Vec<String> = names.filter(|name| NAME.is_match(name)).collect();
    names.sort_unstable();
    if names.is_empty() {
        return Err(NO_CHATS.into());
    }
    for name in names {
        read_one(&name, &mut zip.by_name(&name).map_err(|_| NOT_OPENED)?)?;
    }
    Ok(())
}

/// ChatGPT는 초, Claude는 세계 표준시의 ISO 글로 적는다. 다른 모양이면 날짜를 모르는 것으로 둔다.
pub fn millis(value: &Value) -> Option<u64> {
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(?:\.\d+)?(?:Z|\+00:00)$").unwrap()
    });
    if let Some(seconds) = value.as_f64() {
        return (seconds > 0.0).then_some((seconds * 1000.0) as u64);
    }
    let found = ISO.captures(value.as_str()?)?;
    let [year, month, day, hour, minute, second] = [1, 2, 3, 4, 5, 6].map(|n| found[n].parse::<u64>().unwrap_or_default());
    if year < 1970 || !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    // 3월을 한 해의 처음으로 보면 윤일이 맨 끝에 온다.
    let year = if month < 3 { year - 1 } else { year };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (153 * ((month + 9) % 12) + 2) / 5 + day - 1 - 719_468;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

/* ---------- 묶음의 대화 하나 ---------- */

/// 발화 하나에서 글만 모은 것. other는 그림이나 첨부처럼 글이 아니어서 뺀 개수다.
#[derive(Default)]
struct Said {
    text: Vec<String>,
    other: usize,
}

/// 갈라진 대화는 마지막으로 보던 갈래만 읽는다.
fn chatgpt(chat: &Value) -> Result<Reading, String> {
    let nodes = chat["mapping"].as_object().ok_or(UNKNOWN)?;
    let mut path = Vec::new();
    let mut next = chat["current_node"].as_str();
    while let Some(id) = next {
        let node = nodes.get(id).ok_or(UNKNOWN)?;
        // 부모를 따라가다 제자리로 돌아오는 파일이면 멈춘다.
        if path.len() == nodes.len() {
            return Err(UNKNOWN.into());
        }
        path.push(id);
        next = node["parent"].as_str();
    }
    path.reverse();
    let lines = path.iter().filter_map(|id| chatgpt_line(&nodes[*id]["message"])).collect();
    let mut reading = spoken(lines)?;
    let seen: HashSet<&str> = path.into_iter().collect();
    let elsewhere = nodes.iter().filter(|(id, _)| !seen.contains(id.as_str()));
    let left = elsewhere.filter_map(|(_, node)| chatgpt_line(&node["message"])).filter(|(_, said)| !said.text.is_empty()).count();
    if left > 0 {
        reading.notes.push(format!("고쳐 묻거나 답을 다시 받아 갈라진 대화입니다. 마지막으로 보던 갈래만 읽었고, 다른 갈래의 발화 {left}개는 넣지 않았습니다."));
    }
    Ok(reading)
}

/// 화면에 보이지 않는 안내와 도구의 출력은 None이다.
fn chatgpt_line(message: &Value) -> Option<(Who, Said)> {
    let who = match message["author"]["role"].as_str()? {
        "user" => Who::Me,
        "assistant" => Who::Ai,
        "system" | "tool" => return None,
        _ => Who::Unknown,
    };
    let to_tool = message["recipient"].as_str().is_some_and(|to| to != "all");
    if to_tool || message["metadata"]["is_visually_hidden_from_conversation"] == true {
        return None;
    }
    let content = &message["content"];
    if !matches!(content["content_type"].as_str(), Some("text" | "multimodal_text")) {
        return Some((who, Said { other: 1, ..Said::default() }));
    }
    let mut said = Said::default();
    for part in content["parts"].as_array().into_iter().flatten() {
        let voice = part["content_type"] == "audio_transcription";
        match part.as_str().or(part["text"].as_str().filter(|_| voice)) {
            Some(text) => said.text.push(text.into()),
            None => said.other += 1,
        }
    }
    Some((who, said))
}

fn claude(chat: &Value) -> Result<Reading, String> {
    let messages = chat["chat_messages"].as_array().ok_or(UNKNOWN)?;
    let mut lines = Vec::new();
    for message in messages {
        let who = match message["sender"].as_str().ok_or(UNKNOWN)? {
            "human" => Who::Me,
            "assistant" => Who::Ai,
            _ => Who::Unknown,
        };
        let mut said = Said::default();
        for part in message["content"].as_array().into_iter().flatten() {
            match part["text"].as_str().filter(|_| part["type"] == "text") {
                Some(text) => said.text.push(text.into()),
                None => said.other += 1,
            }
        }
        if said.text.is_empty() {
            said.text.extend(message["text"].as_str().map(String::from));
        }
        let attached = ["attachments", "files"].iter().filter_map(|key| message[*key].as_array());
        said.other += attached.map(Vec::len).sum::<usize>();
        lines.push((who, said));
    }
    let mut reading = spoken(lines)?;
    let mut parents = HashSet::new();
    if messages.iter().filter_map(|message| message["parent_message_uuid"].as_str()).any(|parent| !parents.insert(parent)) {
        reading.notes.push("고쳐 묻거나 답을 다시 받은 곳이 있는 대화입니다. 어느 갈래를 마지막으로 봤는지 적혀 있지 않아 모두 차례대로 읽었습니다. 필요 없는 발화는 빼 주세요.".into());
    }
    Ok(reading)
}

fn spoken(lines: Vec<(Who, Said)>) -> Result<Reading, String> {
    let other: usize = lines.iter().map(|(_, said)| said.other).sum();
    let (mut pieces, mut number) = (Vec::new(), 1);
    for (who, said) in lines {
        let spoken = utterance(number, who, &said.text.join("\n"));
        number += usize::from(!spoken.is_empty());
        pieces.extend(spoken);
    }
    if pieces.is_empty() {
        return Err(UNKNOWN.into());
    }
    let mut notes = Vec::new();
    if other > 0 {
        notes.push(format!("그림, 첨부, AI의 작업 과정처럼 글이 아닌 것 {other}개는 넣지 않았습니다."));
    }
    Ok(Reading { pieces, notes })
}

/// 발화 하나를 조각으로 나눈다. 글이 없으면 비어 있다.
pub fn utterance(number: usize, who: Who, text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    read::block(Kind::Text, &format!("발화 {number}"), text, &mut pieces);
    named(&mut pieces, who);
    pieces
}

/// 발화 하나에서 나온 조각에 발화자를 적는다. 조각이 있으면 1, 빈 발화이면 0이다.
fn named(pieces: &mut [Piece], who: Who) -> usize {
    for piece in pieces.iter_mut() {
        piece.who = Some(who);
    }
    usize::from(!pieces.is_empty())
}

/* ---------- MD, TXT, 붙여 넣은 글 ---------- */

/// 「나:」, 「**ChatGPT:**」, 「## User」처럼 줄 앞에 적힌 표시로 발화를 나눈다. 표시가 없으면 문단마다 나누고 발화자는 불명이다.
pub fn from_text(text: &str) -> Reading {
    const NAMES: &str = r"(나|사용자|me|you|user|human)|ai|인공지능|(?:chat|챗)\s?gpt|gpt[-\w.]*|claude|클로드|gemini|제미나이|assistant|어시스턴트";
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        let name = format!(r"(?:{NAMES})(?:\s+said|의 말)?");
        let with_colon = format!(r"(?:#+\s+)?(?:\*\*)?{name}\s*(?:\*\*\s*[::]|[::]\s*(?:\*\*)?)");
        let alone = format!(r"(?:#+\s+(?:\*\*)?|\*\*){name}(?:\*\*)?\s*$");
        Regex::new(&format!(r"(?i)^\s*(?:{with_colon}|{alone})\s*")).unwrap()
    });
    let mut lines = read::lines_of(text);
    read::hide_keys(&mut lines);
    let mut said: Vec<(Who, Vec<Line>)> = Vec::new();
    let mut labelled = false;
    for mut line in lines {
        let label = LABEL.captures(&line.text).map(|found| {
            let mine = found.get(1).or(found.get(2)).is_some();
            (if mine { Who::Me } else { Who::Ai }, found[0].len())
        });
        if let Some((who, length)) = label {
            labelled = true;
            line.text.drain(..length);
            said.push((who, vec![line]));
        } else if let Some((_, lines)) = said.last_mut().filter(|_| labelled || !line.text.trim().is_empty()) {
            lines.push(line);
        } else {
            said.push((Who::Unknown, vec![line]));
        }
    }
    let (mut pieces, mut number) = (Vec::new(), 1);
    for (who, lines) in said {
        let before = pieces.len();
        read::cut(Kind::Text, &format!("발화 {number}"), "줄", true, &lines, &mut pieces);
        number += named(&mut pieces[before..], who);
    }
    let note = if labelled {
        "글에 적힌 「나:」, 「ChatGPT:」 같은 표시로 발화자를 나눴습니다. 맞는지 확인해 주세요."
    } else {
        "발화자를 알려 주는 표시를 찾지 못해 문단마다 나누고 모두 불명으로 두었습니다. 발화자를 직접 정해 주세요."
    };
    Reading { pieces, notes: vec![note.into()] }
}
