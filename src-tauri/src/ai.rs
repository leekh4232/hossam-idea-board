//! 이 컴퓨터의 Claude Code나 Codex를 한 번 불러 글을 묶는다. 옵션의 근거는 tools/measure-ai/README.md에 있다.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const PROMPT: &str = include_str!("../../tools/measure-ai/prompt.md");
const SCHEMA: &str = include_str!("../../tools/measure-ai/schema.json");
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Ai {
    #[serde(rename = "Claude Code")]
    Claude,
    Codex,
}

#[derive(Serialize)]
pub struct Installed {
    claude: bool,
    codex: bool,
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

#[tauri::command(async)]
pub fn installed_ais(app: AppHandle) -> Installed {
    let dirs = search_dirs(&app);
    Installed {
        claude: find_program(&dirs, "claude").is_some(),
        codex: find_program(&dirs, "codex").is_some(),
    }
}

/// request는 화면이 만든 {"groups": [...], "new_items": [...]}다. 실패하면 화면에 보일 까닭을 돌려준다.
#[tauri::command]
pub async fn ask_ai(app: AppHandle, ai: Ai, request: Value) -> Result<Answer, String> {
    tauri::async_runtime::spawn_blocking(move || ask(&app, ai, &request))
        .await
        .map_err(|e| e.to_string())?
}

impl Ai {
    fn label(self) -> &'static str {
        match self {
            Ai::Claude => "Claude Code",
            Ai::Codex => "Codex",
        }
    }

    fn program(self) -> &'static str {
        match self {
            Ai::Claude => "claude",
            Ai::Codex => "codex",
        }
    }

    fn login_command(self) -> &'static str {
        match self {
            Ai::Claude => "claude auth login",
            Ai::Codex => "codex login",
        }
    }
}

fn ask(app: &AppHandle, ai: Ai, request: &Value) -> Result<Answer, String> {
    let dirs = search_dirs(app);
    let program = find_program(&dirs, ai.program())
        .ok_or_else(|| format!("이 컴퓨터에서 {}를 찾지 못했습니다.", ai.label()))?;
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    prepare(&mut command, ai, &cache)
        .map_err(|e| format!("AI를 부를 준비를 하지 못했습니다. {e}"))?;
    keep_only_basic_env(&mut command, &dirs);

    let output = run(command, format!("{PROMPT}{request}")).map_err(|e| match e {
        RunError::Start(e) => format!("{}를 실행하지 못했습니다. {e}", ai.label()),
        RunError::Timeout => format!(
            "{}의 답이 {}초 안에 오지 않았습니다.",
            ai.label(),
            TIMEOUT.as_secs()
        ),
    })?;
    let answer = match ai {
        Ai::Claude => read_claude(&output.stdout),
        Ai::Codex => read_codex(&output.stdout),
    };
    match answer {
        Ok(answer) if output.success => Ok(answer),
        Ok(_) => Err(explain(ai, "", &output.stderr)),
        Err(detail) => Err(explain(ai, &detail, &output.stderr)),
    }
}

/// 빈 폴더에서 부르고, 파일 읽기와 명령 실행을 주지 않으며, 전역 지침과 훅이 끼어들지 않게 한다.
fn prepare(command: &mut Command, ai: Ai, cache: &Path) -> std::io::Result<()> {
    let empty_dir = cache.join("empty");
    fs::create_dir_all(&empty_dir)?;
    command.current_dir(empty_dir);
    match ai {
        Ai::Claude => {
            let schema: Value = serde_json::from_str(SCHEMA)?;
            command
                .args(["-p", "--model", "claude-haiku-5-5", "--effort", "low"])
                .args(["--safe-mode", "--strict-mcp-config", "--disable-slash-commands"])
                .args(["--tools", ""])
                .args(["--system-prompt", "너는 짧은 글을 주제별로 묶는 분류기다."])
                .args(["--no-session-persistence", "--output-format", "json"])
                .arg("--json-schema")
                .arg(schema.to_string())
                .env("CLAUDE_CODE_MAX_RETRIES", "0")
                .env("MAX_STRUCTURED_OUTPUT_RETRIES", "1");
        }
        Ai::Codex => {
            let schema_file = cache.join("schema.json");
            fs::write(&schema_file, SCHEMA)?;
            command.args(["exec", "--model", "gpt-6-luna"]);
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

/// API 키 변수가 있으면 구독 대신 요금이 청구되므로 기본 변수만 남긴다.
fn keep_only_basic_env(command: &mut Command, dirs: &[PathBuf]) {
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

/// Finder에서 켠 앱은 PATH가 짧아, 두 CLI가 흔히 설치되는 폴더를 더한다.
fn search_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Ok(home) = app.path().home_dir() {
        for sub in [".local/bin", ".claude/local", ".npm-global/bin", ".volta/bin", ".bun/bin"] {
            dirs.push(home.join(sub));
        }
        #[cfg(windows)]
        dirs.push(home.join("AppData/Roaming/npm"));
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

fn find_program(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    #[cfg(unix)]
    let files = [name.to_string()];
    #[cfg(windows)]
    let files = [format!("{name}.exe"), format!("{name}.cmd")];
    dirs.iter()
        .flat_map(|dir| files.iter().map(move |file| dir.join(file)))
        .find(|path| path.is_file())
}

struct Output {
    success: bool,
    stdout: String,
    stderr: String,
}

enum RunError {
    Start(std::io::Error),
    Timeout,
}

fn run(mut command: Command, input: String) -> Result<Output, RunError> {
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

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(RunError::Start)? {
            break status;
        }
        if started.elapsed() > TIMEOUT {
            kill_tree(&mut child);
            return Err(RunError::Timeout);
        }
        thread::sleep(Duration::from_millis(50));
    };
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
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// CLI가 띄운 하위 프로세스까지 끝낸다.
fn kill_tree(child: &mut Child) {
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
fn read_claude(stdout: &str) -> Result<Answer, String> {
    let result: Value = serde_json::from_str(stdout).map_err(|_| stdout.to_string())?;
    let detail = || result["result"].as_str().or(result["subtype"].as_str()).unwrap_or_default();
    if result["is_error"] == true {
        return Err(detail().to_string());
    }
    Answer::deserialize(&result["structured_output"]).map_err(|_| detail().to_string())
}

fn read_codex(stdout: &str) -> Result<Answer, String> {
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
fn explain(ai: Ai, detail: &str, stderr: &str) -> String {
    let lower = format!("{detail}\n{stderr}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let label = ai.label();
    if has(&["not logged in", "please run /login", "codex login", "401", "unauthorized", "authentication"]) {
        format!("{label}에 로그인되어 있지 않습니다. 터미널에서 {}을 실행해 주세요.", ai.login_command())
    } else if has(&["usage limit", "rate limit", "hit your limit", "limit reached", "429"]) {
        format!("{label}의 사용 한도에 도달했습니다.")
    } else {
        let filled = |line: &&str| !line.trim().is_empty();
        let line = detail.lines().find(filled).or(stderr.lines().rfind(filled));
        let short: String = line.unwrap_or("까닭을 알 수 없음").trim().chars().take(160).collect();
        format!("{label}가 정해진 답을 주지 않았습니다. ({short})")
    }
}
