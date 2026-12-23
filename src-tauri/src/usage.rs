//! 하단 상태표시줄에 보일 계정 사용량. 모델을 부르지 않고, 얻지 못한 값은 추정하지 않는다. 근거는 DESIGN.md의 「상태표시줄」에 있다.

use crate::ai::{self, Ai};
use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const TIMEOUT: Duration = Duration::from_secs(10);
/// 새로 조회하면 앞의 조회를 그만두게 하는 번호.
static LOOKUP: AtomicUsize = AtomicUsize::new(0);
/// Claude Code의 마지막 답에 든 한도. 답마다 통째로 바꿔, 계정이 바뀌어도 앞 계정의 값과 섞이지 않는다.
static CLAUDE: Mutex<Option<Result<Usage, String>>> = Mutex::new(None);

#[derive(Clone, Serialize)]
pub struct Usage {
    /// 값을 받은 때(밀리초).
    at: u64,
    windows: Vec<Window>,
}

/// 한도의 집계 기간 하나. 받지 못한 값은 비워 둔다.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Window {
    name: String,
    used_percent: Option<u64>,
    /// 다시 차는 때(초).
    resets_at: Option<u64>,
    state: Option<&'static str>,
}

/// 실패하면 화면에 보일 까닭을 준다.
#[tauri::command]
pub async fn read_usage(app: AppHandle, ai: Ai) -> Result<Usage, String> {
    match ai {
        Ai::Claude => {
            let last = CLAUDE.lock().unwrap().clone();
            last.unwrap_or_else(|| Err("Claude Code는 앱을 켠 뒤 AI를 한 번 불러야 알 수 있음".into()))
        }
        Ai::Codex => tauri::async_runtime::spawn_blocking(move || ask_codex(&app))
            .await
            .map_err(|e| e.to_string())?,
    }
}

fn received(windows: Vec<Window>) -> Usage {
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    Usage { at, windows }
}

/// 앱이 어차피 부른 Claude Code의 출력에서 한도만 읽어 둔다.
pub fn note_claude(stdout: &str) {
    let windows = claude_windows(stdout);
    let last = if windows.is_empty() {
        Err("Claude Code의 마지막 답에 한도 정보가 없음".into())
    } else {
        Ok(received(windows))
    };
    *CLAUDE.lock().unwrap() = Some(last);
}

fn claude_windows(stdout: &str) -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    for event in stdout.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        if event["type"] != "rate_limit_event" {
            continue;
        }
        let info = &event["rate_limit_info"];
        let name = match info["rateLimitType"].as_str() {
            Some("five_hour") => "5시간",
            Some("seven_day") => "주간",
            Some("seven_day_opus") => "주간(Opus)",
            Some("seven_day_sonnet") => "주간(Sonnet)",
            Some("overage") => "추가 사용",
            _ => "기간을 알 수 없는 한도",
        };
        // 0에서 1 사이의 비율로 온다. 벗어난 값은 뜻을 알 수 없어 쓰지 않는다.
        let used = info["utilization"].as_f64().filter(|used| (0.0..=1.0).contains(used));
        windows.retain(|window| window.name != name);
        windows.push(Window {
            name: name.into(),
            used_percent: used.map(|used| (used * 100.0).round() as u64),
            resets_at: info["resetsAt"].as_u64(),
            state: match info["status"].as_str() {
                Some("allowed") => Some("한도 안"),
                Some("allowed_warning") => Some("한도에 가까움"),
                Some("rejected") => Some("한도에 도달함"),
                _ => None,
            },
        });
    }
    windows
}

/// app-server를 잠깐 띄워 계정의 한도만 묻는다. 대화를 만들지 않으므로 모델을 부르지 않는다.
fn ask_codex(app: &AppHandle) -> Result<Usage, String> {
    let mine = LOOKUP.fetch_add(1, Ordering::SeqCst) + 1;
    let dirs = ai::search_dirs(app);
    let program = ai::find_program(&dirs, "codex").ok_or("이 컴퓨터에서 Codex를 찾지 못함")?;
    let empty_dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("empty");
    fs::create_dir_all(&empty_dir).map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    command
        .current_dir(empty_dir)
        .arg("app-server")
        // 사용자 설정에 다른 제공자가 있어도, 대화를 부를 때와 같은 로그인의 한도를 읽는다.
        .args(["-c", "model_provider=openai"])
        .args(["--disable", "hooks", "--disable", "plugins", "--disable", "apps"])
        .env("CODEX_EXEC_SERVER_URL", "none")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ai::keep_only_basic_env(&mut command, &dirs);
    ai::detach(&mut command);

    let _running = ai::Running::start();
    if ai::stopping() {
        return Err("앱을 끄는 중".into());
    }
    let mut child = command.spawn().map_err(|e| format!("Codex를 실행하지 못함. {e}"))?;
    let (sender, lines) = mpsc::channel();
    let stdout = child.stdout.take();
    thread::spawn(move || {
        for line in stdout.into_iter().flat_map(|out| BufReader::new(out).lines()).map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let answer = child.stdin.take().ok_or_else(|| "Codex에 묻지 못함".to_string());
    let answer = answer.and_then(|stdin| talk_to_codex(stdin, &lines, mine));
    ai::kill_tree(&mut child);
    answer.map(received)
}

fn talk_to_codex(mut stdin: ChildStdin, lines: &Receiver<String>, mine: usize) -> Result<Vec<Window>, String> {
    let mut send = |message: Value| writeln!(stdin, "{message}").map_err(|e| format!("Codex에 묻지 못함. {e}"));
    let client = json!({ "name": "usage_status_bar", "version": env!("CARGO_PKG_VERSION") });
    send(json!({ "id": 1, "method": "initialize", "params": { "clientInfo": client } }))?;
    let started = Instant::now();
    loop {
        if ai::stopping() || LOOKUP.load(Ordering::SeqCst) != mine {
            return Err("조회를 그만둠".into());
        }
        if started.elapsed() > TIMEOUT {
            return Err(format!("Codex가 {}초 안에 답하지 않음", TIMEOUT.as_secs()));
        }
        let line = match lines.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err("Codex가 답하지 않고 끝남".into()),
        };
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        // method가 있으면 답이 아니라 서버의 알림이나 요청이다.
        if !message["method"].is_null() {
            continue;
        }
        if message["id"] == 1 && message["error"].is_null() {
            send(json!({ "method": "initialized" }))?;
            let params = json!({ "excludeResetCreditDetails": true });
            send(json!({ "id": 2, "method": "account/rateLimits/read", "params": params }))?;
        } else if message["id"] == 1 || message["id"] == 2 {
            return codex_windows(&message);
        }
    }
}

/// 오류의 원문에는 계정 정보가 들 수 있어 화면에 옮기지 않는다.
fn codex_windows(message: &Value) -> Result<Vec<Window>, String> {
    if let Some(error) = message["error"].as_object() {
        let text = error.get("message").and_then(Value::as_str).unwrap_or_default();
        return Err(if text.contains("codex account authentication required") {
            "Codex에 로그인되어 있지 않음"
        } else if text.contains("chatgpt authentication required") {
            "ChatGPT 계정으로 로그인한 Codex에서만 알 수 있음"
        } else {
            "Codex가 한도 정보를 주지 않음"
        }
        .into());
    }
    let result = &message["result"];
    let main = &result["rateLimits"];
    let main_id = main["limitId"].as_str().unwrap_or("codex");
    let mut windows = bucket_windows(main, "");
    for (id, bucket) in result["rateLimitsByLimitId"].as_object().into_iter().flatten() {
        if id != main_id {
            windows.extend(bucket_windows(bucket, bucket["limitName"].as_str().unwrap_or(id)));
        }
    }
    if windows.is_empty() {
        return Err("Codex의 답에 기간별 한도가 없음".into());
    }
    Ok(windows)
}

fn bucket_windows(bucket: &Value, label: &str) -> Vec<Window> {
    let windows = [&bucket["primary"], &bucket["secondary"]].into_iter().filter(|window| window.is_object());
    windows
        .map(|window| Window {
            name: format!("{label} {}", span(window["windowDurationMins"].as_u64())).trim().into(),
            used_percent: window["usedPercent"].as_u64(),
            resets_at: window["resetsAt"].as_u64(),
            state: None,
        })
        .collect()
}

fn span(minutes: Option<u64>) -> String {
    match minutes {
        None | Some(0) => "기간을 알 수 없는 한도".into(),
        Some(10080) => "주간".into(),
        Some(m) if m % 1440 == 0 => format!("{}일", m / 1440),
        Some(m) if m % 60 == 0 => format!("{}시간", m / 60),
        Some(m) => format!("{m}분"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(name: &str, used_percent: Option<u64>, resets_at: Option<u64>, state: Option<&'static str>) -> Window {
        Window { name: name.into(), used_percent, resets_at, state }
    }

    #[test]
    fn claude_의_답에서_받은_값만_읽는다() {
        let stdout = r#"{"type":"system","subtype":"init"}
{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":100,"rateLimitType":"five_hour"}}
{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":200,"rateLimitType":"seven_day","utilization":0.82}}
{"type":"result","is_error":false}"#;
        let expected = [
            window("5시간", None, Some(100), Some("한도 안")),
            window("주간", Some(82), Some(200), Some("한도에 가까움")),
        ];
        assert_eq!(claude_windows(stdout), expected);
        assert!(claude_windows(r#"{"type":"result"}"#).is_empty());
    }

    #[test]
    fn codex_의_답을_읽고_없는_값을_채우지_않는다() {
        let main = json!({ "limitId": "codex", "primary": { "usedPercent": 25, "windowDurationMins": 300, "resetsAt": 100 }, "secondary": null });
        let other = json!({ "limitName": "작은 모델", "primary": { "usedPercent": 4, "windowDurationMins": 10080, "resetsAt": null } });
        let answer = json!({ "id": 2, "result": { "rateLimits": main, "rateLimitsByLimitId": { "codex": main, "other": other } } });
        let expected = vec![window("5시간", Some(25), Some(100), None), window("작은 모델 주간", Some(4), None, None)];
        assert_eq!(codex_windows(&answer), Ok(expected));
        assert!(codex_windows(&json!({ "id": 2, "result": { "rateLimits": {} } })).is_err());
        let refused = codex_windows(&json!({ "id": 2, "error": { "message": "failed for someone@example.com" } }));
        assert_eq!(refused, Err("Codex가 한도 정보를 주지 않음".into()));
    }
}
