//! 자료에서 글을 뽑아 위치가 있는 조각으로 나눈다.
//!
//! 파일과 웹페이지는 믿을 수 없는 자료다. 앱이 자기 자신을 따로 띄워 그 안에서만 읽으므로,
//! 망가진 파일이나 압축 폭탄을 만나도 그 프로세스만 끝나고 앱은 그대로 남는다.

use crate::ai::tidy;
use crate::chat::{self, Wanted};
use crate::past::{hide_secrets, PRIVATE_KEY};
use crate::session;
use encoding_rs::{Encoding, EUC_KR, UTF_8};
use pdf_oxide::{layout::TextSpan, PdfDocument};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use regex::{bytes, Captures, Regex};
use scraper::{ElementRef, Html, Node, Selector};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::io::{Cursor, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::LazyLock;
use std::time::Duration;
use std::{env, panic, thread};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use url::Url;
use zip::ZipArchive;

/// 고른 파일과 내려받는 파일의 크기.
pub const MAX_FILE: u64 = 20 * 1024 * 1024;
/// 웹페이지와, docx 안의 문서 하나를 풀었을 때의 크기.
const MAX_PAGE: u64 = 5 * 1024 * 1024;
const MAX_UNZIPPED: u64 = 50 * 1024 * 1024;
/// 자료 하나를 읽는 동안 쓸 수 있는 메모리. PDF의 압축을 푼 크기도 이것으로 막는다.
const MAX_MEMORY: isize = 1024 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(20);
/// 주소 하나에서 내려받는 시간. 읽을 시간을 남긴다.
const MAX_FETCH_TIME: Duration = Duration::from_secs(15);
const MAX_PDF_PAGES: usize = 500;
const MAX_REDIRECTS: usize = 5;
pub const MAX_CHARS: usize = 1_000_000;
pub const MAX_PIECES: usize = 3000;
/// 이보다 긴 절, 쪽, 셀은 줄이나 띄어쓰기에서 나눈다.
const PIECE_CHARS: usize = 2000;

const FLAG: &str = "--read-source";
const TIMED_OUT: i32 = 11;
const TOO_MUCH_MEMORY: i32 = 12;

const BROKEN: &str = "파일이 망가졌거나 알 수 없는 형식이라 읽지 못했습니다.";
const LOCKED: &str = "암호가 걸린 파일이라 읽지 못했습니다.";
const LOGIN: &str = "로그인이 필요한 페이지라 읽지 못했습니다.";
pub const TOO_LARGE: &str = "자료가 너무 커서 읽지 못했습니다. 필요한 부분만 나눠 넣어 주세요.";
const PRIVATE_ADDRESS: &str = "이 컴퓨터나 내부망의 주소는 읽지 않습니다.";

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    /// 노트북의 설명 셀, 코드 셀, 텍스트 출력.
    Note,
    Code,
    Output,
}

/// 가져온 대화에서 말한 쪽.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    Me,
    Ai,
    Unknown,
}

#[derive(Serialize, Deserialize)]
pub struct Piece {
    pub kind: Kind,
    /// 가져온 대화에만 있다.
    #[serde(default)]
    pub who: Option<Who>,
    pub place: String,
    pub text: String,
}

#[derive(Serialize, Deserialize)]
pub struct Reading {
    pub pieces: Vec<Piece>,
    /// 읽기는 했으나 사람이 알아야 할 것.
    pub notes: Vec<String>,
}

/* ---------- 따로 띄운 프로세스 ---------- */

/// format이 whole이면 나누거나 가리지 않은 글 전체를 준다.
/// input은 format이 url이면 주소, chats이면 묶음의 경로, chat이면 Wanted, session이면 session.rs의 Wanted이고, 아니면 파일의 내용이다.
pub fn read_apart<T: DeserializeOwned>(format: &str, input: &[u8]) -> Result<T, String> {
    let failed = |e: std::io::Error| format!("자료를 읽는 프로그램을 띄우지 못했습니다. {e}");
    let mut child = Command::new(env::current_exe().map_err(failed)?)
        .args([FLAG, format])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    // 다 쓰기 전에 그쪽이 끝났으면 아래의 끝난 까닭으로 알 수 있다.
    let _ = child.stdin.take().unwrap().write_all(input);
    let output = child.wait_with_output().map_err(failed)?;
    match output.status.code() {
        Some(0) => serde_json::from_slice::<Result<T, String>>(&output.stdout).map_err(|_| BROKEN)?,
        Some(TIMED_OUT) => Err(format!("{}초 안에 읽지 못했습니다.", MAX_TIME.as_secs())),
        Some(TOO_MUCH_MEMORY) => Err(TOO_LARGE.into()),
        _ => Err(BROKEN.into()),
    }
}

/// 자료를 읽으려고 띄운 프로세스이면 읽은 것을 내보내고 끝낸다. 앱의 창은 만들지 않는다.
pub fn run_if_apart() {
    let mut args = env::args().skip(1);
    if args.next().as_deref() != Some(FLAG) {
        return;
    }
    let format = args.next().unwrap_or_default();
    COUNTING.store(true, Ordering::Relaxed);
    thread::spawn(|| {
        thread::sleep(MAX_TIME);
        process::exit(TIMED_OUT);
    });
    panic::set_hook(Box::new(|_| {}));
    // 깊게 겹친 파일이 많아 스택을 넉넉히 둔다.
    let work = thread::Builder::new().stack_size(64 * 1024 * 1024).spawn(move || {
        let mut input = Vec::new();
        std::io::stdin().read_to_end(&mut input).map_err(|e| e.to_string())?;
        let done = match format.as_str() {
            "chats" => serde_json::to_value(chat::list(std::str::from_utf8(&input).map_err(|_| BROKEN)?)?),
            "session" => serde_json::to_value(session::read_talk(&input)?),
            "whole" => serde_json::to_value(decode(&input, None).map(|text| visible(&text))?),
            _ => serde_json::to_value(read(&format, &input).and_then(finish)?),
        };
        done.map_err(|e| e.to_string())
    });
    let result = work.map_err(|e| e.to_string()).and_then(|work| {
        work.join().unwrap_or_else(|_| Err(BROKEN.into()))
    });
    let written = serde_json::to_writer(std::io::stdout().lock(), &result);
    process::exit(written.is_err().into());
}

/// 자료를 읽는 프로세스에서만 메모리를 세고, 한도를 넘으면 그 프로세스를 끝낸다.
pub struct Capped;
static COUNTING: AtomicBool = AtomicBool::new(false);
static USED: AtomicIsize = AtomicIsize::new(0);

fn take(size: usize) {
    if COUNTING.load(Ordering::Relaxed) && USED.fetch_add(size as isize, Ordering::Relaxed) > MAX_MEMORY {
        COUNTING.store(false, Ordering::Relaxed);
        process::exit(TOO_MUCH_MEMORY);
    }
}

fn give_back(size: usize) {
    if COUNTING.load(Ordering::Relaxed) {
        USED.fetch_sub(size as isize, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for Capped {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        take(layout.size());
        System.alloc(layout)
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        take(layout.size());
        System.alloc_zeroed(layout)
    }
    unsafe fn realloc(&self, old: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        take(size);
        give_back(layout.size());
        System.realloc(old, layout, size)
    }
    unsafe fn dealloc(&self, old: *mut u8, layout: Layout) {
        give_back(layout.size());
        System.dealloc(old, layout)
    }
}

/* ---------- 형식 고르기와 마무리 ---------- */

fn read(format: &str, input: &[u8]) -> Result<Reading, String> {
    let plain = |pieces| Ok(Reading { pieces, notes: Vec::new() });
    match format {
        "md" => plain(sections("줄", markdown(&decode(input, None)?))),
        "txt" => plain(paragraphs(&decode(input, None)?)),
        "ipynb" => plain(notebook(&decode(input, None)?)?),
        "docx" => plain(sections("문단", docx(input)?)),
        "pdf" => pdf(input),
        "chat" => chat::one(&serde_json::from_slice::<Wanted>(input).map_err(|_| BROKEN)?),
        "chat-text" => Ok(chat::from_text(&decode(input, None)?)),
        "url" => web(std::str::from_utf8(input).map_err(|_| BROKEN)?),
        _ => Err("지원하지 않는 형식입니다.".into()),
    }
}

/// 한도를 확인하고, 비밀번호처럼 보이는 값을 가린다.
pub fn finish(mut reading: Reading) -> Result<Reading, String> {
    let pieces = &mut reading.pieces;
    if pieces.is_empty() {
        return Err("자료에서 글을 찾지 못했습니다.".into());
    }
    if pieces.len() > MAX_PIECES || chars_in(pieces) > MAX_CHARS {
        return Err(TOO_LARGE.into());
    }
    let (mut before, mut same) = (String::new(), 1);
    for piece in pieces {
        piece.place = hide_secrets(&piece.place);
        piece.text = hide_secrets(&piece.text);
        // 긴 줄 하나를 나누면 위치가 같아지므로 몇 번째인지 붙인다.
        if piece.place == before {
            same += 1;
            piece.place.push_str(&format!(" ({same})"));
        } else {
            (before, same) = (piece.place.clone(), 1);
        }
    }
    Ok(reading)
}

pub fn chars_in(pieces: &[Piece]) -> usize {
    pieces.iter().map(|piece| piece.text.chars().count()).sum()
}

/// 보이지 않으면서 뜻이나 순서를 바꾸는 글자를 뺀다. 화면에 보인 글과 보내는 글이 같아야 한다.
pub fn visible(text: &str) -> String {
    let hidden = |c: char| {
        (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')
            || matches!(c, '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
    };
    text.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|&c| !hidden(c)).collect()
}

/// 적힌 글자 형식이 없으면 UTF-8로, 아니면 한국어 윈도우의 형식으로 읽는다.
fn decode(bytes: &[u8], label: Option<&[u8]>) -> Result<String, String> {
    let known = Encoding::for_bom(bytes).map(|(encoding, _)| encoding);
    let text = if known.is_none() && std::str::from_utf8(bytes).is_ok() {
        UTF_8.decode(bytes).0
    } else if let Some(encoding) = known.or_else(|| label.and_then(Encoding::for_label)) {
        encoding.decode(bytes).0
    } else {
        let (text, _, wrong) = EUC_KR.decode(bytes);
        if wrong {
            return Err("글자 형식을 알 수 없어 읽지 못했습니다. UTF-8로 저장해 주세요.".into());
        }
        text
    };
    if text.contains('\0') {
        return Err("글자로 된 파일이 아니라 읽지 못했습니다.".into());
    }
    Ok(text.into_owned())
}

/* ---------- 조각으로 나누기 ---------- */

pub struct Line {
    number: usize,
    pub text: String,
    /// 제목이면 그 수준.
    heading: Option<usize>,
}

fn numbered(texts: impl IntoIterator<Item = (String, Option<usize>)>) -> Vec<Line> {
    let lines = texts.into_iter().enumerate();
    lines.map(|(n, (text, heading))| Line { number: n + 1, text, heading }).collect()
}

pub fn lines_of(text: &str) -> Vec<Line> {
    numbered(visible(text).lines().map(|line| (line.to_string(), None)))
}

/// 개인 키는 여러 줄에 걸쳐 있어, 조각으로 나누기 전에 줄 수를 지키며 가린다.
pub fn hide_keys(lines: &mut [Line]) {
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(PRIVATE_KEY).unwrap());
    let all = lines.iter().map(|line| line.text.replace('\n', " ")).collect::<Vec<_>>().join("\n");
    if !KEY.is_match(&all) {
        return;
    }
    let same_lines =
        |found: &Captures| format!("(가림){}", "\n".repeat(found[0].matches('\n').count()));
    for (line, text) in lines.iter_mut().zip(KEY.replace_all(&all, same_lines).split('\n')) {
        line.text = text.to_string();
    }
}

/// 제목마다 한 절로 나눈다. 위치에는 위의 제목부터 차례로 적는다.
fn sections(unit: &str, mut lines: Vec<Line>) -> Vec<Piece> {
    hide_keys(&mut lines);
    let mut path: Vec<(usize, String)> = Vec::new();
    let mut pieces = Vec::new();
    for section in lines.chunk_by(|_, next| next.heading.is_none()) {
        if let Some(level) = section[0].heading {
            path.retain(|(above, _)| *above < level);
            path.push((level, tidy(section[0].text.trim_start().trim_start_matches('#'), 40)));
        }
        let names: Vec<&str> = path.iter().map(|(_, name)| name.as_str()).collect();
        cut(Kind::Text, &names.join(" > "), unit, true, section, &mut pieces);
    }
    pieces
}

/// 빈 줄로 떨어진 문단마다 한 조각으로 나눈다.
fn paragraphs(text: &str) -> Vec<Piece> {
    let mut lines = lines_of(text);
    hide_keys(&mut lines);
    let mut pieces = Vec::new();
    for paragraph in lines.split(|line| line.text.trim().is_empty()) {
        cut(Kind::Text, "", "줄", true, paragraph, &mut pieces);
    }
    pieces
}

/// 쪽이나 셀 하나. 길어서 나뉠 때만 위치에 줄 번호를 붙인다.
pub fn block(kind: Kind, place: &str, text: &str, pieces: &mut Vec<Piece>) {
    let mut lines = lines_of(text);
    hide_keys(&mut lines);
    cut(kind, place, "줄", false, &lines, pieces);
}

pub fn cut(kind: Kind, head: &str, unit: &str, exact: bool, lines: &[Line], pieces: &mut Vec<Piece>) {
    let mut parts: Vec<(usize, usize, String)> = Vec::new();
    let mut room = 0;
    for line in lines {
        for text in slices(&line.text) {
            let size = text.chars().count() + 1;
            match parts.last_mut().filter(|_| size <= room) {
                Some((_, last, part)) => {
                    *last = line.number;
                    part.push('\n');
                    part.push_str(text);
                    room -= size;
                }
                None => {
                    parts.push((line.number, line.number, text.to_string()));
                    room = PIECE_CHARS.saturating_sub(size);
                }
            }
        }
    }
    parts.retain(|(_, _, text)| !text.trim().is_empty());
    let exact = exact || parts.len() > 1;
    for (first, last, text) in parts {
        let spot = if first == last { format!("{first}{unit}") } else { format!("{first}~{last}{unit}") };
        let place = match (head, exact) {
            ("", _) => spot,
            (_, true) => format!("{head}, {spot}"),
            (_, false) => head.to_string(),
        };
        pieces.push(Piece { kind, who: None, place, text: text.trim_matches('\n').trim_end().to_string() });
    }
}

/// 한 줄이 너무 길면 띄어쓰기에서, 없으면 글자 수로 자른다.
fn slices(mut line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    while let Some((end, _)) = line.char_indices().nth(PIECE_CHARS) {
        let end = line[..end].rfind(' ').filter(|&at| at > 0).unwrap_or(end);
        parts.push(&line[..end]);
        line = &line[end..];
    }
    parts.push(line);
    parts
}

/* ---------- MD와 노트북 ---------- */

/// 코드 블록 안의 `#`은 제목으로 보지 않는다.
pub fn has_heading(text: &str) -> bool {
    markdown(text).iter().any(|line| line.heading.is_some())
}

fn markdown(text: &str) -> Vec<Line> {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}(#{1,6})(?:\s|$)").unwrap());
    static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}(`{3,}|~{3,})(.*)").unwrap());
    let mut lines = lines_of(text);
    let mut open: Option<String> = None;
    for line in &mut lines {
        let fence = FENCE.captures(&line.text);
        match (&open, fence) {
            (Some(start), Some(end)) if end[1].starts_with(start.as_str()) && end[2].trim().is_empty() => {
                open = None;
            }
            (None, Some(start)) => open = Some(start[1].to_string()),
            (None, None) => line.heading = HEADING.captures(&line.text).map(|found| found[1].len()),
            _ => {}
        }
    }
    lines
}

/// 노트북은 실행하지 않고 저장된 글만 읽는다. 그림 출력과, 그림에 딸린 글은 뺀다.
fn notebook(text: &str) -> Result<Vec<Piece>, String> {
    static COLOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());
    let book: Value = serde_json::from_str(text).map_err(|_| BROKEN)?;
    // 옛 형식(3판)은 셀을 worksheets에 나눠 담고 코드를 input에 적는다.
    let sheets = book["worksheets"].as_array().map_or(vec![&book], |sheets| sheets.iter().collect());
    let mut pieces = Vec::new();
    for (n, cell) in sheets.iter().filter_map(|sheet| sheet["cells"].as_array()).flatten().enumerate() {
        let n = n + 1;
        let source = joined(if cell["source"].is_null() { &cell["input"] } else { &cell["source"] });
        match cell["cell_type"].as_str() {
            Some("code") => block(Kind::Code, &format!("코드 셀 {n}"), &source, &mut pieces),
            Some("raw") => block(Kind::Text, &format!("원문 셀 {n}"), &source, &mut pieces),
            _ => block(Kind::Note, &format!("설명 셀 {n}"), &source, &mut pieces),
        }
        let outputs = cell["outputs"].as_array().into_iter().flatten();
        let shown: Vec<String> = outputs.map(output_text).filter(|text| !text.is_empty()).collect();
        let shown = COLOR.replace_all(&shown.join("\n"), "").into_owned();
        block(Kind::Output, &format!("셀 {n}의 텍스트 출력"), &shown, &mut pieces);
    }
    Ok(pieces)
}

fn output_text(output: &Value) -> String {
    // 옛 형식에서는 data 없이 출력에 바로 적는다.
    let data = output["data"].as_object().or(output.as_object());
    let image = |key: &String| key.starts_with("image/") || ["png", "jpeg", "svg"].contains(&key.as_str());
    match output["output_type"].as_str() {
        Some("stream") => joined(&output["text"]),
        Some("error" | "pyerr") => format!("{}: {}", joined(&output["ename"]), joined(&output["evalue"])),
        _ if data.is_some_and(|data| data.keys().any(image)) => String::new(),
        _ => data.and_then(|data| data.get("text/plain").or(data.get("text"))).map(joined).unwrap_or_default(),
    }
}

/// 노트북의 글은 문자열 하나이거나 줄의 목록이다.
fn joined(value: &Value) -> String {
    match value {
        Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect(),
        value => value.as_str().unwrap_or_default().to_string(),
    }
}

/* ---------- PDF ---------- */

fn pdf(input: &[u8]) -> Result<Reading, String> {
    let locked = |e: pdf_oxide::Error| match e {
        pdf_oxide::Error::EncryptedPdf => LOCKED,
        _ => BROKEN,
    };
    let document = PdfDocument::from_bytes(input.to_vec()).map_err(locked)?;
    // 여는 데는 암호가 필요 없고 편집만 막은 파일도 있어, 빈 암호로 풀리는지 본다.
    if document.is_encrypted() && !document.authenticate(b"").map_err(locked)? {
        return Err(LOCKED.into());
    }
    let count = document.page_count().map_err(locked)?;
    if count > MAX_PDF_PAGES {
        return Err(format!("{count}쪽이라 읽지 못했습니다. {MAX_PDF_PAGES}쪽까지 읽으니 나눠 넣어 주세요."));
    }
    let (mut pieces, mut unread) = (Vec::new(), Vec::new());
    for page in 0..count {
        let text = split_korean_lines(document.extract_text(page).unwrap_or_default(), || document.extract_spans(page).unwrap_or_default());
        if readable(&text) {
            block(Kind::Text, &format!("{}쪽", page + 1), &text, &mut pieces);
        } else {
            unread.push((page + 1).to_string());
        }
    }
    if pieces.is_empty() {
        return Err("PDF에서 글자를 찾지 못했습니다. 종이를 스캔했거나 글자를 그림으로 넣은 파일일 수 있습니다.".into());
    }
    let mut notes = Vec::new();
    if !unread.is_empty() {
        notes.push(format!("글자를 찾지 못한 쪽이 있습니다: {}쪽", unread.join(", ")));
    }
    Ok(Reading { pieces, notes })
}

/// pdf_oxide는 한글로 끝난 줄과 한글로 시작하는 줄을 한 낱말이 나뉜 것으로 보고 붙인다.
/// 낱말의 가운데인지는 알 수 없으므로, 쪽에 놓인 높이가 다른 두 글이 붙은 자리마다 줄을 다시 나눈다.
fn split_korean_lines(text: String, spans: impl FnOnce() -> Vec<TextSpan>) -> String {
    let hangul = |c: Option<char>| c.is_some_and(|c| ('가'..='힣').contains(&c));
    if !text.chars().any(|c| hangul(Some(c))) {
        return text;
    }
    let squeeze = |text: &str| text.split_whitespace().collect::<String>();
    // 같은 높이에 이어 놓인 것은 하나로 본다. (높이, 오른쪽 끝, 글)
    let mut runs: Vec<(f32, f32, String)> = Vec::new();
    for span in spans() {
        let (y, end, near) = (span.bbox.y, span.bbox.x + span.bbox.width, span.font_size);
        match runs.last_mut() {
            Some((at, right, run)) if (*at - y).abs() < near / 2.0 && (span.bbox.x - *right).abs() < near => {
                *right = end;
                run.push_str(&squeeze(&span.text));
            }
            _ => runs.push((y, end, squeeze(&span.text))),
        }
    }
    let mut left: HashMap<char, Vec<(f32, &str)>> = HashMap::new();
    for (y, _, run) in &runs {
        if let Some(first) = run.chars().next() {
            left.entry(first).or_default().push((*y, run));
        }
    }
    // 빈칸을 뺀 글의 자리마다 본래 글의 자리.
    let places: Vec<usize> = text.char_indices().filter(|(_, c)| !c.is_whitespace()).flat_map(|(at, c)| (0..c.len_utf8()).map(move |n| at + n)).collect();
    let squeezed = squeeze(&text);
    let (mut at, mut before, mut breaks) = (0, None, Vec::new());
    while let Some(first) = squeezed[at..].chars().next() {
        let same = left.get_mut(&first).and_then(|runs| {
            let (n, _) = runs.iter().enumerate().filter(|(_, (_, run))| squeezed[at..].starts_with(run)).max_by_key(|(_, (_, run))| run.len())?;
            Some(runs.remove(n))
        });
        let Some((y, run)) = same else {
            (at, before) = (at + first.len_utf8(), None);
            continue;
        };
        let glued = at > 0 && places[at] == places[at - 1] + 1 && hangul(squeezed[..at].chars().next_back()) && hangul(Some(first));
        if glued && before.is_some_and(|before: f32| (before - y).abs() > 2.0) {
            breaks.push(places[at]);
        }
        (at, before) = (at + run.len(), Some(y));
    }
    let mut out = text;
    for at in breaks.into_iter().rev() {
        out.insert(at, '\n');
    }
    out
}

/// 글자표가 없는 글꼴은 알 수 없는 글자로 나온다. 그런 글자가 많은 쪽은 읽지 못한 것으로 본다.
fn readable(text: &str) -> bool {
    let letters = text.chars().filter(|c| !c.is_whitespace()).count();
    let unknown = |c: &char| matches!(c, '\u{fffd}' | '\u{e000}'..='\u{f8ff}') || c.is_control() && !c.is_whitespace();
    letters > 0 && text.chars().filter(unknown).count() * 5 < letters
}

/* ---------- docx ---------- */

fn docx(input: &[u8]) -> Result<Vec<Line>, String> {
    // 암호를 건 docx는 zip이 아니라 옛 오피스 형식에 담긴다.
    if input.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
        return Err("암호가 걸렸거나 옛 워드 형식(doc)이라 읽지 못했습니다.".into());
    }
    let mut zip = ZipArchive::new(Cursor::new(input)).map_err(|_| BROKEN)?;
    let document = unzip(&mut zip, "word/document.xml")?;
    // 글꼴 모양 파일이 없어도 글은 읽을 수 있다.
    let styles = unzip(&mut zip, "word/styles.xml").and_then(|xml| heading_styles(&xml)).unwrap_or_default();
    docx_lines(&document, &styles).map(numbered)
}

fn unzip(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String, String> {
    let file = zip.by_name(name).map_err(|_| BROKEN)?;
    let mut bytes = Vec::new();
    file.take(MAX_UNZIPPED + 1).read_to_end(&mut bytes).map_err(|_| BROKEN)?;
    if bytes.len() as u64 > MAX_UNZIPPED {
        return Err(TOO_LARGE.into());
    }
    decode(&bytes, None)
}

fn value_of(tag: &BytesStart, name: &str) -> Option<String> {
    let found = tag.try_get_attribute(name).ok()??;
    Some(found.normalized_value(XmlVersion::Implicit1_0).ok()?.into_owned())
}

/// 제목으로 쓰는 스타일의 번호와 수준.
fn heading_styles(xml: &str) -> Result<Vec<(String, usize)>, String> {
    let mut reader = Reader::from_str(xml);
    let (mut styles, mut id) = (Vec::new(), String::new());
    loop {
        let event = reader.read_event().map_err(|_| BROKEN)?;
        let (Event::Start(tag) | Event::Empty(tag)) = &event else {
            if matches!(event, Event::Eof) {
                return Ok(styles);
            }
            continue;
        };
        let level = match tag.local_name().as_ref() {
            "style" => {
                id = value_of(tag, "w:styleId").unwrap_or_default();
                None
            }
            "name" => value_of(tag, "w:val")
                .and_then(|name| name.to_lowercase().strip_prefix("heading ")?.parse().ok()),
            "outlineLvl" => outline_level(tag),
            _ => None,
        };
        styles.extend(level.map(|level| (id.clone(), level)));
    }
}

/// 9는 본문이라는 뜻이다.
fn outline_level(tag: &BytesStart) -> Option<usize> {
    value_of(tag, "w:val")?.parse().ok().filter(|level| *level < 9).map(|level: usize| level + 1)
}

/// 문단마다 한 줄. 표는 한 행을 한 줄로 만든다.
fn docx_lines(xml: &str, styles: &[(String, usize)]) -> Result<Vec<(String, Option<usize>)>, String> {
    // 지운 글, 옮기기 전의 글, 옛 워드에 보일 같은 글은 화면에 보이지 않는다.
    const SKIPPED: [&str; 3] = ["del", "moveFrom", "Fallback"];
    let mut reader = Reader::from_str(xml);
    let (mut lines, mut now, mut heading) = (Vec::new(), String::new(), None);
    let (mut skip, mut rows, mut in_text) = (0usize, 0usize, false);
    let mut end_line = |now: &mut String, heading: &mut Option<usize>| {
        let text = visible(now);
        let text = text.trim().trim_end_matches('|').trim_end();
        if !text.is_empty() {
            lines.push((text.to_string(), heading.take()));
        }
        now.clear();
        *heading = None;
    };
    loop {
        let event = reader.read_event().map_err(|_| BROKEN)?;
        match &event {
            Event::Eof => break,
            Event::Start(tag) if SKIPPED.contains(&tag.local_name().as_ref()) => skip += 1,
            Event::End(tag) if SKIPPED.contains(&tag.local_name().as_ref()) => skip = skip.saturating_sub(1),
            _ if skip > 0 => {}
            Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                "t" => in_text = matches!(event, Event::Start(_)),
                "tab" if !now.is_empty() => now.push('\t'),
                "br" | "cr" => now.push('\n'),
                "tr" => {
                    end_line(&mut now, &mut heading);
                    rows += 1;
                }
                "pStyle" => {
                    let id = value_of(tag, "w:val");
                    let style = styles.iter().find(|(known, _)| Some(known) == id.as_ref());
                    heading = style.map(|(_, level)| *level).filter(|_| rows == 0);
                }
                "outlineLvl" if rows == 0 => heading = outline_level(tag),
                _ => {}
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                "t" => in_text = false,
                "p" if rows > 0 => now.push(' '),
                "p" => end_line(&mut now, &mut heading),
                "tc" => now.push_str("| "),
                "tr" => {
                    rows = rows.saturating_sub(1);
                    end_line(&mut now, &mut heading);
                }
                _ => {}
            },
            Event::Text(text) if in_text => now.push_str(&text.xml10_content()),
            Event::CData(text) if in_text => now.push_str(&text.xml10_content()),
            Event::GeneralRef(name) if in_text => {
                let known = match name.as_ref() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => name.resolve_char_ref().ok().flatten(),
                };
                now.extend(known);
            }
            _ => {}
        }
    }
    end_line(&mut now, &mut heading);
    Ok(lines)
}

/* ---------- 웹페이지 ---------- */

struct Page {
    address: Url,
    mime: String,
    charset: Option<String>,
    body: Vec<u8>,
}

fn web(address: &str) -> Result<Reading, String> {
    let page = fetch(address)?;
    let label = page.charset.as_deref().map(str::as_bytes);
    let mut reading = match page.mime.as_str() {
        "application/pdf" => pdf(&page.body)?,
        "text/html" | "application/xhtml+xml" => {
            Reading { pieces: sections("문단", html(&page, label)?), notes: Vec::new() }
        }
        "text/markdown" => read_text(&page, label, true)?,
        "text/plain" => read_text(&page, label, page.address.path().ends_with(".md"))?,
        "" => return Err("무슨 형식인지 알려 주지 않는 주소라 읽지 못했습니다.".into()),
        other => return Err(format!("읽을 수 없는 형식의 주소입니다. {}", tidy(other, 60))),
    };
    if Url::parse(address).is_ok_and(|asked| asked.host() != page.address.host()) {
        let moved = page.address.host_str().unwrap_or_default();
        reading.notes.push(format!("다른 곳으로 옮겨 간 주소입니다. {moved}에서 읽었습니다."));
    }
    Ok(reading)
}

fn read_text(page: &Page, label: Option<&[u8]>, is_markdown: bool) -> Result<Reading, String> {
    let text = decode(&page.body, label)?;
    let pieces = if is_markdown { sections("줄", markdown(&text)) } else { paragraphs(&text) };
    Ok(Reading { pieces, notes: Vec::new() })
}

/// 적은 주소를 http와 https의 온전한 주소로 만든다. 로그인 정보가 든 주소는 쓰지 않는다.
pub fn web_address(text: &str) -> Result<Url, String> {
    let address = Url::parse(text.trim()).map_err(|_| "https://로 시작하는 주소를 적어 주세요.")?;
    if !matches!(address.scheme(), "http" | "https") || !address.has_host() {
        return Err("http와 https 주소만 읽습니다.".into());
    }
    if !address.username().is_empty() || address.password().is_some() {
        return Err("로그인 정보가 든 주소는 읽지 않습니다.".into());
    }
    Ok(address)
}

/// 옮겨 간 주소도 하나씩 확인하며 따라간다. 쿠키와 로그인 정보는 보내지 않는다.
fn fetch(address: &str) -> Result<Page, String> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let config = ureq::config::Config::builder()
        .tls_config(tls)
        // 프록시를 거치면 어느 주소에 닿는지 확인할 수 없다.
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(MAX_FETCH_TIME))
        .user_agent("Mozilla/5.0 (compatible; HossamIdeaBoard)")
        .build();
    let agent = ureq::Agent::with_parts(config, DefaultConnector::default(), PublicOnly::default());
    let mut address = web_address(address)?;
    for _ in 0..=MAX_REDIRECTS {
        let mut response = agent.get(address.as_str()).call().map_err(explain)?;
        let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok());
        let status = response.status().as_u16();
        if let (300..=399, Some(next)) = (status, header("location")) {
            address = web_address(address.join(next).map_err(|_| BROKEN)?.as_str())?;
            continue;
        }
        match status {
            200..=299 => {}
            401 | 403 | 407 => return Err(format!("{LOGIN} 자동으로 읽는 것을 막은 페이지일 수도 있습니다.")),
            404 | 410 => return Err("페이지가 없습니다. 주소를 확인해 주세요.".into()),
            _ => return Err(format!("페이지를 받지 못했습니다. 서버의 답: {status}")),
        }
        if header("content-encoding").is_some_and(|coding| !coding.eq_ignore_ascii_case("identity")) {
            return Err("풀 수 없는 방식으로 압축해 보내는 페이지라 읽지 못했습니다.".into());
        }
        let content_type = header("content-type").unwrap_or_default().to_lowercase();
        let mut parts = content_type.split(';').map(str::trim);
        let mime = parts.next().unwrap_or_default().to_string();
        let charset = parts.find_map(|part| part.strip_prefix("charset=")).map(|name| name.trim_matches('"').to_string());
        let limit = if mime == "application/pdf" { MAX_FILE } else { MAX_PAGE };
        let body = response.body_mut().with_config().limit(limit).read_to_vec().map_err(explain)?;
        return Ok(Page { address, mime, charset, body });
    }
    Err("주소가 계속 다른 곳으로 옮겨 가서 읽지 못했습니다.".into())
}

fn explain(e: ureq::Error) -> String {
    match e {
        ureq::Error::Io(e) if e.kind() == ErrorKind::AddrNotAvailable => PRIVATE_ADDRESS.into(),
        ureq::Error::Timeout(_) => "시간 안에 페이지를 받지 못했습니다.".into(),
        ureq::Error::BodyExceedsLimit(_) => TOO_LARGE.into(),
        ureq::Error::HostNotFound => "주소를 찾지 못했습니다. 주소와 인터넷 연결을 확인해 주세요.".into(),
        e => format!("페이지를 받지 못했습니다. {e}"),
    }
}

/// 이름을 풀어 나온 주소 가운데 하나라도 공개된 것이 아니면 연결하지 않는다.
/// 확인한 바로 그 주소로 연결하므로, 확인한 뒤에 이름이 가리키는 곳을 바꿔도 소용없다.
#[derive(Debug, Default)]
struct PublicOnly(DefaultResolver);

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        if found.iter().all(|address| is_public(address.ip())) {
            Ok(found)
        } else {
            Err(ureq::Error::Io(ErrorKind::AddrNotAvailable.into()))
        }
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let special = matches!(
        (a, b, c),
        (0 | 10 | 127 | 224.., ..)
            | (100, 64..=127, _)
            | (169, 254, _)
            | (172, 16..=31, _)
            | (192, 168, _)
            | (192, 0, 0 | 2)
            | (198, 18 | 19, _)
            | (198, 51, 100)
            | (203, 0, 113)
    );
    !special
}

/// 안에 IPv4 주소가 든 것은 그 주소로 판단하고, 나머지는 공개용으로 나눠 준 2000::/3만 쓴다.
fn is_public_v6(ip: Ipv6Addr) -> bool {
    let part = ip.segments();
    let inner = |high: u16, low: u16| is_public_v4(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)));
    match part {
        [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => inner(high, low),
        [0x2002, high, low, ..] => inner(high, low),
        [0x2001, 0..=0x1ff | 0xdb8, ..] => false,
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

/// 본문의 문단마다 한 줄. 스크립트는 실행하지 않고, 메뉴처럼 본문이 아닌 곳은 뺀다.
fn html(page: &Page, label: Option<&[u8]>) -> Result<Vec<Line>, String> {
    static CHARSET: LazyLock<bytes::Regex> =
        LazyLock::new(|| bytes::Regex::new(r#"(?i)<meta[^>]*charset\s*=\s*["']?([\w-]+)"#).unwrap());
    let start = &page.body[..page.body.len().min(2048)];
    let label = label.or_else(|| Some(CHARSET.captures(start)?.get(1)?.as_bytes()));
    let document = Html::parse_document(&decode(&page.body, label)?);
    let find = |css: &str| document.select(&Selector::parse(css).unwrap()).collect::<Vec<_>>();
    let articles = find("article");
    let root = match articles.as_slice() {
        [article] => *article,
        _ => find("main, [role=main]").into_iter().next().unwrap_or(document.root_element()),
    };
    let lines = html_lines(root);
    let chars: usize = lines.iter().map(|(text, _)| text.chars().count()).sum();
    if chars < 1000 && !find("input[type=password]").is_empty() {
        return Err(LOGIN.into());
    }
    if chars < 200 && !find("script").is_empty() {
        return Err("스크립트로 내용을 만드는 페이지라 본문을 읽지 못했습니다.".into());
    }
    Ok(numbered(lines))
}

fn html_lines(root: ElementRef) -> Vec<(String, Option<usize>)> {
    use ego_tree::iter::Edge;
    let hidden = |element: &scraper::node::Element| {
        matches!(
            element.name(),
            "head" | "script" | "style" | "noscript" | "template" | "nav" | "footer" | "aside"
                | "button" | "select" | "textarea" | "svg" | "iframe" | "object"
        ) || element.attr("hidden").is_some()
            || element.attr("aria-hidden") == Some("true")
            || element.attr("style").is_some_and(|style| {
                let style = style.replace(' ', "").to_lowercase();
                style.contains("display:none") || style.contains("visibility:hidden")
            })
    };
    let inline = |name: &str| {
        matches!(
            name,
            "a" | "abbr" | "b" | "bdi" | "bdo" | "cite" | "code" | "del" | "dfn" | "em" | "font" | "i" | "img"
                | "ins" | "kbd" | "label" | "mark" | "q" | "ruby" | "rb" | "rp" | "rt" | "s" | "samp" | "small"
                | "span" | "strong" | "sub" | "sup" | "time" | "tt" | "u" | "var" | "wbr" | "td" | "th"
        )
    };
    let (mut lines, mut now) = (Vec::new(), String::new());
    let (mut skip, mut pre, mut heading) = (0, 0, None);
    let mut end_line = |now: &mut String, heading: Option<usize>, code: bool, blank: bool| {
        // 코드의 들여쓰기와 빈 줄은 뜻이 있어 그대로 둔다.
        let text = if code { now.trim_end() } else { now.trim().trim_end_matches('|').trim_end() };
        if blank || !text.is_empty() && text != "-" {
            lines.push((text.to_string(), heading));
        }
        now.clear();
    };
    for edge in root.traverse() {
        let (node, opening) = match edge {
            Edge::Open(node) => (node, true),
            Edge::Close(node) => (node, false),
        };
        match node.value() {
            Node::Element(element) if hidden(element) => skip += if opening { 1 } else { -1 },
            _ if skip > 0 => {}
            Node::Text(text) if opening && pre > 0 => {
                for (n, line) in visible(text).split('\n').enumerate() {
                    if n > 0 {
                        end_line(&mut now, heading, true, true);
                    }
                    now.push_str(line);
                }
            }
            Node::Text(text) if opening => {
                for (n, word) in visible(text).split(|c: char| c.is_whitespace() && c != '\u{a0}').enumerate() {
                    if n > 0 && !now.is_empty() && !now.ends_with(' ') {
                        now.push(' ');
                    }
                    now.push_str(word);
                }
            }
            Node::Element(element) => {
                let name = element.name();
                if matches!(name, "td" | "th") && !opening {
                    now.push_str(" | ");
                }
                // 단추처럼 꾸민 링크는 빈칸 없이 잇달아 적혀 있어도 화면에서는 떨어져 보인다.
                let after_link = || node.prev_sibling().is_some_and(|before| before.value().as_element().is_some_and(|e| e.name() == "a"));
                if name == "a" && opening && !now.is_empty() && !now.ends_with(' ') && after_link() {
                    now.push(' ');
                }
                if inline(name) {
                    continue;
                }
                end_line(&mut now, heading, pre > 0, pre > 0 && name == "br" && opening);
                match name {
                    "pre" => pre += if opening { 1 } else { -1 },
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        heading = opening.then(|| usize::from(name.as_bytes()[1] - b'0'));
                    }
                    "li" if opening => now.push_str("- "),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    end_line(&mut now, heading, false, false);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_side_by_side_do_not_stick() {
        let page = Html::parse_document(
            "<main><p><a>맥용 내려받기</a><a>윈도우용 내려받기</a> <a>사용법</a></p><p><a>서울</a>에서 <b>부</b><i>산</i>까지</p></main>",
        );
        let lines: Vec<String> = html_lines(page.root_element()).into_iter().map(|(text, _)| text).collect();
        assert_eq!(lines, ["맥용 내려받기 윈도우용 내려받기 사용법", "서울에서 부산까지"]);
    }

    fn texts(html: &str) -> Vec<String> {
        html_lines(Html::parse_document(html).root_element()).into_iter().map(|(text, _)| text).collect()
    }

    #[test]
    fn page_inside_a_form_is_read() {
        let page = "<body><form><h1>공지</h1><p>본문 <input value=x><button>보내기</button></p><select><option>가</select></form></body>";
        assert_eq!(texts(page), ["공지", "본문"]);
    }

    #[test]
    fn code_keeps_indents_and_blank_lines() {
        let page = "<p>앞</p><pre>def f(x):\n    if x:\n        return 1 |\n\n    return 2\n</pre><p> 뒤</p>";
        assert_eq!(texts(page), ["앞", "def f(x):", "    if x:", "        return 1 |", "", "    return 2", "뒤"]);
        assert_eq!(texts("<pre>가<br><br>  나</pre>"), ["가", "", "  나"]);
    }

    /// 글꼴을 넣지 않고 글자표(ToUnicode)만 둔 한 쪽짜리 PDF. 단마다 줄 끝에 빈칸 없이 적는다.
    fn korean_pdf(columns: &[&[&str]]) -> Vec<u8> {
        let hex = |text: &str| text.encode_utf16().map(|unit| format!("{unit:04X}")).collect::<String>();
        let shown: String = columns.iter().enumerate().map(|(n, lines)| {
            let lines: String = lines.iter().map(|line| format!("<{}> Tj 0 -20 Td ", hex(line))).collect();
            format!("BT /F 12 Tf {} 780 Td {lines}ET ", 60 + 260 * n)
        }).collect();
        let chars: String = columns.concat().concat().chars().map(|c| format!("<{0}> <{0}>\n", hex(&c.to_string()))).collect();
        let stream = |body: &str| format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len());
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>".into(),
            stream(&shown),
            "<< /Type /Font /Subtype /Type0 /BaseFont /Han /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".into(),
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Han /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 1000 >>".into(),
            stream(&format!("begincmap\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n{} beginbfchar\n{chars}endbfchar\nendcmap", chars.lines().count())),
        ];
        let (mut out, mut places) = (String::from("%PDF-1.4\n"), String::new());
        for (n, object) in objects.iter().enumerate() {
            places.push_str(&format!("{:010} 00000 n \n", out.len()));
            out.push_str(&format!("{} 0 obj\n{object}\nendobj\n", n + 1));
        }
        let start = out.len();
        out.push_str(&format!("xref\n0 8\n0000000000 65535 f \n{places}trailer << /Size 8 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"));
        out.into_bytes()
    }

    #[test]
    fn korean_lines_of_a_pdf_do_not_stick() {
        let read = |columns: &[&[&str]]| -> Vec<String> {
            let text = pdf(&korean_pdf(columns)).unwrap().pieces.remove(0).text;
            text.lines().filter(|line| !line.trim().is_empty()).map(String::from).collect()
        };
        let left = ["회의에서 정한 내용", "담당자는 민재", "마감은 금요일", "담당자는 민재", "마감은 금요일"];
        let right = ["다음 회의 안건", "예산 나누기", "장소 정하기", "연락처 모으기", "자료 돌려주기"];
        assert_eq!(read(&[&left]), left);
        assert_eq!(read(&[&left, &right]), [left, right].concat());
    }

    #[test]
    fn a_hashtag_is_not_a_heading() {
        for (text, heading) in [("#회의 #정리\n본문", false), ("앞\n## 제목", true), ("#", true), ("```\n# 주석\n```", false)] {
            assert_eq!(has_heading(text), heading, "{text}");
        }
    }
}
