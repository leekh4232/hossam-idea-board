//! 「불편한 점 보내기」. GitHub에 로그인해 이 앱의 저장소에 이슈를 등록한다. AI는 부르지 않는다.
//!
//! 여러 Hossam 앱이 같은 규격을 따른다. hossam-repo-sync 저장소의 docs/feedback-spec.md에 있다.
//! 토큰과 device_code는 화면으로 넘기지 않고 오류 문구에도 넣지 않는다. 그래서 통신 오류의 글은 그대로 옮기지 않는다.

use crate::credential::{Store, System};
use crate::store;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{ConnectionDetails, Connector, DefaultConnector, Transport};
use url::form_urlencoded;

/// 모든 Hossam 앱이 함께 쓰는 GitHub App의 Client ID. 공개해도 되는 값이다.
const CLIENT_ID: &str = "Iv23li9tblDqvQfLGF2q";
const ISSUES_URL: &str = "https://api.github.com/repos/leekh4232/hossam-idea-board/issues";
const ISSUES_PAGE: &str = "https://github.com/leekh4232/hossam-idea-board/issues";
const MANUAL_PAGE: &str = "https://hossam.kr/apps/hossam-idea-board/manual.html";
const REVOKE_PAGE: &str = "https://github.com/settings/apps/authorizations";
const DEVICE_URL: &str = "https://github.com/login/device/code";
const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const GITHUB: &str = "https://github.com/";
const DRAFT: &str = "feedback-draft.json";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ANSWER: u64 = 1024 * 1024;
/// 만료되기 이만큼 전부터 갱신한다(초).
const REFRESH_EARLY: u64 = 300;

enum Failure {
    Cancelled,
    /// 로그인 서버에 닿지 못했거나 서버가 잠시 답하지 못한다.
    Unreachable(String),
    /// 토큰이 더는 통하지 않는다(HTTP 401).
    Unauthorized,
    /// 등록되지 않은 것이 확실하다.
    Certain(String),
    /// 보냈지만 등록됐는지 모른다. 저절로 다시 보내면 안 된다.
    Unknown,
}

/* ---------- 통신 ---------- */

struct Answer {
    status: u16,
    /// 요청이 많아 막았다는 머리말이 있다.
    limited: bool,
    /// 본문을 받다가 끊겼으면 없다. JSON이 아니면 Null이다.
    data: Option<Value>,
}

enum Lost {
    /// 서버에 연결하기 전이라 요청이 나가지 않았다.
    Before,
    After,
}

/// 시험에서는 정해 둔 답을 주는 것으로 바꾼다.
trait Net {
    /// 토큰이 있으면 이슈 등록(JSON), 없으면 로그인(폼)이다.
    fn post(&self, url: &str, token: Option<&str>, body: &str) -> Result<Answer, Lost>;
    fn wait(&self, job: &Job, seconds: u64) -> Result<(), Failure> {
        job.wait(Duration::from_secs(seconds))
    }
}

struct Github;

impl Net for Github {
    fn post(&self, url: &str, token: Option<&str>, body: &str) -> Result<Answer, Lost> {
        let connected = Arc::new(AtomicBool::new(false));
        let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
        let config = ureq::config::Config::builder()
            .tls_config(tls)
            .https_only(!cfg!(test))
            // 따라가면 토큰이 다른 주소로 갈 수 있다.
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .user_agent("hossam-idea-board")
            .build();
        let connector = DefaultConnector::default().chain(Mark(connected.clone()));
        let mut request = ureq::Agent::with_parts(config, connector, DefaultResolver::default()).post(url);
        request = match token {
            Some(token) => request
                .header("Accept", "application/vnd.github+json")
                .header("Content-Type", "application/json")
                .header("X-GitHub-Api-Version", "2026-03-10")
                .header("Authorization", format!("Bearer {token}")),
            None => request.header("Accept", "application/json").header("Content-Type", "application/x-www-form-urlencoded"),
        };
        let mut response = request.send(body).map_err(|_| if connected.load(Ordering::SeqCst) { Lost::After } else { Lost::Before })?;
        let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok());
        let limited = header("retry-after").is_some() || header("x-ratelimit-remaining") == Some("0");
        let status = response.status().as_u16();
        let bytes = response.body_mut().with_config().limit(MAX_ANSWER).read_to_vec();
        Ok(Answer { status, limited, data: bytes.ok().map(|bytes| serde_json::from_slice(&bytes).unwrap_or_default()) })
    }
}

/// 연결을 마쳤는지 적는다. 그 뒤의 실패는 요청이 이미 닿았을 수 있다.
#[derive(Debug)]
struct Mark(Arc<AtomicBool>);

impl<In: Transport> Connector<In> for Mark {
    type Out = In;
    fn connect(&self, _: &ConnectionDetails, chained: Option<In>) -> Result<Option<In>, ureq::Error> {
        self.0.store(chained.is_some(), Ordering::SeqCst);
        Ok(chained)
    }
}

/// 로그인 서버에 묻는다. 실패도 HTTP 200에 error로 올 수 있어 답을 그대로 돌려준다.
fn ask_login(net: &dyn Net, url: &str, fields: &[(&str, &str)]) -> Result<Value, Failure> {
    let unreachable = || Failure::Unreachable("GitHub에 연결하지 못했습니다. 인터넷 연결을 확인한 뒤 다시 보내세요.".into());
    let form = form_urlencoded::Serializer::new(String::new()).append_pair("client_id", CLIENT_ID).extend_pairs(fields).finish();
    let Answer { status, data, .. } = net.post(url, None, &form).map_err(|_| unreachable())?;
    if status == 429 || status >= 500 {
        return Err(Failure::Unreachable(format!("GitHub 로그인이 잠시 되지 않습니다(HTTP {status}). 조금 뒤에 다시 보내세요.")));
    }
    let data = data.ok_or_else(unreachable)?;
    if status != 200 && data["error"].is_null() {
        return Err(Failure::Certain(format!("GitHub 로그인을 하지 못했습니다(HTTP {status}).")));
    }
    Ok(data)
}

/* ---------- 보내기 한 번 ---------- */

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// 로그인까지. 언제든 취소할 수 있다.
    Preparing,
    /// 등록 요청을 보내기 시작했다. 취소할 수 없다.
    Posting,
    Cancelled,
}

/// 취소와 전송 시작을 잠금 하나로 판단해 둘 중 하나만 일어나게 한다.
struct Job {
    phase: Mutex<Phase>,
    changed: Condvar,
}

impl Job {
    fn new() -> Self {
        Self { phase: Mutex::new(Phase::Preparing), changed: Condvar::new() }
    }

    /// 취소했으면 참. 이미 보내기 시작했으면 거짓이다.
    fn cancel(&self) -> bool {
        let mut phase = self.phase.lock().unwrap();
        if *phase == Phase::Posting {
            return false;
        }
        *phase = Phase::Cancelled;
        self.changed.notify_all();
        true
    }

    fn start_post(&self) -> Result<(), Failure> {
        let mut phase = self.phase.lock().unwrap();
        if *phase == Phase::Cancelled {
            return Err(Failure::Cancelled);
        }
        *phase = Phase::Posting;
        Ok(())
    }

    /// 등록되지 않은 것이 확실해 다시 로그인할 때 부른다.
    fn back_to_login(&self) {
        *self.phase.lock().unwrap() = Phase::Preparing;
    }

    fn is_posting(&self) -> bool {
        *self.phase.lock().unwrap() == Phase::Posting
    }

    fn check(&self) -> Result<(), Failure> {
        self.wait(Duration::ZERO)
    }

    fn wait(&self, time: Duration) -> Result<(), Failure> {
        let phase = self.phase.lock().unwrap();
        let (phase, _) = self.changed.wait_timeout_while(phase, time, |phase| *phase != Phase::Cancelled).unwrap();
        if *phase == Phase::Cancelled { Err(Failure::Cancelled) } else { Ok(()) }
    }
}

/* ---------- 로그인 ---------- */

/// 만료 시각은 1970년부터의 초이고, 0이면 만료가 없다.
#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    access: String,
    access_until: u64,
    refresh: String,
    refresh_until: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn alive(until: u64, early: u64) -> bool {
    until == 0 || now() + early < until
}

impl Tokens {
    /// 토큰이 없는 답(오류)이면 없다.
    fn read(data: &Value) -> Option<Self> {
        let until = |key: &str| data[key].as_u64().map_or(0, |seconds| now() + seconds);
        Some(Self {
            access: data["access_token"].as_str().filter(|token| !token.is_empty())?.into(),
            access_until: until("expires_in"),
            refresh: data["refresh_token"].as_str().unwrap_or_default().into(),
            refresh_until: until("refresh_token_expires_in"),
        })
    }
}

#[derive(Default)]
struct Login {
    tokens: Option<Tokens>,
    /// 저장소를 쓸 수 없어 앱을 끄면 사라진다.
    unsaved: bool,
}

/// 이 앱의 GitHub 로그인. 자격 증명 저장소에 보관하고, 쓸 수 없으면 앱을 켜 둔 동안만 기억한다.
struct Account {
    store: Box<dyn Store>,
    /// 갱신을 동시에 두 번 하면 한쪽의 새 토큰이 무효가 되므로 갱신하는 동안 쥐고 있는다.
    login: Mutex<Login>,
}

impl Account {
    fn new(store: impl Store + 'static) -> Self {
        Self { store: Box::new(store), login: Mutex::default() }
    }

    fn state(&self) -> Signed {
        let login = self.login.lock().unwrap();
        Signed { signed_in: login.tokens.is_some() || self.store.exists().unwrap_or(false), saved: !login.unsaved }
    }

    /// 쓸 수 있는 토큰. 만료됐으면 갱신한다. 로그인해야 하면 없다.
    fn token(&self, net: &dyn Net) -> Result<Option<String>, Failure> {
        let mut login = self.login.lock().unwrap();
        if login.tokens.is_none() {
            // 접근을 거부했거나 읽을 수 없는 값이면 다시 로그인한다.
            login.tokens = self.store.load().ok().flatten().and_then(|kept| serde_json::from_str(&kept).ok());
        }
        let Some(tokens) = &login.tokens else { return Ok(None) };
        if alive(tokens.access_until, REFRESH_EARLY) {
            return Ok(Some(tokens.access.clone()));
        }
        let fresh = if !tokens.refresh.is_empty() && alive(tokens.refresh_until, 0) {
            Tokens::read(&ask_login(net, TOKEN_URL, &[("grant_type", "refresh_token"), ("refresh_token", &tokens.refresh)])?)
        } else {
            None
        };
        self.keep(&mut login, fresh);
        Ok(login.tokens.as_ref().map(|tokens| tokens.access.clone()))
    }

    /// 기기 로그인. 사용자가 브라우저에서 마칠 때까지 기다려 토큰을 돌려준다.
    fn sign_in(&self, net: &dyn Net, job: &Job, progress: &dyn Fn(Step)) -> Result<String, Failure> {
        let given = ask_login(net, DEVICE_URL, &[])?;
        job.check()?;
        let part = |key: &str| given[key].as_str().filter(|value| !value.is_empty());
        let page = part("verification_uri").filter(|page| page.starts_with(GITHUB));
        let (Some(device_code), Some(user_code), Some(page)) = (part("device_code"), part("user_code"), page) else {
            return Err(login_error(&given));
        };
        let deadline = Instant::now() + Duration::from_secs(given["expires_in"].as_u64().unwrap_or(900).min(3600));
        let mut interval = given["interval"].as_u64().unwrap_or(5);
        progress(Step::Code { user_code, page });
        loop {
            net.wait(job, interval)?;
            if Instant::now() >= deadline {
                return Err(login_error(&json!({ "error": "expired_token" })));
            }
            let fields = [("device_code", device_code), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")];
            let answer = match ask_login(net, TOKEN_URL, &fields) {
                // 잠깐 끊긴 것일 수 있어, 코드가 만료될 때까지 천천히 다시 묻는다.
                Err(Failure::Unreachable(_)) => {
                    interval += 5;
                    continue;
                }
                answer => answer?,
            };
            job.check()?; // 취소한 뒤에 도착한 토큰은 보관하지 않는다.
            if let Some(tokens) = Tokens::read(&answer) {
                let access = tokens.access.clone();
                self.keep(&mut self.login.lock().unwrap(), Some(tokens));
                return Ok(access);
            }
            match answer["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => interval = (interval + 5).max(answer["interval"].as_u64().unwrap_or(0)),
                _ => return Err(login_error(&answer)),
            }
        }
    }

    /// 이 컴퓨터의 로그인 정보를 지운다. 저장소에서 지우지 못했으면 거짓이다.
    fn sign_out(&self) -> bool {
        *self.login.lock().unwrap() = Login::default();
        self.store.delete().is_ok()
    }

    /// 서버가 받지 않는 토큰을 버린다.
    fn expire(&self) {
        self.keep(&mut self.login.lock().unwrap(), None);
    }

    /// 새 토큰으로 바로 바꿔 둔다. 없으면 버린다. 저장하지 못하면 메모리에만 둔다.
    fn keep(&self, login: &mut MutexGuard<Login>, tokens: Option<Tokens>) {
        let text = tokens.as_ref().and_then(|tokens| serde_json::to_string(tokens).ok());
        let saved = text.is_some_and(|text| self.store.save(&text).is_ok());
        if !saved {
            let _ = self.store.delete(); // 무효가 된 옛 토큰을 남기지 않는다.
        }
        **login = Login { unsaved: tokens.is_some() && !saved, tokens };
    }
}

fn login_error(answer: &Value) -> Failure {
    Failure::Certain(match answer["error"].as_str().unwrap_or_default() {
        "expired_token" => "로그인 코드의 시간이 지났습니다. 다시 보내면 새 코드를 받습니다.".into(),
        "access_denied" => "GitHub에서 로그인을 취소했습니다. 다시 보내면 새 코드를 받습니다.".into(),
        "device_flow_disabled" => "이 앱의 GitHub 로그인이 꺼져 있습니다. 앱을 만든 사람이 설정을 고쳐야 합니다.".into(),
        "incorrect_client_credentials" => "이 앱의 GitHub 로그인 설정이 맞지 않습니다. 앱을 만든 사람이 고쳐야 합니다.".into(),
        "" => "GitHub 로그인에 실패했습니다.".into(),
        other => format!("GitHub 로그인에 실패했습니다({other})."),
    })
}

/* ---------- 이슈 등록 ---------- */

/// 쓰던 글.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    title: String,
    body: String,
    /// 보냈지만 등록됐는지 모르는 글이다.
    uncertain: bool,
}

#[derive(Debug, PartialEq)]
struct Issue {
    number: u64,
    page: String,
}

enum Step<'a> {
    Code { user_code: &'a str, page: &'a str },
    Posting,
}

/// about(앱과 운영체제의 버전) 말고는 아무것도 붙이지 않는다.
fn issue_body(body: &str, about: &str) -> String {
    format!("{}\n\n---\n\n{about}", body.trim()).trim_start().into()
}

fn create_issue(net: &dyn Net, token: &str, draft: &Draft, about: &str) -> Result<Issue, Failure> {
    let request = json!({ "title": draft.title.trim(), "body": issue_body(&draft.body, about) }).to_string();
    let Answer { status, limited, data } = net.post(ISSUES_URL, Some(token), &request).map_err(|lost| match lost {
        Lost::Before => Failure::Certain("GitHub에 연결하지 못해 보내지 못했습니다. 인터넷 연결을 확인한 뒤 다시 보내세요.".into()),
        Lost::After => Failure::Unknown,
    })?;
    let data = data.unwrap_or_default();
    let reason = match status {
        200..=299 => {
            let page = data["html_url"].as_str().filter(|page| page.starts_with(GITHUB));
            let issue = data["number"].as_u64().zip(page);
            return issue.map(|(number, page)| Issue { number, page: page.into() }).ok_or(Failure::Unknown);
        }
        // 등록한 뒤에 응답만 실패했을 수 있다.
        500.. => return Err(Failure::Unknown),
        401 => return Err(Failure::Unauthorized),
        _ if status == 429 || status == 403 && limited => "짧은 시간에 요청이 많아 GitHub이 잠시 막았습니다. 조금 뒤에 다시 보내세요",
        403 => "이 계정으로는 이슈를 등록할 수 없다고 GitHub이 답했습니다. 앱의 권한이나 저장소, 계정의 제한 때문일 수 있습니다",
        404 => "저장소를 찾지 못했거나, 이 로그인으로는 그 저장소에 이슈를 등록할 수 없습니다",
        410 => "이 저장소는 지금 이슈를 받지 않습니다",
        422 => "GitHub이 제목이나 내용을 받지 않았습니다",
        _ => "GitHub이 요청을 받지 않았습니다",
    };
    let message: String = data["message"].as_str().unwrap_or_default().chars().take(300).collect();
    let message = if message.is_empty() { message } else { format!("\nGitHub의 답: {message}") };
    Err(Failure::Certain(format!("{reason}(HTTP {status}).{message}")))
}

/// 로그인이 필요하면 이어서 하고 이슈를 등록한다. keep은 쓰던 글을 파일에 남긴다.
fn send(
    net: &dyn Net,
    account: &Account,
    job: &Job,
    draft: &Draft,
    about: &str,
    keep: &dyn Fn(&Draft),
    progress: &dyn Fn(Step),
) -> Result<Issue, Failure> {
    let mut token = account.token(net)?;
    let mut just_signed_in = false;
    loop {
        let access = match token.take() {
            Some(access) => access,
            None => {
                just_signed_in = true;
                account.sign_in(net, job, progress)?
            }
        };
        job.start_post()?;
        progress(Step::Posting);
        // 답을 받기 전에 앱이 꺼져도 다음에 켤 때 이미 등록됐을 수 있음을 알도록 먼저 적는다.
        keep(&Draft { uncertain: true, ..draft.clone() });
        match create_issue(net, &access, draft, about) {
            Ok(issue) => {
                keep(&Draft::default());
                return Ok(issue);
            }
            Err(Failure::Unknown) => return Err(Failure::Unknown),
            Err(failure) => {
                keep(draft); // 등록되지 않은 것이 확실하므로 보내기 전의 표시로 되돌린다.
                if !matches!(failure, Failure::Unauthorized) {
                    return Err(failure);
                }
                account.expire();
                if just_signed_in {
                    return Err(Failure::Certain("GitHub이 로그인을 받지 않았습니다(HTTP 401). 조금 뒤에 다시 보내세요.".into()));
                }
                job.back_to_login();
            }
        }
    }
}

/* ---------- 화면에서 부르는 것 ---------- */

pub struct Feedback {
    account: Account,
    job: Mutex<Option<Arc<Job>>>,
    /// 마지막으로 받은 로그인 페이지와 등록한 이슈의 주소. 화면은 주소를 정하지 못하고 이름으로만 연다.
    login_page: Mutex<String>,
    issue_page: Mutex<String>,
}

impl Default for Feedback {
    fn default() -> Self {
        Self { account: Account::new(System), job: Mutex::default(), login_page: Mutex::default(), issue_page: Mutex::default() }
    }
}

#[derive(Serialize)]
pub struct Opened {
    draft: Draft,
    /// 적던 글을 읽지 못한 까닭.
    problem: Option<String>,
    about: String,
}

#[derive(Serialize)]
pub struct Signed {
    signed_in: bool,
    saved: bool,
}

/// 코드가 있으면 브라우저에 입력할 코드이고, 없으면 등록 요청을 보내기 시작한 것이다.
#[derive(Clone, Serialize)]
pub struct Progress {
    code: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Outcome {
    Sent { number: u64 },
    Failed { text: String },
    Unknown { text: String },
    Cancelled,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Page {
    Login,
    Issues,
    Issue,
    Revoke,
}

fn about(app: &AppHandle) -> String {
    format!("Hossam Idea Board {} · {}", app.package_info().version, system())
}

#[cfg(windows)]
fn system() -> String {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: 정수뿐인 구조체라 0으로 채워도 되고, 크기를 적어 넘긴다.
    let version = unsafe {
        let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..std::mem::zeroed() };
        RtlGetVersion(&mut version);
        version
    };
    // 윈도우 11도 주 버전은 10이고 빌드 번호로만 가른다.
    let name = if version.dwBuildNumber >= 22000 { 11 } else { version.dwMajorVersion };
    format!("Windows {name} (빌드 {})", version.dwBuildNumber)
}

#[cfg(not(windows))]
fn system() -> String {
    let output = Command::new("/usr/bin/sw_vers").arg("-productVersion").output();
    let version = output.map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string()).unwrap_or_default();
    format!("macOS {version}").trim_end().into()
}

fn keep_draft(app: &AppHandle, draft: &Draft) -> Result<(), String> {
    let path = store::data_file(app, DRAFT)?;
    if draft.title.trim().is_empty() && draft.body.trim().is_empty() {
        store::remove_kept(&path)
    } else {
        store::save(&path, draft)
    }
}

#[tauri::command(async)]
pub fn open_feedback(app: AppHandle) -> Opened {
    let kept = store::data_file(&app, DRAFT).and_then(|path| store::load_kept(&path));
    let (draft, problem) = kept.map_or_else(|why| (None, Some(why)), |draft| (draft, None));
    Opened { draft: draft.unwrap_or_default(), problem, about: about(&app) }
}

/// 보내는 동안의 글은 보내기가 직접 적는다. 늦게 온 저장이 그 표시를 지우지 않게 한다.
#[tauri::command(async)]
pub fn save_feedback(app: AppHandle, state: State<Feedback>, draft: Draft) -> Result<(), String> {
    let job = state.job.lock().unwrap();
    if job.is_none() { keep_draft(&app, &draft) } else { Ok(()) }
}

#[tauri::command(async)]
pub fn feedback_login(state: State<Feedback>) -> Signed {
    state.account.state()
}

#[tauri::command]
pub async fn send_feedback(app: AppHandle, draft: Draft, progress: Channel<Progress>) -> Outcome {
    let job = Arc::new(Job::new());
    {
        let state = app.state::<Feedback>();
        let mut current = state.job.lock().unwrap();
        if current.is_some() {
            return Outcome::Failed { text: "앞서 보낸 글의 결과를 기다리는 중입니다.".into() };
        }
        *current = Some(job.clone());
    }
    let (handle, running) = (app.clone(), job.clone());
    let result = tauri::async_runtime::spawn_blocking(move || {
        let state = handle.state::<Feedback>();
        let report = |step: Step| {
            let code = match step {
                Step::Code { user_code, page } => {
                    *state.login_page.lock().unwrap() = page.into();
                    Some(user_code.to_string())
                }
                Step::Posting => None,
            };
            let _ = progress.send(Progress { code });
        };
        // 저장하지 못해도 글은 화면에 남아 있으므로 보내기를 막지 않는다.
        let keep = |draft: &Draft| {
            let _ = keep_draft(&handle, draft);
        };
        send(&Github, &state.account, &running, &draft, &about(&handle), &keep, &report)
    })
    .await;
    let state = app.state::<Feedback>();
    let mut current = state.job.lock().unwrap();
    // 취소한 뒤에 새로 보낸 것이 있으면 그대로 둔다.
    if current.as_ref().is_some_and(|current| Arc::ptr_eq(current, &job)) {
        *current = None;
    }
    match result {
        Ok(Ok(Issue { number, page })) => {
            *state.issue_page.lock().unwrap() = page;
            Outcome::Sent { number }
        }
        Ok(Err(Failure::Cancelled)) => Outcome::Cancelled,
        Ok(Err(Failure::Certain(text) | Failure::Unreachable(text))) => Outcome::Failed { text },
        Ok(Err(Failure::Unauthorized)) => Outcome::Failed { text: "GitHub이 로그인을 받지 않았습니다.".into() },
        Ok(Err(Failure::Unknown)) => Outcome::Unknown { text: "GitHub의 응답을 받지 못해 등록됐는지 알 수 없습니다.".into() },
        // 예상하지 못한 오류의 글에는 토큰이 섞일 수 있어 옮기지 않는다.
        Err(_) if job.is_posting() => Outcome::Unknown { text: "보내는 중에 예상하지 못한 오류가 났습니다.".into() },
        Err(_) => Outcome::Failed { text: "예상하지 못한 오류로 보내지 못했습니다.".into() },
    }
}

/// 취소했으면 참. 이미 등록 요청을 보내기 시작했거나 끝났으면 거짓이다.
#[tauri::command(async)]
pub fn cancel_feedback(state: State<Feedback>) -> bool {
    let mut job = state.job.lock().unwrap();
    let cancelled = job.as_ref().is_some_and(|job| job.cancel());
    if cancelled {
        *job = None;
    }
    cancelled
}

#[tauri::command(async)]
pub fn sign_out_feedback(state: State<Feedback>) -> bool {
    state.account.sign_out()
}

#[tauri::command(async)]
pub fn open_feedback_page(state: State<Feedback>, page: Page) -> Result<(), String> {
    let address = match page {
        Page::Login => state.login_page.lock().unwrap().clone(),
        Page::Issue => state.issue_page.lock().unwrap().clone(),
        Page::Issues => ISSUES_PAGE.into(),
        Page::Revoke => REVOKE_PAGE.into(),
    };
    browse(&address)
}

#[tauri::command(async)]
pub fn open_manual() -> Result<(), String> {
    browse(MANUAL_PAGE)
}

/// 기본 브라우저로 연다. 주소는 앱이 정한 것만 넘긴다.
pub fn browse(address: &str) -> Result<(), String> {
    #[cfg(windows)]
    let opened = Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", address]).spawn().is_ok();
    #[cfg(not(windows))]
    let opened = Command::new("/usr/bin/open").arg(address).status().is_ok_and(|status| status.success());
    if opened { Ok(()) } else { Err(format!("브라우저를 열지 못했습니다. 이 주소를 직접 열어 주세요. {address}")) }
}

/// 가짜 서버와 메모리에만 두는 저장소로 본다. 실제 GitHub, 자격 증명 저장소, 앱의 데이터 폴더에는 닿지 않는다.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::credential::Unusable;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    const SECRETS: [&str; 5] = ["DEV-SECRET", "ghu_old", "ghr_old", "ghu_new", "ghr_new"];

    #[derive(Clone, Default)]
    struct Memory {
        value: Arc<Mutex<Option<String>>>,
        broken: bool,
    }

    impl Memory {
        /// 접근 토큰이 left초 뒤에 만료되는 로그인.
        fn signed_in(left: u64) -> Self {
            let tokens = Tokens { access: "ghu_old".into(), access_until: now() + left, refresh: "ghr_old".into(), refresh_until: now() + 86400 };
            Self { value: Arc::new(Mutex::new(serde_json::to_string(&tokens).ok())), broken: false }
        }
        fn usable(&self) -> Result<MutexGuard<'_, Option<String>>, Unusable> {
            if self.broken { Err(Unusable) } else { Ok(self.value.lock().unwrap()) }
        }
        fn kept(&self) -> Option<Value> {
            self.value.lock().unwrap().as_ref().map(|text| serde_json::from_str(text).unwrap())
        }
    }

    impl Store for Memory {
        fn exists(&self) -> Result<bool, Unusable> {
            Ok(self.usable()?.is_some())
        }
        fn load(&self) -> Result<Option<String>, Unusable> {
            Ok(self.usable()?.clone())
        }
        fn save(&self, value: &str) -> Result<(), Unusable> {
            *self.usable()? = Some(value.into());
            Ok(())
        }
        fn delete(&self) -> Result<(), Unusable> {
            *self.usable()? = None;
            Ok(())
        }
    }

    /// 정해 둔 차례대로 답하는 서버. 기다리는 시간은 적기만 하고 바로 지나간다.
    struct Fake {
        answers: RefCell<VecDeque<Result<Answer, Lost>>>,
        calls: RefCell<Vec<(String, Option<String>, String)>>,
        waits: RefCell<Vec<u64>>,
    }

    impl Fake {
        fn new(answers: Vec<Result<Answer, Lost>>) -> Self {
            Self { answers: RefCell::new(answers.into()), calls: RefCell::default(), waits: RefCell::default() }
        }
    }

    impl Net for Fake {
        fn post(&self, url: &str, token: Option<&str>, body: &str) -> Result<Answer, Lost> {
            self.calls.borrow_mut().push((url.into(), token.map(str::to_string), body.into()));
            self.answers.borrow_mut().pop_front().expect("정해 둔 답보다 많이 불렀다")
        }
        fn wait(&self, job: &Job, seconds: u64) -> Result<(), Failure> {
            self.waits.borrow_mut().push(seconds);
            job.check()
        }
    }

    fn says(status: u16, data: Value) -> Result<Answer, Lost> {
        Ok(Answer { status, limited: false, data: Some(data) })
    }
    fn code() -> Result<Answer, Lost> {
        says(200, json!({ "device_code": "DEV-SECRET", "user_code": "ABCD-1234", "verification_uri": "https://github.com/login/device", "expires_in": 900, "interval": 5 }))
    }
    fn token() -> Result<Answer, Lost> {
        says(200, json!({ "access_token": "ghu_new", "expires_in": 28800, "refresh_token": "ghr_new", "refresh_token_expires_in": 15897600 }))
    }
    fn created() -> Result<Answer, Lost> {
        says(201, json!({ "number": 12, "html_url": "https://github.com/leekh4232/hossam-idea-board/issues/12" }))
    }
    fn login_says(error: &str) -> Result<Answer, Lost> {
        says(200, json!({ "error": error }))
    }
    fn draft() -> Draft {
        Draft { title: " 제목 ".into(), body: "내용".into(), uncertain: false }
    }

    struct Sent {
        result: Result<Issue, Failure>,
        /// 파일에 적었을 글의 차례.
        kept: Vec<Draft>,
        /// 화면에 알린 것. 코드가 없으면 보내기 시작한 것이다.
        steps: Vec<Option<String>>,
    }

    fn send_draft(net: &Fake, account: &Account, draft: &Draft) -> Sent {
        let (kept, steps) = (RefCell::default(), RefCell::default());
        let progress = |step: Step| RefCell::<Vec<_>>::borrow_mut(&steps).push(match step {
            Step::Code { user_code, .. } => Some(user_code.to_string()),
            Step::Posting => None,
        });
        let keep = |draft: &Draft| RefCell::<Vec<_>>::borrow_mut(&kept).push(draft.clone());
        let result = send(net, account, &Job::new(), draft, "앱 1.0 · OS 1", &keep, &progress);
        Sent { result, kept: kept.into_inner(), steps: steps.into_inner() }
    }

    /// 등록되지 않은 것이 확실한 실패의 문구. 토큰과 device_code가 없는지도 본다.
    fn reason(sent: &Sent) -> String {
        let Err(Failure::Certain(text) | Failure::Unreachable(text)) = &sent.result else { panic!("확실한 실패가 아니다") };
        assert!(SECRETS.iter().all(|secret| !text.contains(secret)), "비밀값이 문구에 있다");
        text.clone()
    }

    #[test]
    fn first_send_signs_in_then_registers() {
        let store = Memory::default();
        let slow = says(200, json!({ "error": "slow_down", "interval": 12 }));
        let net = Fake::new(vec![code(), login_says("authorization_pending"), login_says("slow_down"), slow, token(), created()]);
        let sent = send_draft(&net, &Account::new(store.clone()), &draft());
        assert_eq!(sent.result.ok().map(|issue| issue.number), Some(12));
        assert_eq!(sent.steps, [Some("ABCD-1234".to_string()), None]);
        assert_eq!(*net.waits.borrow(), [5, 5, 10, 15]);
        assert_eq!(store.kept().unwrap()["refresh"], "ghr_new");
        let calls = net.calls.borrow();
        assert_eq!(calls[0], (DEVICE_URL.to_string(), None, format!("client_id={CLIENT_ID}")));
        let (url, access, body) = calls.last().unwrap();
        assert_eq!((url.as_str(), access.as_deref()), (ISSUES_URL, Some("ghu_new")));
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({ "title": "제목", "body": "내용\n\n---\n\n앱 1.0 · OS 1" }));
        assert_eq!(sent.kept, [Draft { uncertain: true, ..draft() }, Draft::default()]);
    }

    #[test]
    fn sign_in_failures_tell_why_without_secrets() {
        for (error, text) in [
            ("expired_token", "시간이 지났습니다"),
            ("access_denied", "취소했습니다"),
            ("device_flow_disabled", "꺼져 있습니다"),
            ("incorrect_client_credentials", "설정이 맞지 않습니다"),
            ("incorrect_device_code", "incorrect_device_code"),
        ] {
            let sent = send_draft(&Fake::new(vec![code(), login_says(error)]), &Account::new(Memory::default()), &draft());
            assert!(reason(&sent).contains(text), "{error}");
            assert!(sent.kept.is_empty(), "보내기 전의 글에 표시를 남기지 않는다");
        }
        let first = |answer| reason(&send_draft(&Fake::new(vec![answer]), &Account::new(Memory::default()), &draft()));
        assert!(first(says(400, json!({ "error": "device_flow_disabled" }))).contains("꺼져 있습니다"));
        assert!(first(says(503, json!({}))).contains("조금 뒤에"));
        assert!(first(Err(Lost::Before)).contains("연결하지 못했습니다"));
        let elsewhere = json!({ "device_code": "DEV-SECRET", "user_code": "A", "verification_uri": "https://github.com.example/x" });
        assert!(first(says(200, elsewhere)).contains("실패했습니다"));
    }

    #[test]
    fn sign_in_survives_short_disconnection() {
        let net = Fake::new(vec![code(), Err(Lost::After), says(429, json!({})), token(), created()]);
        assert!(send_draft(&net, &Account::new(Memory::default()), &draft()).result.is_ok());
        assert_eq!(*net.waits.borrow(), [5, 10, 15]);
    }

    #[test]
    fn cancel_and_post_exclude_each_other() {
        let (store, job) = (Memory::default(), Job::new());
        let net = Fake::new(vec![code()]);
        let result = send(&net, &Account::new(store.clone()), &job, &draft(), "", &|_| panic!("글에 표시를 남겼다"), &|_| assert!(job.cancel()));
        assert!(matches!(result, Err(Failure::Cancelled)));
        assert!(store.kept().is_none() && net.calls.borrow().len() == 1);

        let job = Job::new();
        assert!(job.start_post().is_ok() && !job.cancel());
        let job = Arc::new(Job::new());
        let waiting = { let job = job.clone(); thread::spawn(move || job.wait(Duration::from_secs(30)).is_err()) };
        assert!(job.cancel() && waiting.join().unwrap(), "기다리던 것도 바로 멈춘다");
        assert!(job.start_post().is_err());
    }

    #[test]
    fn token_arriving_after_cancel_is_dropped() {
        /// 토큰을 주는 바로 그때 취소되는 서버.
        struct Late<'a>(Fake, &'a Job);
        impl Net for Late<'_> {
            fn post(&self, url: &str, token: Option<&str>, body: &str) -> Result<Answer, Lost> {
                if url == TOKEN_URL {
                    self.1.cancel();
                }
                self.0.post(url, token, body)
            }
            fn wait(&self, job: &Job, seconds: u64) -> Result<(), Failure> {
                self.0.wait(job, seconds)
            }
        }
        let (store, job) = (Memory::default(), Job::new());
        let net = Late(Fake::new(vec![code(), token()]), &job);
        assert!(matches!(send(&net, &Account::new(store.clone()), &job, &draft(), "", &|_| {}, &|_| {}), Err(Failure::Cancelled)));
        assert!(store.kept().is_none());
    }

    #[test]
    fn refresh_replaces_both_tokens_once() {
        let store = Memory::signed_in(REFRESH_EARLY - 10);
        let (net, account) = (Fake::new(vec![token()]), Account::new(store.clone()));
        for _ in 0..2 {
            assert_eq!(account.token(&net).ok().flatten().as_deref(), Some("ghu_new"));
        }
        let calls = net.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].2, format!("client_id={CLIENT_ID}&grant_type=refresh_token&refresh_token=ghr_old"));
        let kept = store.kept().unwrap();
        assert_eq!((&kept["access"], &kept["refresh"]), (&json!("ghu_new"), &json!("ghr_new")));
    }

    #[test]
    fn rejected_refresh_signs_out_but_disconnection_keeps_login() {
        let store = Memory::signed_in(10);
        let account = Account::new(store.clone());
        let net = Fake::new(vec![Err(Lost::After), says(502, json!({})), login_says("bad_refresh_token")]);
        for _ in 0..2 {
            assert!(matches!(account.token(&net), Err(Failure::Unreachable(_))));
            assert!(store.kept().is_some());
        }
        assert!(matches!(account.token(&net), Ok(None)));
        assert!(store.kept().is_none());
    }

    #[test]
    fn unusable_store_keeps_login_in_memory_only() {
        let account = Account::new(Memory { broken: true, ..Memory::default() });
        let net = Fake::new(vec![code(), token(), created(), created()]);
        assert!(send_draft(&net, &account, &draft()).result.is_ok());
        let Signed { signed_in, saved } = account.state();
        assert!(signed_in && !saved);
        assert!(send_draft(&net, &account, &draft()).result.is_ok(), "다시 로그인하지 않는다");
        assert!(!account.sign_out() && !account.state().signed_in);
    }

    #[test]
    fn rejected_token_signs_in_again_only_once() {
        let store = Memory::signed_in(3600);
        let refused = || says(401, json!({ "message": "Bad credentials" }));
        let net = Fake::new(vec![refused(), code(), token(), refused()]);
        let sent = send_draft(&net, &Account::new(store.clone()), &draft());
        assert!(reason(&sent).contains("401"));
        assert!(net.answers.borrow().is_empty() && store.kept().is_none());
        assert_eq!(sent.kept.last(), Some(&draft()));
    }

    #[test]
    fn certain_failures_keep_draft_and_earlier_doubt() {
        let limited = || Ok(Answer { status: 403, limited: true, data: Some(json!({})) });
        let cases = [
            (says(403, json!({ "message": "Resource not accessible by integration" })), "Resource not accessible"),
            (limited(), "조금 뒤에"),
            (says(429, json!({})), "조금 뒤에"),
            (says(404, json!({ "message": "Not Found" })), "HTTP 404"),
            (says(410, json!({})), "이슈를 받지 않습니다"),
            (says(422, json!({})), "제목이나 내용"),
            (says(307, json!({})), "HTTP 307"),
            (Err(Lost::Before), "연결하지 못해"),
        ];
        for (n, (answer, text)) in cases.into_iter().enumerate() {
            let before = Draft { uncertain: n % 2 == 1, ..draft() };
            let sent = send_draft(&Fake::new(vec![answer]), &Account::new(Memory::signed_in(3600)), &before);
            assert!(reason(&sent).contains(text), "{text}");
            assert_eq!(sent.kept.last(), Some(&before), "보내기 전의 표시로 돌아간다");
        }
    }

    #[test]
    fn missing_answer_is_marked_and_never_resent() {
        let cut = Ok(Answer { status: 201, limited: false, data: None });
        for answer in [Err(Lost::After), says(502, json!({})), says(201, json!({})), cut] {
            let net = Fake::new(vec![answer]);
            let sent = send_draft(&net, &Account::new(Memory::signed_in(3600)), &draft());
            assert!(matches!(sent.result, Err(Failure::Unknown)));
            assert_eq!(net.calls.borrow().len(), 1);
            assert_eq!(sent.kept, [Draft { uncertain: true, ..draft() }]);
        }
    }

    /// 이 컴퓨터 안의 서버로 실제 통신 코드를 본다. 답을 주면 요청의 글을 돌려받는다.
    fn serve(answer: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/issues", listener.local_addr().unwrap());
        let served = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let (mut request, mut part) = (String::new(), [0; 4096]);
            while !request.ends_with("BODY") {
                let size = stream.read(&mut part).unwrap();
                assert!(size > 0, "요청이 끝나기 전에 끊겼다");
                request.push_str(&String::from_utf8_lossy(&part[..size]));
            }
            stream.write_all(answer.as_bytes()).unwrap();
            request
        });
        (url, served)
    }

    #[test]
    fn real_client_tells_before_from_after_and_stays_put() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(matches!(Github.post(&format!("http://{closed}/"), None, "BODY"), Err(Lost::Before)));

        let (url, served) = serve("");
        assert!(matches!(Github.post(&url, Some("ghu_old"), "BODY"), Err(Lost::After)));
        assert!(served.join().unwrap().to_lowercase().contains("authorization: bearer ghu_old"));

        let (url, served) = serve("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/\r\nX-RateLimit-Remaining: 0\r\nContent-Length: 2\r\n\r\n{}");
        let Ok(answer) = Github.post(&url, None, "BODY") else { panic!("옮겨 가라는 답을 그대로 받지 못했다") };
        assert_eq!((answer.status, answer.limited, answer.data), (302, true, Some(json!({}))));
        assert!(!served.join().unwrap().to_lowercase().contains("authorization"));
    }
}
