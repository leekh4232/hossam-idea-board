//! 이 컴퓨터의 Claude Code나 Codex를 한 번 불러 글을 묶거나 다음 질문을 받는다. 옵션의 근거는 tools/measure-ai/README.md에 있다.

use crate::deck::CONTINUING;
use crate::digest::{DIGESTING, IMAGINING, MERGING};
use crate::evidence::{self, Budget, Chosen, Passage};
use crate::make::MAKING;
use crate::memory::{self, RECALL_PROMPT, REMEMBERING};
use crate::past::hide_secrets;
use crate::setup;
use crate::source;
use crate::store::{self, Ask, Choice};
use crate::usage;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// AI에 맡기는 일 한 가지. 모델, 제한 시간, 지시문은 여기서만 바꾼다.
pub struct Job {
    /// 사용량 기록과, CLI에 넘길 파일의 이름에 쓴다.
    pub name: &'static str,
    /// 부를 때마다 같은 지시문. CLI가 캐시에서 다시 읽도록 요청과 다른 자리로 보낸다.
    pub prompt: &'static str,
    pub schema: &'static str,
    /// Claude Code에만 넘긴다. Codex에는 이 자리가 없다.
    pub system_prompt: &'static str,
    pub claude_model: &'static str,
    pub codex_model: &'static str,
    pub timeout: Duration,
}

const GROUPING: Job = Job {
    prompt: include_str!("../../tools/measure-ai/prompt.md"),
    schema: include_str!("../../tools/measure-ai/schema.json"),
    name: "grouping",
    system_prompt: "너는 짧은 글을 주제별로 묶는 분류기다.",
    claude_model: "claude-haiku-5-5",
    codex_model: "gpt-6-luna",
    timeout: Duration::from_secs(30),
};

const TALK: Job = Job {
    prompt: include_str!("../../tools/measure-talk/prompt.md"),
    schema: include_str!("../../tools/measure-talk/schema.json"),
    name: "talk",
    system_prompt: "너는 사용자의 생각을 질문으로 끌어내는 대화 상대다.",
    claude_model: "claude-sonnet-5-6",
    codex_model: "gpt-6.2-sol",
    timeout: Duration::from_secs(30),
};
/// 대화에서 함께 보낼 앞의 문답과 넘긴 질문의 개수. 방금 한 답은 세지 않는다.
const TALK_RECENT: usize = 5;
/// 고른 지난 작업을 함께 보낼 때만 TALK의 지시문 뒤에 덧붙인다.
const PAST_PROMPT: &str = include_str!("past-prompt.md");
/// 자료의 발췌를 함께 보낼 때만 TALK의 지시문 뒤에 덧붙인다.
const MATERIAL_PROMPT: &str = include_str!("material-prompt.md");
/// 가져온 대화에서 보드에 넣은 글을 함께 보낼 때만 덧붙인다. 만들기도 함께 쓴다.
const IMPORTED_PROMPT: &str = include_str!("imported-prompt.md");
const NESTED_PROMPT: &str = include_str!("nested-prompt.md");
/// 보내지 않는 자료를 근거로 한 질문의 자리에 넣는 말. 하나라도 넣었으면 그 지시문을 덧붙인다.
pub const WITHHELD: &str = "(보내지 않는 자료를 근거로 한 질문)";
const WITHHELD_PROMPT: &str = include_str!("withheld-prompt.md");
/// 보드의 글을 덜어 내고 보낼 때만 덧붙인다.
const BOARD_PROMPT: &str = include_str!("board-prompt.md");
/// 「질문에 활용하기」를 누른 바로 다음 질문과, 가져온 대화를 정리할 때 한 번에 보낼 발췌의 양.
pub const TALK_MATERIAL: Budget = Budget { chars: 8000, pieces: 12 };
/// 그 뒤로 답할 때마다 다시 보낼 발췌의 양.
const TALK_MATERIAL_AGAIN: Budget = Budget { chars: 3000, pieces: 4 };
/// 자료를 보낼 때의 대화. 답 형식에 질문마다 근거의 번호(basis)를 더한 것만 다르다.
static TALK_WITH_MATERIAL: LazyLock<Job> = LazyLock::new(|| {
    let mut schema: Value = serde_json::from_str(TALK.schema).unwrap();
    let mut add_basis = |place: &str| {
        let object = schema.pointer_mut(place).unwrap();
        object["properties"]["basis"] = json!({ "type": "array", "items": { "type": "integer" } });
        object["required"].as_array_mut().unwrap().push(json!("basis"));
    };
    add_basis("");
    add_basis("/properties/others/items");
    Job { schema: schema.to_string().leak(), name: "talk-material", ..TALK }
});

/// 멈출 호출의 번호. 남겨 두므로 멈추라는 말이 호출보다 먼저 닿아도 된다. EVERY가 있으면 모두 멈춘다.
static STOPPED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
const EVERY: u64 = u64::MAX;
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// 살아 있는 동안 stop_all이 기다려 줄, 띄운 프로세스 하나.
pub struct Running;

impl Running {
    pub fn start() -> Self {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Running
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Ai {
    #[serde(rename = "Claude Code")]
    Claude,
    Codex,
}

#[derive(Serialize, Deserialize)]
struct ToExisting {
    group_id: String,
    item_ids: Vec<i64>,
}

#[derive(Serialize, Deserialize)]
struct NewGroup {
    name: String,
    item_ids: Vec<i64>,
}

#[derive(Serialize, Deserialize)]
pub struct Answer {
    to_existing: Vec<ToExisting>,
    new_groups: Vec<NewGroup>,
}

/// 앱만 쓰는 Codex의 홈. 사용자의 ~/.codex를 쓰면 그 안의 전역 지침(AGENTS.md)이 부를 때마다 함께 전송되고, 끄는 옵션이 없다.
/// 로그인 정보는 Codex가 이 폴더에 직접 쓴다. 앱은 읽지도 옮기지도 않는다.
pub fn codex_home(app: &AppHandle) -> Result<PathBuf, String> {
    let home = store::data_file(app, "codex")?;
    let failed = |e: std::io::Error| format!("Codex의 로그인을 둘 폴더를 만들지 못했습니다. {e}");
    fs::create_dir_all(&home).map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).map_err(failed)?;
    }
    Ok(home)
}

/// 모델을 부르지 않는 명령을, 모델을 부를 때와 같은 자리와 환경에서 부른다.
/// 로그인 명령의 출력에는 로그인 주소나 키의 일부, 이메일이 있을 수 있어 화면에 보이거나 적지 않는다.
pub fn run_cli(app: &AppHandle, ai: Ai, args: &[&str], timeout: Duration, call: u64) -> Result<Output, String> {
    let dirs = search_dirs(app);
    let program = find_program(&dirs, ai.program()).ok_or_else(|| not_found(ai))?;
    let mut command = Command::new(program);
    command.args(args);
    match ai {
        Ai::Claude => {
            let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
            command.current_dir(empty_dir(&cache).map_err(|e| e.to_string())?);
        }
        Ai::Codex => {
            let home = codex_home(app)?;
            command.current_dir(&home).env("CODEX_HOME", &home);
        }
    }
    keep_only_basic_env(&mut command, &dirs);
    if ai == Ai::Claude && store::uses_api_key(app)? {
        pass_api_key(&mut command);
    }
    run(command, String::new(), timeout, call).map_err(|e| match e {
        RunError::Start(e) => format!("{}를 실행하지 못했습니다. {e}", ai.label()),
        RunError::Timeout => format!("{}가 제때 끝나지 않았습니다. 다시 시도해 주세요.", ai.label()),
        RunError::Stopped => "기다리기를 그만뒀습니다.".into(),
    })
}

fn not_found(ai: Ai) -> String {
    format!("이 컴퓨터에서 {}를 찾지 못했습니다.", ai.label())
}

/// 로그인되어 있으면 0으로 끝난다(두 회사의 공식 명령줄 문서).
/// 출력에는 이메일이 있을 수 있어 화면에 보이거나 적지 않는다.
pub fn login_status(app: &AppHandle, ai: Ai, call: u64) -> Result<Output, String> {
    let args = match ai {
        Ai::Claude => ["auth", "status"],
        Ai::Codex => ["login", "status"],
    };
    run_cli(app, ai, &args, Duration::from_secs(10), call)
}

/// 사람이 「Codex 로그인」을 눌렀을 때만 부른다. Codex가 브라우저를 열고, 사람이 거기에서 마칠 때까지 기다린다.
#[tauri::command(async)]
pub fn codex_login(app: AppHandle, call: u64) -> Result<(), String> {
    if run_cli(&app, Ai::Codex, &["login"], Duration::from_secs(600), call)?.success {
        return Ok(());
    }
    Err("로그인하지 못했습니다. 다시 시도해 주세요.".into())
}

/// 앱 전용 로그인만 지운다. 터미널에서 쓰는 Codex의 로그인은 그대로다.
#[tauri::command(async)]
pub fn codex_logout(app: AppHandle) -> Result<(), String> {
    if run_cli(&app, Ai::Codex, &["logout"], Duration::from_secs(20), 0)?.success {
        return Ok(());
    }
    Err("로그아웃하지 못했습니다.".into())
}

#[derive(Deserialize)]
struct NotesForGroup {
    group_id: String,
    notes: Vec<String>,
}

#[derive(Deserialize)]
struct NotesForNewGroup {
    name: String,
    notes: Vec<String>,
}

#[derive(Deserialize)]
struct RawChoice {
    question: String,
    hints: Vec<String>,
    /// 자료를 보냈을 때만 온다.
    #[serde(default)]
    basis: Vec<i64>,
}

/// tools/measure-talk/schema.json의 형식.
#[derive(Deserialize)]
struct RawTalkAnswer {
    to_existing: Vec<NotesForGroup>,
    new_groups: Vec<NotesForNewGroup>,
    reflect: String,
    #[serde(flatten)]
    first: RawChoice,
    others: Vec<RawChoice>,
}

/// 보드에 붙일 글. group_id와 name 가운데 하나만 있다.
#[derive(Serialize)]
struct TalkNote {
    group_id: Option<String>,
    name: Option<String>,
    text: String,
}

#[derive(Serialize)]
pub struct TalkAnswer {
    notes: Vec<TalkNote>,
    ask: Ask,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum FailKind {
    Limit,
    /// 고른 AI가 이 컴퓨터에 없다.
    Missing,
    Login,
    /// 「API 키 사용」을 켰는데 쓸 키가 없거나 맞지 않는다.
    Key,
    Other,
}

/// text는 화면에 그대로 보일 까닭이다.
#[derive(Serialize)]
pub struct Failure {
    kind: FailKind,
    text: String,
}

impl Failure {
    fn login(ai: Ai) -> Self {
        let label = ai.label();
        Failure { kind: FailKind::Login, text: format!("이 앱에서 쓸 {label}에 로그인되어 있지 않습니다. 설정의 「AI 설치와 로그인」에서 로그인해 주세요.") }
    }
}

/// 앞이 까닭이고, 뒤는 구독으로 저절로 바꾸지 않았다는 안내다.
fn key_failure(why: &str) -> Failure {
    Failure { kind: FailKind::Key, text: format!("{why} 구독으로 바꿔 부르지 않았습니다. 키를 확인하거나 설정에서 「API 키 사용」을 꺼 주세요.") }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Failure { kind: FailKind::Other, text }
    }
}

/// request는 화면이 만든 {"groups": [...], "new_items": [...]}다.
#[tauri::command]
pub async fn ask_ai(app: AppHandle, ai: Ai, call: u64, request: Value) -> Result<Answer, Failure> {
    let mut answer: Answer = ask(app, &GROUPING, String::new(), ai, call, request).await?;
    for group in &mut answer.new_groups {
        group.name = tidy(&group.name, 40);
    }
    Ok(answer)
}

/// request의 형식은 DESIGN.md의 「대화에서 AI와 주고받는 형식」에 있다.
/// 자료는 화면에서 받지 않고, 보관한 것 가운데 이 AI로 보내도 된다고 확인한 발췌만 여기에서 더한다.
#[tauri::command]
pub async fn ask_talk(
    app: AppHandle,
    ai: Ai,
    call: u64,
    topic: String,
    mut request: Value,
) -> Result<TalkAnswer, Failure> {
    for key in ["recent_turns", "skipped_questions"] {
        if let Some(list) = request[key].as_array_mut() {
            list.drain(..list.len().saturating_sub(TALK_RECENT));
        }
    }
    let answered = !request["latest"].is_null();
    let past = request["past_work"].as_array();
    let asked = past.map_or(0, |past| past.iter().filter(|work| work["ask"] == true).count());
    let mut more = if past.is_some() { PAST_PROMPT.to_string() } else { String::new() };
    let mut job = &TALK;
    let passages = source::allowed(&app, &topic, ai)?;
    let about = talk_about(&request);
    let about: Vec<(&str, f64)> = about.iter().map(|(text, weight)| (text.as_str(), *weight)).collect();
    if memory::recall(&app, &topic, &mut request, &about, TALK_RECENT) {
        more.push_str(RECALL_PROMPT);
    }
    // 기억과 함께 더한 옛 문답도 거치도록 그 뒤에 한다.
    if withhold(&mut request, &passages) {
        more.push_str(WITHHELD_PROMPT);
    }
    if evidence::trim_board(&mut request["board"], &about) {
        more.push_str(BOARD_PROMPT);
    }
    more.push_str(&about_notes(has_imported(&request["board"]), has_nested(&request["board"])));
    if let Some(past) = request.get_mut("past_work") {
        evidence::trim_past(past, &about);
    }
    let budget = if request["materials_first"] == true { TALK_MATERIAL } else { TALK_MATERIAL_AGAIN };
    let material = evidence::choose(passages, &about, &budget);
    if let Some(chosen) = &material {
        chosen.put_into(&mut request);
        more.push_str(MATERIAL_PROMPT);
        job = &TALK_WITH_MATERIAL;
    } else if let Some(request) = request.as_object_mut() {
        request.remove("materials_first");
    }
    let raw = ask(app, job, more, ai, call, request).await?;
    let answer = tidy_talk(raw, answered, asked, material.as_ref());
    if answer.ask.question.is_empty() {
        return Err(format!("{}가 다음 질문을 주지 않았습니다.", ai.label()).into());
    }
    Ok(answer)
}

/// 보드의 그룹 가운데 가져온 대화의 글이 있으면 true다.
pub fn has_imported(board: &Value) -> bool {
    board.as_array().is_some_and(|groups| groups.iter().any(|group| !group["imported"].is_null()))
}

/// 보드에 「상위 > 글」 모양의 글이 있으면 true다. 이 모양은 화면(ui/app.js의 boardRequest)이 만든다.
pub fn has_nested(board: &Value) -> bool {
    let notes = |group: &Value| group["notes"].as_array().is_some_and(|notes| notes.iter().filter_map(Value::as_str).any(|note| note.contains(" > ")));
    board.as_array().is_some_and(|groups| groups.iter().any(notes))
}

/// 섞여 있는 글의 종류마다 덧붙일 지시문.
pub fn about_notes(imported: bool, nested: bool) -> String {
    [(imported, IMPORTED_PROMPT), (nested, NESTED_PROMPT)].iter().filter(|(here, _)| *here).map(|(_, prompt)| *prompt).collect()
}

/// 문답과 넘긴 질문에는 근거로 든 발췌가 basis로 함께 온다. 그 가운데 지금 보내지 않는 것이 있으면
/// 질문에 옮겨 적힌 내용도 나가지 않도록 문장을 뺀다. 문답의 문장을 뺐으면 true다.
fn withhold(request: &mut Value, passages: &[Passage]) -> bool {
    let stopped = |asked: &mut Value| {
        let basis = asked.as_object_mut().and_then(|asked| asked.remove("basis"));
        let sent = |cited: &Value| passages.iter().any(|p| cited["source"] == p.source && cited["text"] == p.text);
        !basis.iter().filter_map(Value::as_array).flatten().all(sent)
    };
    if let Some(skipped) = request["skipped_questions"].as_array_mut() {
        skipped.retain_mut(|asked| !stopped(asked));
        for asked in skipped {
            *asked = asked["question"].take();
        }
    }
    let mut any = false;
    let mut check = |turn: &mut Value| {
        if stopped(turn) {
            turn["question"] = json!(WITHHELD);
            any = true;
        }
    };
    request["recent_turns"].as_array_mut().into_iter().flatten().for_each(&mut check);
    check(&mut request["latest"]);
    any
}

/// 보낼 것을 고를 때 견줄 글과 그 무게. 방금 한 답을 가장 무겁게, 주제와 앞의 문답은 덜 무겁게 본다.
fn talk_about(request: &Value) -> Vec<(String, f64)> {
    let mut about = vec![(&request["topic"], 1.0), (&request["latest"]["answer"], 3.0), (&request["latest"]["question"], 1.0)];
    let recent = request["recent_turns"].as_array().into_iter().flatten().rev().take(2);
    about.extend(recent.map(|turn| (&turn["answer"], 1.0)));
    about.into_iter().filter_map(|(text, weight)| Some((text.as_str()?.to_string(), weight))).collect()
}

#[tauri::command]
pub fn stop_ai(call: u64) {
    // 0은 번호 없이 부른 것(로그인 확인)이라, 넣으면 그 뒤로 언제나 멈춘다.
    if call != 0 {
        STOPPED.lock().unwrap().push(call);
    }
}

/// 앱을 끄는 중이면 true다.
pub fn stopping() -> bool {
    STOPPED.lock().unwrap().contains(&EVERY)
}

/// 앱을 끌 때 부른다. CLI는 따로 떼어 실행하므로 끝내지 않으면 앱이 꺼진 뒤에도 남는다.
pub fn stop_all() {
    stop_ai(EVERY);
    let started = Instant::now();
    while RUNNING.load(Ordering::SeqCst) > 0 && started.elapsed() < Duration::from_secs(1) {
        thread::sleep(Duration::from_millis(20));
    }
}

/// 끄려다 끄지 못했을 때, AI를 다시 부를 수 있게 한다.
pub fn resume() {
    STOPPED.lock().unwrap().retain(|call| *call != EVERY);
}

/// 이 앱이나 측정 도구가 AI에 보낸 글이면 true다.
pub fn is_own_prompt(text: &str) -> bool {
    [GROUPING, TALK, MAKING, CONTINUING, DIGESTING, MERGING, IMAGINING, REMEMBERING].iter().any(|job| {
        let first_line = job.prompt.lines().next().unwrap_or(job.prompt);
        text.trim_start().starts_with(first_line)
    })
}

/// 한 줄로 만들고 너무 길면 자른다.
pub fn tidy(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    line.chars().take(max - 1).chain(['…']).collect()
}

fn tidy_list(texts: Vec<String>, count: usize) -> Vec<String> {
    let filled = texts.iter().map(|text| tidy(text, 200)).filter(|text| !text.is_empty());
    filled.take(count).collect()
}

/// 지시문의 약속보다 많거나 긴 것만 잘라 쓴다. 모자란 것은 그대로 둔다.
/// asked는 이번에 질문을 만들 지난 작업의 개수다. 있으면 others에 둘째 작업부터의 질문이 온다.
fn tidy_talk(raw: RawTalkAnswer, answered: bool, asked: usize, material: Option<&Chosen>) -> TalkAnswer {
    let existing = raw.to_existing.into_iter().map(|g| (Some(g.group_id), None, g.notes));
    let new = raw.new_groups.into_iter().map(|g| (None, Some(tidy(&g.name, 40)), g.notes));
    let notes = existing
        .chain(new)
        .flat_map(|(group_id, name, notes)| {
            tidy_list(notes, 5).into_iter().map(move |text| TalkNote {
                group_id: group_id.clone(),
                name: name.clone(),
                text,
            })
        })
        // 새 답이 없으면 붙일 글도 되짚는 말도 있을 수 없다.
        .take(if answered { 5 } else { 0 })
        .collect();
    let max_others = if asked > 0 { asked - 1 } else { 3 };
    let choice = |raw: RawChoice| Choice {
        question: tidy(&raw.question, 300),
        hints: tidy_list(raw.hints, 3),
        material: material.map(|chosen| chosen.cite(&raw.basis)),
    };
    let Choice { question, hints, material: first_material } = choice(raw.first);
    let others = raw.others.into_iter().map(choice);
    TalkAnswer {
        notes,
        ask: Ask {
            reflect: if answered || asked > 0 { tidy(&raw.reflect, 300) } else { String::new() },
            question,
            hints,
            others: others.filter(|other| !other.question.is_empty()).take(max_others).collect(),
            material: first_material,
            queued: None,
        },
    }
}

impl Ai {
    pub fn label(self) -> &'static str {
        match self {
            Ai::Claude => "Claude Code",
            Ai::Codex => "Codex",
        }
    }

    pub fn model(self, job: &Job) -> &'static str {
        match self {
            Ai::Claude => job.claude_model,
            Ai::Codex => job.codex_model,
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Ai::Claude => "claude",
            Ai::Codex => "codex",
        }
    }
}

pub async fn ask<T: DeserializeOwned + Send + 'static>(
    app: AppHandle,
    job: &'static Job,
    more: String,
    ai: Ai,
    call: u64,
    request: Value,
) -> Result<T, Failure> {
    tauri::async_runtime::spawn_blocking(move || ask_and_wait(&app, job, &more, ai, call, &request))
        .await
        .map_err(|e| Failure::from(e.to_string()))?
}

fn ask_and_wait<T: DeserializeOwned>(
    app: &AppHandle,
    job: &Job,
    more: &str,
    ai: Ai,
    call: u64,
    request: &Value,
) -> Result<T, Failure> {
    let dirs = search_dirs(app);
    let program = find_program(&dirs, ai.program())
        .ok_or_else(|| Failure { kind: FailKind::Missing, text: format!("{} 설정의 「AI 설치와 로그인」에서 설치할 수 있습니다.", not_found(ai)) })?;
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    // 윈도우의 codex.cmd에는 줄바꿈이 든 값을 넘길 수 없어, 지시문을 요청 앞에 붙인다.
    let joined = ai == Ai::Codex && program.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("cmd"));
    let by_key = ai == Ai::Claude && store::uses_api_key(app)?;
    if by_key && !setup::claude_has_key(app) {
        return Err(key_failure("Claude Code가 쓸 API 키를 확인하지 못했습니다."));
    }
    let mut command = Command::new(program);
    if ai == Ai::Codex {
        check_login(ai, login_status(app, ai, call))?;
        command.env("CODEX_HOME", codex_home(app)?);
    }
    prepare(&mut command, job, ai, &cache, joined)
        .map_err(|e| format!("AI를 부를 준비를 하지 못했습니다. {e}"))?;
    keep_only_basic_env(&mut command, &dirs);
    if by_key {
        pass_api_key(&mut command);
    }

    let mut input = format!("{more}{request}");
    let chars = job.prompt.chars().count() + input.chars().count();
    if joined {
        input.insert_str(0, job.prompt);
    }
    let output = run(command, input, job.timeout, call).map_err(|e| match e {
        RunError::Start(e) => format!("{}를 실행하지 못했습니다. {e}", ai.label()),
        RunError::Timeout => format!(
            "{}의 답이 {}초 안에 오지 않았습니다.",
            ai.label(),
            job.timeout.as_secs()
        ),
        RunError::Stopped => "기다리기를 멈췄습니다.".to_string(),
    })?;
    usage::record(app, ai, job, chars, &output.stdout);
    let answer = match ai {
        Ai::Claude => {
            usage::note_claude(&output.stdout);
            read_claude(&output.stdout)
        }
        Ai::Codex => read_codex(&output.stdout),
    };
    let failure = match answer {
        Ok(answer) if output.success => return Ok(answer),
        Ok(_) => explain(ai, "", &output.stderr),
        Err(detail) => explain(ai, &detail, &output.stderr),
    };
    Err(match failure.kind {
        FailKind::Login if by_key => key_failure("API 키로 로그인하지 못했습니다."),
        _ => failure,
    })
}

/// 확인하지 못한 것을 로그인하지 않은 것으로 알리지 않는다. 다시 로그인해도 낫지 않는다.
fn check_login(ai: Ai, status: Result<Output, String>) -> Result<(), Failure> {
    match status {
        Ok(output) if output.success => Ok(()),
        Ok(_) => Err(Failure::login(ai)),
        Err(why) => Err(format!("{}에 로그인되어 있는지 확인하지 못했습니다. {why}", ai.label()).into()),
    }
}

/// 빈 폴더에서 부르고, 파일 읽기와 명령 실행을 주지 않으며, 전역 지침과 훅이 끼어들지 않게 한다.
/// 고정된 지시문만 시스템 자리에 둔다. 자료처럼 남이 쓴 글은 지시와 같은 권한을 갖지 않도록 요청에만 넣는다.
fn prepare(command: &mut Command, job: &Job, ai: Ai, cache: &Path, joined: bool) -> std::io::Result<()> {
    command.current_dir(empty_dir(cache)?);
    match ai {
        Ai::Claude => {
            let schema: Value = serde_json::from_str(job.schema)?;
            let system_file = cache.join(format!("{}-system.md", job.name));
            keep_fixed(&system_file, &format!("{}\n\n{}", job.system_prompt, job.prompt))?;
            command
                .args(["-p", "--model", ai.model(job), "--effort", "low"])
                .args(["--safe-mode", "--strict-mcp-config", "--disable-slash-commands"])
                .args(["--tools", ""])
                .arg("--system-prompt-file")
                .arg(system_file)
                // 사용량은 한 줄에 사건 하나씩 오는 출력에만 있다. 이 형식에는 --verbose가 필요하다.
                .args(["--no-session-persistence", "--output-format", "stream-json", "--verbose"])
                .arg("--json-schema")
                .arg(schema.to_string())
                // 요청은 다시 읽지 않으므로, 저장 요금이 비싼 1시간 캐시 대신 5분 캐시를 쓴다.
                .env("FORCE_PROMPT_CACHING_5M", "1")
                .env("CLAUDE_CODE_MAX_RETRIES", "0")
                .env("MAX_STRUCTURED_OUTPUT_RETRIES", "1");
        }
        Ai::Codex => {
            let schema_file = cache.join(format!("{}-schema.json", job.name));
            keep_fixed(&schema_file, job.schema)?;
            command.args(["exec", "--model", ai.model(job)]);
            // 값에 따옴표를 쓰지 않는다. 윈도우의 codex.cmd에 넘길 때 따옴표가 깨질 수 있다.
            for setting in [
                "model_reasoning_effort=low",
                "approval_policy=never",
                "web_search=disabled",
                "skills.include_instructions=false",
                "include_environment_context=false",
            ] {
                command.args(["-c", setting]);
            }
            if !joined {
                command.args(["-c", &format!("developer_instructions={}", job.prompt)]);
            }
            for feature in [
                "shell_tool",
                "view_image",
                "image_generation",
                "hooks",
                "plugins",
                "apps",
                "unbounded_connection_retries",
            ] {
                command.args(["--disable", feature]);
            }
            command
                .args(["--ignore-user-config", "--ignore-rules", "--ephemeral"])
                .args(["--skip-git-repo-check", "--sandbox", "read-only"])
                .args(["--no-subagents", "--json", "--output-schema"])
                .arg(schema_file)
                .arg("-")
                // 읽기 전용 샌드박스도 파일 읽기는 막지 않아, 실행 환경 자체를 없앤다.
                .env("CODEX_EXEC_SERVER_URL", "none");
        }
    }
    Ok(())
}

/// 함께 부른 다른 AI가 읽는 중일 수 있어, 같은 내용이면 두고 다르면 한 번에 바꾼다.
fn keep_fixed(path: &Path, text: &str) -> std::io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    store::save_bytes(path, text.as_bytes()).map_err(std::io::Error::other)
}

fn empty_dir(cache: &Path) -> std::io::Result<PathBuf> {
    let dir = cache.join("empty");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// API 키 변수가 있으면 구독 대신 요금이 청구되므로 기본 변수만 남긴다. 사람이 켰을 때만 pass_api_key로 더한다.
pub fn keep_only_basic_env(command: &mut Command, dirs: &[PathBuf]) {
    #[cfg(unix)]
    const KEPT: &[&str] = &["HOME", "USER", "LOGNAME", "SHELL", "LANG", "TMPDIR"];
    #[cfg(windows)]
    const KEPT: &[&str] = &[
        "USERPROFILE", "USERNAME", "HOMEDRIVE", "HOMEPATH", "APPDATA", "LOCALAPPDATA",
        "PROGRAMDATA", "PROGRAMFILES", "SYSTEMROOT", "SYSTEMDRIVE", "COMSPEC", "PATHEXT",
        "TEMP", "TMP",
    ];
    let own: Vec<(OsString, OsString)> = command
        .get_envs()
        .filter_map(|(key, value)| Some((key.to_owned(), value?.to_owned())))
        .collect();
    command.env_clear().envs(own);
    for name in KEPT {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    // npm으로 설치한 codex는 node를 PATH에서 찾는다.
    if let Ok(path) = std::env::join_paths(dirs) {
        command.env("PATH", path);
    }
}

/// 사용자가 이미 둔 키 변수를 값은 보지 않고 넘긴다. apiKeyHelper는 Claude Code가 자기 설정에서 직접 읽어 넘길 것이 없다.
/// 주소를 바꿔 쓰는 키는 다른 회사의 것일 수 있어, 그 주소 없이 Anthropic으로 보내지 않는다.
fn pass_api_key(command: &mut Command) {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(key) = set("ANTHROPIC_API_KEY").filter(|_| set("ANTHROPIC_BASE_URL").is_none()) {
        command.env("ANTHROPIC_API_KEY", key);
    }
}

/// 공식 설치기가 실행 파일을 두는 자리.
pub fn official_dir(app: &AppHandle, ai: Ai) -> Option<PathBuf> {
    if cfg!(windows) && ai == Ai::Codex {
        return Some(app.path().local_data_dir().ok()?.join("Programs/OpenAI/Codex/bin"));
    }
    Some(app.path().home_dir().ok()?.join(".local/bin"))
}

/// Finder에서 켠 앱은 PATH가 짧아, 두 CLI가 흔히 설치되는 폴더를 더한다.
pub fn search_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Ok(home) = app.path().home_dir() {
        for sub in [".local/bin", ".claude/local", ".npm-global/bin", ".volta/bin", ".bun/bin"] {
            dirs.push(home.join(sub));
        }
        #[cfg(windows)]
        dirs.push(home.join("AppData/Roaming/npm"));
        #[cfg(windows)]
        dirs.extend(official_dir(app, Ai::Codex));
        #[cfg(unix)]
        if let Ok(versions) = fs::read_dir(home.join(".nvm/versions/node")) {
            dirs.extend(versions.flatten().map(|version| version.path().join("bin")));
        }
    }
    #[cfg(unix)]
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    dirs.retain(|dir| dir.is_absolute() && dir.is_dir());
    dirs
}

pub fn find_program(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    #[cfg(unix)]
    let files = [name.to_string()];
    #[cfg(windows)]
    let files = [format!("{name}.exe"), format!("{name}.cmd")];
    dirs.iter()
        .flat_map(|dir| files.iter().map(move |file| dir.join(file)))
        .find(|path| path.is_file())
}

pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub enum RunError {
    Start(std::io::Error),
    Timeout,
    Stopped,
}

pub fn run(
    mut command: Command,
    input: String,
    timeout: Duration,
    call: u64,
) -> Result<Output, RunError> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    detach(&mut command);
    let mut child = command.spawn().map_err(RunError::Start)?;
    if let Some(mut stdin) = child.stdin.take() {
        // 먼저 끝난 CLI가 입력을 읽지 않을 수 있다. 까닭은 출력에서 읽는다.
        thread::spawn(move || drop(stdin.write_all(input.as_bytes())));
    }
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());

    let running = Running::start();
    let ended = wait(&mut child, timeout, call);
    drop(running);
    let status = ended?;
    // 하위 프로세스가 출력 통로를 쥐고 있어도 끝없이 기다리지 않는다.
    let collect = |from: Receiver<String>| {
        from.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
    };
    Ok(Output {
        success: status.success(),
        stdout: collect(stdout),
        stderr: collect(stderr),
    })
}

fn wait(child: &mut Child, timeout: Duration, call: u64) -> Result<ExitStatus, RunError> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(RunError::Start)? {
            return Ok(status);
        }
        let stopped = STOPPED.lock().unwrap().iter().any(|&n| n == call || n == EVERY);
        if stopped || started.elapsed() > timeout {
            kill_tree(child);
            return Err(if stopped { RunError::Stopped } else { RunError::Timeout });
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn read_in_background(source: Option<impl Read + Send + 'static>) -> Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut source) = source {
            let _ = source.read_to_end(&mut bytes);
        }
        let _ = sender.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    receiver
}

#[cfg(unix)]
pub fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
pub fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// CLI가 띄운 하위 프로세스까지 끝낸다.
pub fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    // SAFETY: detach가 이 자식을 자기 그룹의 우두머리로 만들었고, 아직 거두지 않아 번호가 재사용되지 않는다.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let mut taskkill = Command::new("taskkill");
        taskkill.args(["/T", "/F", "/PID", &child.id().to_string()]);
        detach(&mut taskkill);
        let _ = taskkill.output();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// 실패하면 까닭을 가릴 원문을 돌려준다.
fn read_claude<T: DeserializeOwned>(stdout: &str) -> Result<T, String> {
    let events = stdout.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let Some(result) = events.filter(|event| event["type"] == "result").last() else {
        // 사건의 줄에는 까닭을 가리는 말과 우연히 같은 글자가 들 수 있어, 사람이 읽을 줄만 돌려준다.
        return Err(stdout.lines().filter(|line| !line.starts_with('{')).collect::<Vec<_>>().join("\n"));
    };
    let detail = || result["result"].as_str().or(result["subtype"].as_str()).unwrap_or_default();
    if result["is_error"] == true {
        return Err(detail().to_string());
    }
    T::deserialize(&result["structured_output"]).map_err(|_| detail().to_string())
}

fn read_codex<T: DeserializeOwned>(stdout: &str) -> Result<T, String> {
    let mut answer = Err(String::new());
    for event in stdout.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let item = &event["item"];
        if event["type"] == "item.completed" && item["type"] == "agent_message" {
            let text = item["text"].as_str().unwrap_or_default();
            answer = serde_json::from_str(text).map_err(|_| text.to_string());
        } else if event["type"] == "turn.failed" {
            let message = event["error"]["message"].as_str().unwrap_or_default();
            return Err(message.to_string());
        }
    }
    answer
}

/// CLI는 까닭을 답(detail) 대신 표준 오류의 마지막 줄에만 적기도 한다.
fn explain(ai: Ai, detail: &str, stderr: &str) -> Failure {
    let lower = format!("{detail}\n{stderr}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    // 번호나 글자 수의 일부가 우연히 같을 수 있어, 따로 적힌 숫자만 응답 번호로 본다.
    let status = |code: &str| lower.split(|c: char| !c.is_alphanumeric()).any(|word| word == code);
    let label = ai.label();
    if has(&["not logged in", "please run /login", "codex login", "unauthorized", "authentication"]) || status("401") {
        Failure::login(ai)
    } else if has(&["usage limit", "rate limit", "hit your limit", "limit reached"]) || status("429") {
        Failure { kind: FailKind::Limit, text: format!("{label}의 사용 한도에 도달했습니다.") }
    } else {
        let filled = |line: &&str| !line.trim().is_empty();
        let line = detail.lines().find(filled).or(stderr.lines().rfind(filled));
        let short: String = hide_secrets(line.unwrap_or("까닭을 알 수 없음").trim()).chars().take(160).collect();
        format!("{label}가 정해진 답을 주지 않았습니다. ({short})").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_의_사건_가운데_마지막_결과만_답으로_읽는다() {
        let stdout = "{\"type\":\"rate_limit_event\"}\n{\"type\":\"result\",\"is_error\":false,\"structured_output\":{\"n\":1}}\n";
        assert_eq!(read_claude::<Value>(stdout), Ok(json!({ "n": 1 })));
        let failed = "{\"type\":\"system\",\"uuid\":\"401\"}\n{\"type\":\"result\",\"is_error\":true,\"result\":\"limit reached\"}";
        assert_eq!(read_claude::<Value>(failed), Err("limit reached".into()));
        assert_eq!(read_claude::<Value>("{\"type\":\"system\",\"uuid\":\"401\"}\n멈춤"), Err("멈춤".into()));
    }

    #[test]
    fn a_number_inside_another_is_not_a_status() {
        let kind = |text: &str| explain(Ai::Claude, text, "").kind;
        assert!(matches!(kind("API Error: 401 {\"type\":\"error\"}"), FailKind::Login));
        assert!(matches!(kind("status=429"), FailKind::Limit));
        for text in ["request req_84015 failed", "id 7f3e4290-1c", "14012 tokens"] {
            assert!(!matches!(kind(text), FailKind::Login | FailKind::Limit), "{text}");
        }
    }

    #[test]
    fn a_login_that_could_not_be_checked_is_not_a_missing_login() {
        let ended = |success| Ok(Output { success, stdout: String::new(), stderr: String::new() });
        let failed = |status| check_login(Ai::Codex, status).err();
        assert!(failed(ended(true)).is_none());
        assert!(matches!(failed(ended(false)).unwrap().kind, FailKind::Login));
        let unsure = failed(Err("Codex가 제때 끝나지 않았습니다.".into())).unwrap();
        assert!(matches!(unsure.kind, FailKind::Other) && unsure.text.contains("확인하지 못했습니다"), "{}", unsure.text);
    }

    /// npm으로 설치한 CLI는 윈도우에서 배치 파일이라, 넘긴 값이 cmd를 두 번 거친다.
    #[test]
    fn a_cli_installed_by_npm_gets_the_same_arguments() {
        let base = std::env::temp_dir().join(format!("hossam 인자 {}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("echo.js"), "let n = 0; process.stdin.on('data', d => { n += d.length; }).on('end', () => console.log(JSON.stringify([n, ...process.argv.slice(2)])));").unwrap();
        #[cfg(windows)]
        let shim = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\echo.js\" %*\r\n";
        #[cfg(unix)]
        let shim = "#!/bin/sh\nexec node \"$(dirname \"$0\")/echo.js\" \"$@\"\n";
        let mut dirs = vec![base.clone()];
        dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let jobs = [GROUPING, TALK, crate::deck::CONTINUING, crate::digest::DIGESTING, crate::digest::MERGING, crate::digest::IMAGINING, crate::memory::REMEMBERING, crate::make::MAKING];
        for ai in [Ai::Claude, Ai::Codex] {
            let file = base.join(if cfg!(windows) { format!("{}.cmd", ai.program()) } else { ai.program().into() });
            fs::write(&file, shim).unwrap();
            #[cfg(unix)]
            fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let program = find_program(&dirs, ai.program()).unwrap();
            assert_eq!(program, file);
            for job in &jobs {
                let mut command = Command::new(&program);
                prepare(&mut command, job, ai, &base, true).unwrap();
                keep_only_basic_env(&mut command, &dirs);
                let sent: Vec<String> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
                let output = run(command, "한글 \"요청\"".into(), Duration::from_secs(20), 0).unwrap_or_else(|_| panic!("{} {}", ai.label(), job.name));
                let got: Vec<Value> = serde_json::from_str(output.stdout.trim()).unwrap_or_else(|e| panic!("{e} {} {}", output.stdout, output.stderr));
                assert_eq!(got[0], "한글 \"요청\"".len(), "{}", job.name);
                assert_eq!(got[1..], sent, "{}", job.name);
            }
        }
        fs::remove_dir_all(&base).unwrap();
    }
}
