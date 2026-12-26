//! Claude Code와 Codex가 있는지, 쓸 수 있는 버전인지, 로그인했는지를 나눠서 알려 주고, 사람이 누를 때만 설치한다.
//!
//! 설치는 두 회사의 공식 설치 스크립트를 https로 받아 고치지 않고 그대로 실행한다. 실행 파일의 해시는 그 스크립트가 확인한다.
//! 주소와 옵션은 여기에 적힌 것만 쓰고, 화면이나 받은 글에서 온 값은 명령에 넣지 않는다.
//! 로그인은 두 회사의 프로그램이 하며, 앱은 비밀번호나 토큰을 받거나 저장하지 않는다. 근거는 DESIGN.md의 「AI의 설치와 로그인」에 있다.

use crate::ai::{self, Ai, RunError};
use crate::{feedback, past, read};
use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// 설치 스크립트의 크기. 2026-12-24에 가장 큰 것이 71KB였다.
const MAX_SCRIPT: u64 = 2 * 1024 * 1024;
const FETCH_TIME: Duration = Duration::from_secs(30);
/// 실행 파일이 수백 MB라 느린 인터넷에서도 끝날 만큼 둔다. 기다리는 동안 언제든 그만둘 수 있다.
const INSTALL_TIME: Duration = Duration::from_secs(40 * 60);
/// 설치한 뒤 처음 켤 때는 운영체제가 검사하느라 오래 걸릴 수 있다.
const FIRST_RUN_TIME: Duration = Duration::from_secs(90);
const LOOK_TIME: Duration = Duration::from_secs(20);

/// 한 번에 하나만 설치한다.
static INSTALLING: Mutex<()> = Mutex::new(());

#[derive(Serialize)]
pub struct Installed {
    claude: State,
    codex: State,
}

#[derive(Serialize)]
pub struct State {
    /// 찾은 실행 파일의 자리.
    place: Option<PathBuf>,
    /// 실행해서 받은 버전. 찾았는데 없으면 실행되지 않는 것이다.
    version: Option<String>,
    /// 이 앱의 기능을 확인한 버전보다 낮으면 그 버전. 막지는 않는다.
    older_than: Option<String>,
    /// 이 앱에서 쓸 로그인이 있는지. 확인하지 못했으면 None이다.
    login: Option<bool>,
    /// Claude Code가 지금 쓰는 로그인 방법(공식 명령줄 문서의 authMethod). Codex이거나 모르면 None이다.
    method: Option<String>,
    /// 없거나, 공식 설치 위치의 것이 실행되지 않을 때만 있다. 다른 방법으로 설치한 것은 건드리지 않는다.
    plan: Option<Plan>,
}

/// 설치하기 전에 보일 것.
#[derive(Serialize)]
struct Plan {
    script: &'static str,
    files: &'static str,
    into: String,
    changes: Vec<&'static str>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Fetch,
    Install,
    Check,
}

type Version = [u32; 3];

/// 앱이 부르는 옵션을 실제 호출로 확인한 버전(DESIGN.md의 「로컬 AI 연결」).
fn confirmed(ai: Ai) -> Version {
    match ai {
        Ai::Claude => [2, 1, 355],
        Ai::Codex => [0, 179, 0],
    }
}

fn script_url(ai: Ai) -> &'static str {
    match (ai, cfg!(windows)) {
        (Ai::Claude, false) => "https://claude.ai/install.sh",
        (Ai::Claude, true) => "https://claude.ai/install.ps1",
        (Ai::Codex, false) => "https://chatgpt.com/codex/install.sh",
        (Ai::Codex, true) => "https://chatgpt.com/codex/install.ps1",
    }
}

fn plan(ai: Ai, app: &AppHandle) -> Plan {
    let changes: &[&str] = match (ai, cfg!(windows)) {
        (Ai::Claude, false) => &[
            "~/.local/share/claude에 실행 파일을, ~/.local/bin에 그것을 가리키는 링크를 둡니다.",
            "~/.claude.json에 설치 방법을 적고, 받는 동안 ~/.claude/downloads를 씁니다.",
            "셸 설정 파일은 바꾸지 않습니다. 터미널에서도 쓰려면 ~/.local/bin을 PATH에 직접 더해야 합니다.",
            "설치한 뒤에는 Claude Code가 스스로 새 버전으로 갱신합니다.",
        ],
        (Ai::Claude, true) => &[
            "사용자 폴더의 .local\\share\\claude와 .local\\bin에 실행 파일을 둡니다.",
            "사용자 폴더의 .claude.json에 설치 방법을 적고, 받는 동안 .claude\\downloads를 씁니다.",
            "PATH는 바꾸지 않습니다. 터미널에서도 쓰려면 .local\\bin을 PATH에 직접 더해야 합니다.",
            "설치한 뒤에는 Claude Code가 스스로 새 버전으로 갱신합니다.",
        ],
        (Ai::Codex, false) => &[
            "~/.codex/packages에 실행 파일을, ~/.local/bin에 그것을 가리키는 링크를 둡니다. 이미 있는 Codex의 설정과 로그인은 바꾸지 않습니다.",
            "셸 설정 파일은 바꾸지 않습니다. 터미널에서도 쓰려면 ~/.local/bin을 PATH에 직접 더해야 합니다.",
        ],
        (Ai::Codex, true) => &[
            "사용자 폴더의 .codex\\packages에 실행 파일을 두고, 위의 위치에서 그것을 가리킵니다. 이미 있는 Codex의 설정과 로그인은 바꾸지 않습니다.",
            "이 사용자의 PATH에 위의 위치를 더합니다.",
        ],
    };
    Plan {
        script: script_url(ai),
        files: match ai {
            Ai::Claude => "downloads.claude.ai",
            Ai::Codex => "releases.openai.com(받지 못하면 github.com)",
        },
        into: ai::official_dir(app, ai).map(|dir| dir.display().to_string()).unwrap_or_default(),
        changes: changes.to_vec(),
    }
}

/// 화면이 설정이나 AI 준비를 열 때마다 부른다. 새로 설치된 것도 앱을 다시 켜지 않고 찾는다. 모델은 부르지 않는다.
#[tauri::command(async)]
pub fn installed_ais(app: AppHandle) -> Installed {
    std::thread::scope(|scope| {
        let codex = scope.spawn(|| look(&app, Ai::Codex));
        Installed { claude: look(&app, Ai::Claude), codex: codex.join().unwrap() }
    })
}

fn look(app: &AppHandle, ai: Ai) -> State {
    let place = ai::find_program(&ai::search_dirs(app), ai.program());
    let version = place.as_ref().and_then(|_| version_of(app, ai, LOOK_TIME, 0).ok());
    let old = version.is_some_and(|version| version < confirmed(ai));
    // 낮은 버전에는 로그인을 묻는 명령이 없을 수 있고, 그러면 그 말을 질문으로 받아 모델을 부를 수 있다.
    let status = version.filter(|_| !old).and_then(|_| ai::login_status(app, ai, 0).ok());
    let method = status.as_ref().filter(|_| ai == Ai::Claude).and_then(|status| {
        Some(serde_json::from_str::<Value>(&status.stdout).ok()?["authMethod"].as_str()?.to_string())
    });
    let official = ai::official_dir(app, ai);
    let ours = |place: &PathBuf| place.parent() == official.as_deref();
    let installable = version.is_none() && place.as_ref().is_none_or(ours);
    State {
        login: status.map(|status| status.success),
        method,
        older_than: old.then(|| shown(confirmed(ai))),
        version: version.map(shown),
        plan: installable.then(|| plan(ai, app)),
        place,
    }
}

/// Claude Code가 다음 호출에 API 키를 쓸 것이 확실할 때만 true다.
pub fn claude_has_key(app: &AppHandle) -> bool {
    look(app, Ai::Claude).method.is_some_and(|method| ["api_key", "api_key_helper"].contains(&method.as_str()))
}

fn shown(version: Version) -> String {
    version.map(|part| part.to_string()).join(".")
}

fn version_of(app: &AppHandle, ai: Ai, timeout: Duration, call: u64) -> Result<Version, String> {
    let output = ai::run_cli(app, ai, &["--version"], timeout, call)?;
    let version = read_version(&output.stdout).filter(|_| output.success);
    version.ok_or_else(|| format!("{}가 버전을 알려 주지 않았습니다.", ai.label()))
}

/// 「2.1.355 (Claude Code)」와 「codex-cli 0.179.0」에서 숫자 셋을 읽는다.
fn read_version(text: &str) -> Option<Version> {
    text.split_whitespace().find_map(|word| {
        let numbers = word.split(['-', '+']).next()?.split('.').map(str::parse);
        numbers.collect::<Result<Vec<u32>, _>>().ok()?.try_into().ok()
    })
}

/// 사람이 받을 곳과 설치할 곳을 보고 「받아서 설치」를 눌렀을 때만 부른다.
/// 설치기가 끝났다고 해도, 공식 위치의 실행 파일이 정말 실행될 때만 성공이다.
#[tauri::command(async)]
pub fn install_ai(app: AppHandle, ai: Ai, call: u64, progress: Channel<Step>) -> Result<(), String> {
    let _one = INSTALLING.try_lock().map_err(|_| "다른 설치가 끝난 뒤에 다시 눌러 주세요.")?;
    if look(&app, ai).plan.is_none() {
        return Err(format!("{}가 이미 있어 설치하지 않았습니다.", ai.label()));
    }
    let _ = progress.send(Step::Fetch);
    let script = fetch(script_url(ai))?;
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("setup");
    let file = dir.join(if cfg!(windows) { "install.ps1" } else { "install.sh" });
    fs::create_dir_all(&dir).and_then(|_| fs::write(&file, script)).map_err(|e| format!("설치 파일을 두지 못했습니다. {e}"))?;
    let _ = progress.send(Step::Install);
    let result = run_installer(&app, ai, &file, call);
    let _ = fs::remove_file(&file);
    result?;
    let _ = progress.send(Step::Check);
    check(&app, ai, call)
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    // 옮겨 간 주소도 https일 때만 따라간다.
    let config = ureq::config::Config::builder()
        .tls_config(tls)
        .https_only(true)
        .timeout_global(Some(FETCH_TIME))
        .user_agent("hossam-idea-board")
        .build();
    let failed = |e: ureq::Error| format!("공식 설치 파일을 받지 못했습니다. 인터넷 연결을 확인하고 다시 시도해 주세요. ({e})");
    let mut response = config.new_agent().get(url).call().map_err(failed)?;
    let script = response.body_mut().with_config().limit(MAX_SCRIPT).read_to_vec().map_err(failed)?;
    // 쓸 수 없는 나라나 회사의 망에서는 안내 페이지가 대신 올 수 있다.
    let start = script.trim_ascii_start();
    let is_page = start.is_empty() || start.starts_with(b"<");
    if is_page || !cfg!(windows) && !start.starts_with(b"#!") {
        return Err("설치 파일 대신 다른 페이지가 왔습니다. 이 나라에서 쓸 수 없거나 회사의 망이 막았을 수 있습니다.".into());
    }
    Ok(script)
}

fn run_installer(app: &AppHandle, ai: Ai, file: &Path, call: u64) -> Result<(), String> {
    let mut command = shell(file);
    // 설치할 자리와 버전을 바꾸는 변수가 있으면 화면에 보인 것과 다른 곳에 설치된다.
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_uppercase();
        if ["CODEX_", "CLAUDE_", "XDG_"].iter().any(|head| name.starts_with(head)) {
            command.env_remove(key);
        }
    }
    command.env("CODEX_NON_INTERACTIVE", "1");
    // Codex의 설치기는 설치할 자리가 PATH에 있으면 셸 설정 파일을 고치지 않는다.
    if let Some(dir) = ai::official_dir(app, ai).filter(|_| cfg!(unix)) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::env::split_paths(&path).chain([dir]);
        command.env("PATH", std::env::join_paths(dirs).map_err(|e| e.to_string())?);
    }
    if let Ok(home) = app.path().home_dir() {
        command.current_dir(home);
    }
    let output = ai::run(command, String::new(), INSTALL_TIME, call).map_err(|e| match e {
        RunError::Start(e) => format!("설치 프로그램을 실행하지 못했습니다. {e}"),
        RunError::Timeout => format!("{}분 안에 끝나지 않아 멈췄습니다.", INSTALL_TIME.as_secs() / 60),
        RunError::Stopped => "설치를 그만뒀습니다. 다시 누르면 처음부터 설치합니다.".into(),
    })?;
    if output.success {
        return Ok(());
    }
    let lines = output.stderr.lines().chain(output.stdout.lines().rev()).map(|line| read::visible(line).trim().to_string());
    let mut whys = lines.filter(|line| !line.is_empty() && !line.starts_with("WARNING"));
    let why = whys.next().unwrap_or("까닭을 알 수 없음".into());
    Err(format!("공식 설치기가 끝내지 못했습니다. ({})", ai::tidy(&past::hide_secrets(&why), 300)))
}

#[cfg(unix)]
fn shell(file: &Path) -> Command {
    let mut command = Command::new("/bin/bash");
    command.arg(file);
    command
}

/// 실행 정책은 이 한 번에만 적용되고 컴퓨터의 설정은 바뀌지 않는다.
#[cfg(windows)]
fn shell(file: &Path) -> Command {
    let mut command = powershell();
    command.args(["-ExecutionPolicy", "Bypass", "-File"]).arg(file);
    command
}

#[cfg(windows)]
fn powershell() -> Command {
    let windows = std::env::var_os("SYSTEMROOT").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let mut command = Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    command.args(["-NoProfile", "-NonInteractive"]);
    command
}

fn check(app: &AppHandle, ai: Ai, call: u64) -> Result<(), String> {
    let missing = "설치기는 끝났지만 공식 설치 위치에서 실행 파일을 찾지 못했습니다. 다시 시도해 주세요.";
    let dir = ai::official_dir(app, ai).ok_or(missing)?;
    let program = ai::find_program(&[dir], ai.program()).ok_or(missing)?;
    if ai == Ai::Claude {
        check_claude_signature(&program, call)?;
    }
    version_of(app, ai, FIRST_RUN_TIME, call).map(|_| ()).map_err(|e| format!("설치기는 끝났지만 실행해 보지 못했습니다. {e}"))
}

/// 공식 문서에 서명한 곳이 적혀 있는 것은 Claude Code뿐이다. Codex는 설치기의 해시 확인을 믿는다.
fn check_claude_signature(program: &Path, call: u64) -> Result<(), String> {
    #[cfg(unix)]
    let command = {
        let mut command = Command::new("/usr/bin/codesign");
        let signer = r#"=anchor apple generic and certificate leaf[subject.OU] = "Q6L2SF6YDW""#;
        command.args(["--verify", "-R", signer]).arg(fs::canonicalize(program).map_err(|e| e.to_string())?);
        command
    };
    #[cfg(windows)]
    let command = {
        let mut command = powershell();
        // 경로는 명령의 글에 끼워 넣지 않고 환경 변수로 넘긴다.
        command.args(["-Command", "$s = Get-AuthenticodeSignature -LiteralPath $env:HIB_PROGRAM; if ($s.Status -eq 'Valid' -and $s.SignerCertificate.Subject -match 'Anthropic, PBC') { exit 0 } else { exit 1 }"]);
        command.env("HIB_PROGRAM", program);
        command
    };
    match ai::run(command, String::new(), FIRST_RUN_TIME, call) {
        Ok(output) if output.success => Ok(()),
        Err(RunError::Stopped) => Err("설치를 확인하다 그만뒀습니다.".into()),
        _ => Err("설치된 파일에서 Anthropic의 서명을 확인하지 못했습니다. 쓰기 전에 공식 설치 페이지에서 확인해 주세요.".into()),
    }
}

/// Claude Code의 로그인은 터미널 창을 열어 Claude Code가 직접 하게 한다.
/// 브라우저가 코드를 보여 주면 그 창에 붙여 넣어야 하는데, 앱이 대신 받으면 로그인 정보를 다루게 된다.
#[tauri::command(async)]
pub fn claude_login(app: AppHandle) -> Result<(), String> {
    let program = ai::find_program(&ai::search_dirs(&app), Ai::Claude.program()).ok_or("이 컴퓨터에서 Claude Code를 찾지 못했습니다.")?;
    open_login(&app, &program).map_err(|e| format!("터미널을 열지 못했습니다. 터미널에서 claude auth login을 직접 실행해 주세요. {e}"))
}

#[cfg(unix)]
fn open_login(app: &AppHandle, program: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("setup");
    let file = dir.join("claude-login.command");
    let quoted = program.display().to_string().replace('\'', r"'\''");
    // 앱은 이 변수 없이 부르므로, 있으면 앱이 보지 않는 곳에 로그인된다.
    let script = format!(
        "#!/bin/sh\nunset CLAUDE_CONFIG_DIR\n'{quoted}' auth login\necho\necho '로그인을 마쳤으면 이 창을 닫고 Hossam Idea Board로 돌아가 주세요.'\n"
    );
    fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&file, script))
        .and_then(|_| fs::set_permissions(&file, fs::Permissions::from_mode(0o700)))
        .map_err(|e| e.to_string())?;
    let opened = Command::new("/usr/bin/open").args(["-a", "Terminal"]).arg(&file).status().map_err(|e| e.to_string())?;
    if opened.success() { Ok(()) } else { Err(String::new()) }
}

#[cfg(windows)]
fn open_login(_: &AppHandle, program: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let mut command = Command::new(program);
    command.args(["auth", "login"]).env_remove("CLAUDE_CONFIG_DIR").creation_flags(CREATE_NEW_CONSOLE);
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn open_ai_page(ai: Ai) -> Result<(), String> {
    feedback::browse(match ai {
        Ai::Claude => "https://code.claude.com/docs/ko/setup",
        Ai::Codex => "https://learn.chatgpt.com/docs/codex/cli",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 두_ai의_버전_표기를_읽는다() {
        assert_eq!(read_version("2.1.355 (Claude Code)\n"), Some([2, 1, 355]));
        assert_eq!(read_version("codex-cli 0.180.0-alpha.1"), Some([0, 180, 0]));
        assert_eq!(read_version("command not found"), None);
    }
}
