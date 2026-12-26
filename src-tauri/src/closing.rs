//! 앱을 닫을 때 화면이 쓰던 글을 저장하고, 사라질 것이 있으면 사람에게 묻게 한다.
//!
//! 창의 닫기 단추와 맥의 종료 메뉴(⌘Q)가 이 길로 온다. 화면이 멈춰 답하지 않으면 묻지 않고 닫는다.
//! Dock의 종료와 컴퓨터 끄기는 운영체제가 앱을 바로 끝내 묻지 못한다.

use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

/// 화면이 들었다고 답할 때까지 기다리는 시간. 저장하는 시간은 화면(ui/update.js)이 잰다.
const HEAR: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Closing {
    screen: Mutex<Option<Channel<()>>>,
    /// 닫으려 한 횟수와, 화면이 마지막으로 들은 때의 횟수.
    asked: AtomicU64,
    heard: AtomicU64,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Heard,
    /// 사람에게 묻는다. 창이 접혀 있으면 물음이 보이지 않으므로 편다.
    Ask,
    Close,
}

/// 닫지 않고 화면에 넘겼으면 true다. 화면이 아직 준비되지 않았으면 그대로 닫는다.
pub fn ask(app: &AppHandle) -> bool {
    let closing = app.state::<Closing>();
    let sent = closing.screen.lock().unwrap().as_ref().is_some_and(|screen| screen.send(()).is_ok());
    if sent {
        let (n, app) = (closing.asked.fetch_add(1, Ordering::SeqCst) + 1, app.clone());
        thread::spawn(move || {
            thread::sleep(HEAR);
            if app.state::<Closing>().heard.load(Ordering::SeqCst) < n {
                app.exit(0);
            }
        });
    }
    sent
}

/// 화면이 켜질 때 한 번 부른다.
#[tauri::command]
pub fn watch_close(closing: State<Closing>, screen: Channel<()>) {
    *closing.screen.lock().unwrap() = Some(screen);
}

#[tauri::command]
pub fn answer_close(app: AppHandle, closing: State<Closing>, step: Step) {
    closing.heard.store(closing.asked.load(Ordering::SeqCst), Ordering::SeqCst);
    match step {
        Step::Heard => {}
        Step::Ask => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }
        Step::Close => app.exit(0),
    }
}
