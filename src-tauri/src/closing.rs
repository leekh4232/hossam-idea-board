//! 앱을 닫을 때 화면이 쓰던 글을 저장하고, 사라질 것이 있으면 사람에게 묻게 한다.
//!
//! 창의 닫기 단추, 맥의 종료(⌘Q, Dock), 두 운영체제의 로그아웃과 컴퓨터 끄기가 이 길로 온다.
//! 화면이 멈춰 답하지 않으면 묻지 않고 닫는다.

use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    /// 운영체제가 끝내도 되는지의 답을 기다리고 있으면 true다.
    held: AtomicBool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Heard,
    /// 사람에게 묻는다. 창이 접혀 있으면 물음이 보이지 않으므로 편다.
    Ask,
    Stay,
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
                close(&app);
            }
        });
    }
    sent
}

/// 운영체제가 끝내려 할 때 부른다. 화면에 넘겼으면 true이고, 사람이 고르거나 저장이 끝나면 system::reply로 답한다.
fn hold(app: &AppHandle) -> bool {
    let sent = ask(app);
    app.state::<Closing>().held.store(sent, Ordering::SeqCst);
    sent
}

fn close(app: &AppHandle) {
    if !answer_system(app, true) {
        app.exit(0);
    }
}

/// 운영체제가 기다리고 있으면 답한다. 답한 것으로 앱이 끝나면 true다.
fn answer_system(app: &AppHandle, end: bool) -> bool {
    app.state::<Closing>().held.swap(false, Ordering::SeqCst) && system::reply(app, end)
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
        Step::Stay => {
            answer_system(&app, false);
        }
        Step::Close => close(&app),
    }
}

/// 앱을 켤 때 한 번 부른다.
pub fn watch_system(app: &AppHandle) -> Result<(), String> {
    system::watch(app)
}

/// Dock의 종료, 로그아웃, 컴퓨터 끄기는 앱 대리자에게 끝내도 되는지 묻는다. tao의 대리자에는 그 답이 없어 바로 끝나므로 더한다.
#[cfg(target_os = "macos")]
mod system {
    use super::hold;
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{ffi, sel, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
    use std::sync::OnceLock;
    use tauri::AppHandle;

    static APP: OnceLock<AppHandle> = OnceLock::new();

    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> NSApplicationTerminateReply {
        if APP.get().is_some_and(hold) { NSApplicationTerminateReply::TerminateLater } else { NSApplicationTerminateReply::TerminateNow }
    }

    pub fn watch(app: &AppHandle) -> Result<(), String> {
        let main = MainThreadMarker::new().ok_or("주 스레드가 아닙니다.")?;
        let delegate = NSApplication::sharedApplication(main).delegate().ok_or("앱 대리자가 없습니다.")?;
        let class = AsRef::<AnyObject>::as_ref(&*delegate).class();
        let _ = APP.set(app.clone());
        // SAFETY: 이름과 모양("Q@:@")이 applicationShouldTerminate:와 같다. 이미 있으면 바꾸지 않고 false를 준다.
        let added = unsafe {
            let run: Imp = std::mem::transmute(should_terminate as extern "C-unwind" fn(_, _, _) -> _);
            ffi::class_addMethod(std::ptr::from_ref(class).cast_mut(), sel!(applicationShouldTerminate:), run, c"Q@:@".as_ptr())
        };
        added.as_bool().then_some(()).ok_or("종료를 묻는 자리를 더하지 못했습니다.".into())
    }

    /// 끝내라고 답하면 운영체제가 앱을 끝낸다.
    pub fn reply(app: &AppHandle, end: bool) -> bool {
        let sent = app.run_on_main_thread(move || {
            if let Some(main) = MainThreadMarker::new() {
                NSApplication::sharedApplication(main).replyToApplicationShouldTerminate(end);
            }
        });
        end && sent.is_ok()
    }
}

/// 로그오프와 컴퓨터 끄기는 창마다 끝내도 되는지 묻는다. 그 자리에서 답해야 하므로 막아 두고, 저장이 끝나 앱이 닫히면 이어서 꺼진다.
#[cfg(windows)]
mod system {
    use super::hold;
    use tauri::{AppHandle, Manager};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::WM_QUERYENDSESSION;
    use windows_sys::w;

    unsafe extern "system" fn on_message(window: HWND, message: u32, wide: WPARAM, long: LPARAM, _: usize, app: usize) -> LRESULT {
        // SAFETY: watch가 넘긴 뒤로 버리지 않는 AppHandle이다.
        if message == WM_QUERYENDSESSION && hold(unsafe { &*(app as *const AppHandle) }) {
            unsafe { ShutdownBlockReasonCreate(window, w!("쓰던 글을 저장하고 있습니다")) };
            return 0;
        }
        unsafe { DefSubclassProc(window, message, wide, long) }
    }

    fn main_window(app: &AppHandle) -> Option<HWND> {
        Some(app.get_webview_window("main")?.hwnd().ok()?.0)
    }

    pub fn watch(app: &AppHandle) -> Result<(), String> {
        let window = main_window(app).ok_or("창이 없습니다.")?;
        let app: &'static AppHandle = Box::leak(Box::new(app.clone()));
        // SAFETY: 창을 만든 주 스레드에서 부른다.
        let set = unsafe { SetWindowSubclass(window, Some(on_message), 1, std::ptr::from_ref(app) as usize) };
        (set != 0).then_some(()).ok_or("종료를 묻는 자리를 더하지 못했습니다.".into())
    }

    /// 앱이 스스로 끝나야 운영체제가 이어 가므로 언제나 false다. 계속 쓰면 막아 둔 것을 푼다.
    pub fn reply(app: &AppHandle, end: bool) -> bool {
        let handle = app.clone();
        if !end {
            // 막아 둔 것은 창을 만든 스레드에서만 풀 수 있다.
            let _ = app.run_on_main_thread(move || {
                if let Some(window) = main_window(&handle) {
                    unsafe { ShutdownBlockReasonDestroy(window) };
                }
            });
        }
        false
    }
}
