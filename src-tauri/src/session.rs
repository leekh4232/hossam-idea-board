//! 이 컴퓨터에 남은 Claude Code와 Codex의 세션을 목록으로 보이고, 고른 하나에서 사람과 AI의 말을 읽는다.
//!
//! 기록을 찾고 고르는 규칙은 past.rs의 것을 그대로 쓴다. 고른 세션은 read.rs가 따로 띄운 프로세스 안에서만 읽는다.
//! 갈라진 곳은 어느 쪽이 마지막인지 짐작해 버리지 않고, 파일에 적힌 차례대로 모두 읽고 알린다.

use crate::ai::tidy;
use crate::chat::{self, Service};
use crate::past::{self, each_record, hide_secrets, read_session, Event, Record, Search};
use crate::read::{self, Piece, Reading, Who, MAX_CHARS, MAX_PIECES};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ops::{ControlFlow, Range};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, Manager};

/// 한 번에 이만큼은 채워 보인다. 제목이 기록의 끝에 있기도 해 보일 것만 끝까지 읽는다.
const PAGE: usize = 20;
const TITLE_CHARS: usize = 60;
const GONE: &str = "세션의 기록을 읽지 못했습니다. 그 사이에 지워졌거나 옮겨졌을 수 있습니다. 목록을 다시 찾거나, 대화를 복사해 붙여 넣어 주세요.";
const NO_TALK: &str = "이 세션에서 사람과 AI가 나눈 말을 찾지 못했습니다. 기록의 형식이 바뀌었을 수 있습니다. 필요한 대화를 복사해 붙여 넣어 주세요.";

/// 마지막으로 만들기 시작한 목록의 번호. 「지난 작업」의 검색과 서로 멈추게 하지 않으려고 따로 둔다.
static LATEST: AtomicU64 = AtomicU64::new(0);

/// 목록에 보일 기록을 최근 것부터 둔 것. 화면은 번호만 알고 경로를 정하지 못한다.
#[derive(Default)]
pub struct Sessions(Mutex<Vec<Record>>);

/// 읽을 세션과, 길 때 고른 범위의 차례.
#[derive(Serialize, Deserialize)]
struct Wanted {
    record: Record,
    part: Option<usize>,
}

impl Sessions {
    /// 따로 띄운 프로세스에 넘길 글.
    pub fn wanted(&self, id: &str, part: Option<usize>) -> Result<Vec<u8>, String> {
        let records = self.0.lock().unwrap();
        let record = records.iter().find(|record| record.id() == id).ok_or(GONE)?.clone();
        serde_json::to_vec(&Wanted { record, part }).map_err(|e| e.to_string())
    }
}

#[derive(Serialize)]
pub struct Session {
    id: String,
    title: String,
    service: Service,
    /// 마지막으로 말한 때.
    time: u64,
    folder: Option<String>,
    forked: bool,
}

#[derive(Serialize)]
pub struct Page {
    sessions: Vec<Session>,
    /// 더 볼 것이 있으면 다음에 읽을 자리.
    next: Option<usize>,
    /// 찾은 기록 파일의 개수. 대화가 없어 목록에 넣지 않은 것도 센다.
    files: usize,
}

/// 최근 것부터 준다. words가 있으면 그 낱말이 모두 든 세션만 준다. 도중에 멈췄으면 None이다.
#[tauri::command]
pub async fn list_sessions(app: AppHandle, search: u64, words: String, from: usize) -> Result<Option<Page>, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    LATEST.fetch_max(search, Ordering::SeqCst);
    let search = Search { run: search, latest: &LATEST };
    let work = move || {
        let kept = app.state::<Sessions>();
        if from == 0 {
            *kept.0.lock().unwrap() = newest(&home, &words, search)?;
        }
        let records = kept.0.lock().unwrap().clone();
        page(&home, &records, from, search)
    };
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())
}

/// 이보다 앞서 만들던 목록을 멈춘다.
#[tauri::command]
pub fn stop_sessions(search: u64) {
    LATEST.fetch_max(search, Ordering::SeqCst);
}

fn newest(home: &Path, words: &str, search: Search) -> Option<Vec<Record>> {
    let mut records = past::record_files(home);
    let terms = past::word_terms(words);
    if !terms.is_empty() {
        let every = (1u32 << terms.len()) - 1;
        let hits = each_record(&records, search, |record| past::hit(record, &terms, search))?;
        records = hits.iter().filter(|(_, hit)| hit.all == every).map(|(n, _)| records[*n].clone()).collect();
    }
    records.sort_by_key(|record| std::cmp::Reverse(record.modified));
    Some(records)
}

fn page(home: &Path, records: &[Record], from: usize, search: Search) -> Option<Page> {
    let (mut sessions, mut next) = (Vec::new(), from);
    for some in records.get(from..).unwrap_or_default().chunks(PAGE) {
        let mut found = each_record(some, search, |record| session(record, home, search))?;
        found.sort_by_key(|(n, _)| *n);
        sessions.extend(found.into_iter().map(|(_, session)| session));
        next += some.len();
        if sessions.len() >= PAGE {
            break;
        }
    }
    Some(Page { sessions, next: (next < records.len()).then_some(next), files: records.len() })
}

/// 사람이 한 말이 없으면 None이다. 봇이 워커에게 맡긴 세션이 그렇다.
fn session(record: &Record, home: &Path, search: Search) -> Option<Session> {
    let mut about = About::default();
    let usable = read_session(record, search, |event| {
        about.add(&event);
        ControlFlow::Continue(())
    });
    about.opening.as_ref().filter(|_| usable)?;
    let folder = about.folder.as_deref().map(|folder| match Path::new(folder).strip_prefix(home) {
        Ok(rest) => read::visible(&Path::new("~").join(rest).to_string_lossy()),
        Err(_) => read::visible(folder),
    });
    Some(Session {
        id: record.id(),
        title: about.title(),
        service: service(record),
        time: about.time_or(record),
        folder,
        forked: about.forked,
    })
}

fn service(record: &Record) -> Service {
    match record.source {
        past::Source::Claude => Service::ClaudeCode,
        past::Source::Codex => Service::Codex,
    }
}

/// 세션에서 말이 아닌 것.
#[derive(Default)]
struct About {
    name: Option<String>,
    title: Option<String>,
    /// 사람이 처음 한 말. 제목이 없을 때 쓴다.
    opening: Option<String>,
    folder: Option<String>,
    time: Option<u64>,
    parents: HashSet<String>,
    rewound: bool,
    forked: bool,
    continued: bool,
}

impl About {
    fn add(&mut self, event: &Event) {
        match event {
            Event::Name(text) => self.name = Some(text.clone()),
            Event::Title(text) => self.title = Some(text.clone()),
            Event::Human(text) if self.opening.is_none() => self.opening = Some(text.clone()),
            // 도중에 폴더를 옮기거나 다른 세션의 기록이 섞여 있어도 시작한 폴더를 보인다.
            Event::Folder(folder) if self.folder.is_none() => self.folder = Some(folder.clone()),
            Event::At(time) => self.time = Some(*time),
            Event::After(parent) => self.rewound |= !self.parents.insert(parent.clone()),
            Event::Rewound => self.rewound = true,
            Event::Forked => self.forked = true,
            Event::Continued => self.continued = true,
            _ => {}
        }
    }

    fn title(&self) -> String {
        let title = self.name.as_ref().or(self.title.as_ref()).or(self.opening.as_ref());
        short(title.map_or("제목 없는 세션", String::as_str))
    }

    fn time_or(&self, record: &Record) -> u64 {
        let modified = || record.modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        self.time.unwrap_or_else(modified)
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = vec!["사람과 AI가 나눈 말만 읽었습니다. 도구 출력, 시스템 안내, 압축 요약, 하위 에이전트의 기록, 봇과 워커의 지시문과 메일은 뺐고, 4MB가 넘는 줄은 건너뛰었습니다."];
        if self.rewound {
            notes.push("되돌리거나 고쳐 물어 갈라진 곳이 있는 세션입니다. 어느 갈래도 버리지 않고 적힌 차례대로 모두 읽었습니다. 필요 없는 발화는 빼 주세요.");
        }
        if self.continued {
            notes.push("다른 기록에서 이어진 세션입니다. 앞부분은 그 기록에만 있어 여기에는 없습니다. 필요하면 앞의 세션도 따로 가져와 주세요.");
        } else if self.forked {
            notes.push("다른 세션에서 갈라져 나온 세션입니다. 앞부분이 그 세션과 겹칠 수 있습니다.");
        }
        notes.into_iter().map(String::from).collect()
    }
}

/// 자르기 전에 가려야 값의 일부가 남지 않는다.
fn short(text: &str) -> String {
    tidy(&hide_secrets(&read::visible(text)), TITLE_CHARS)
}

/* ---------- 고른 세션 하나 ---------- */

#[derive(Serialize, Deserialize)]
pub struct Talk {
    pub title: String,
    pub service: Service,
    pub time: u64,
    /// 한 번에 읽을 수 있는 양을 넘었을 때 고를 범위. 이때는 reading이 없다.
    pub parts: Vec<Part>,
    pub reading: Option<Reading>,
}

/// 범위 하나. first와 last는 발화의 번호다.
#[derive(Serialize, Deserialize)]
pub struct Part {
    first: usize,
    last: usize,
    from: Option<u64>,
    to: Option<u64>,
    /// 그 범위에서 사람이 처음 한 말.
    opening: String,
}

struct Turn {
    pieces: Vec<Piece>,
    time: Option<u64>,
}

/// 따로 띄운 프로세스 안에서만 부른다.
pub fn read_talk(input: &[u8]) -> Result<Talk, String> {
    let Wanted { record, part } = serde_json::from_slice(input).map_err(|_| GONE)?;
    let (mut about, mut turns) = (About::default(), Vec::new());
    // 이 프로세스에서는 목록을 만들지 않으므로 번호가 0 그대로여서 멈추지 않는다.
    let usable = read_session(&record, Search { run: 0, latest: &LATEST }, |event| {
        about.add(&event);
        let (who, text) = match event {
            Event::Human(text) => (Who::Me, text),
            Event::Ai(text) => (Who::Ai, text),
            _ => return ControlFlow::Continue(()),
        };
        let pieces = chat::utterance(turns.len() + 1, who, &text);
        if !pieces.is_empty() {
            turns.push(Turn { pieces, time: about.time });
        }
        ControlFlow::Continue(())
    });
    if !usable {
        return Err(GONE.into());
    }
    if turns.is_empty() {
        return Err(NO_TALK.into());
    }
    let ranges = split(&turns);
    let mut talk = Talk { title: about.title(), service: service(&record), time: about.time_or(&record), parts: Vec::new(), reading: None };
    if ranges.len() > 1 && part.is_none() {
        talk.parts = ranges.into_iter().map(|range| describe(&turns, range)).collect();
        return Ok(talk);
    }
    let range = ranges.get(part.unwrap_or_default()).ok_or(GONE)?.clone();
    let mut notes = about.notes();
    if ranges.len() > 1 {
        let spot = format!("발화 {}~{}", range.start + 1, range.end);
        notes.push(format!("긴 세션이라 발화 {}개 가운데 고른 범위({spot})만 읽었습니다.", turns.len()));
        talk.title.push_str(&format!(" ({spot})"));
    }
    let pieces = turns.drain(range).flat_map(|turn| turn.pieces).collect();
    talk.reading = Some(read::finish(Reading { pieces, notes })?);
    Ok(talk)
}

/// 발화의 가운데를 자르지 않고, 한 번에 읽을 수 있는 양마다 나눈다. 뒤에 말이 더 붙어도 앞의 범위는 바뀌지 않는다.
fn split(turns: &[Turn]) -> Vec<Range<usize>> {
    let (mut ranges, mut start, mut count, mut chars) = (Vec::new(), 0, 0, 0);
    for (n, Turn { pieces, .. }) in turns.iter().enumerate() {
        let more = read::chars_in(pieces);
        if n > start && (count + pieces.len() > MAX_PIECES || chars + more > MAX_CHARS) {
            ranges.push(start..n);
            (start, count, chars) = (n, 0, 0);
        }
        count += pieces.len();
        chars += more;
    }
    ranges.push(start..turns.len());
    ranges
}

fn describe(turns: &[Turn], range: Range<usize>) -> Part {
    let some = &turns[range.clone()];
    let mine = some.iter().find(|turn| turn.pieces[0].who == Some(Who::Me));
    Part {
        first: range.start + 1,
        last: range.end,
        from: some[0].time,
        to: some[some.len() - 1].time,
        opening: short(&mine.unwrap_or(&some[0]).pieces[0].text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_talk_and_offers_ranges() {
        let line = |kind: &str, parent: &str, content: &str| {
            format!(r#"{{"type":"{kind}","parentUuid":"{parent}","cwd":"/tmp/work","timestamp":"2026-12-24T01:02:03.004Z","message":{{"content":{content}}}}}"#)
        };
        let lines = [
            line("user", "a", r#""첫 질문""#),
            line("user", "b", r#"[{"type":"tool_result","content":"도구 출력"}]"#),
            line("assistant", "c", r#"[{"type":"text","text":"첫 답"}]"#),
            line("user", "a", r#""고쳐 물은 질문""#),
        ];
        let dir = std::env::temp_dir().join(format!("hib-session-{}", std::process::id()));
        let folder = dir.join(".claude/projects/work");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("one.jsonl"), lines.join("\n")).unwrap();
        let record = past::record_files(&dir).remove(0);
        let read = |part| read_talk(&serde_json::to_vec(&Wanted { record: record.clone(), part }).unwrap()).unwrap();

        let talk = read(None);
        let reading = talk.reading.unwrap();
        let texts: Vec<&str> = reading.pieces.iter().map(|piece| piece.text.as_str()).collect();
        assert_eq!((talk.title.as_str(), texts), ("첫 질문", vec!["첫 질문", "첫 답", "고쳐 물은 질문"]));
        assert_eq!(reading.notes.len(), 2);

        let many: Vec<String> = (0..=MAX_PIECES).map(|n| line("user", &n.to_string(), &format!(r#""말 {n}""#))).collect();
        std::fs::write(folder.join("one.jsonl"), many.join("\n")).unwrap();
        let spots: Vec<(usize, usize)> = read(None).parts.iter().map(|part| (part.first, part.last)).collect();
        assert_eq!(spots, [(1, MAX_PIECES), (MAX_PIECES + 1, MAX_PIECES + 1)]);
        assert_eq!(read(Some(1)).reading.unwrap().pieces[0].place, format!("발화 {}", MAX_PIECES + 1));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
