//! 새 버전의 확인, 내려받기, 설치. Tauri 공식 updater를 앱의 명령으로만 부르고, 화면에는 updater의 권한을 열지 않는다.
//!
//! 저절로 하는 것은 확인뿐이다. 내려받기와 설치는 사람이 누를 때만 화면(ui/update.js)이 부른다.
//! 쓰던 글을 다 저장했는지는 화면만 알 수 있으므로, 화면이 확인한 뒤에 install_update를 부른다.

use crate::{ai, feedback, readable};
use serde::Serialize;
use std::io::ErrorKind;
use std::sync::Mutex;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

const PAGE: &str = "https://github.com/leekh4232/hossam-idea-board/releases/latest";
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// 내려받는 전체 시간은 재지 않고, 이만큼 아무것도 오지 않으면 끊긴 것으로 본다.
const STALLED: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Found {
    update: Mutex<Option<Update>>,
    /// 내려받아 서명까지 확인한 것. 설치에 실패해도 남겨, 다시 내려받지 않고 시도한다.
    ready: Mutex<Option<(Update, Vec<u8>)>>,
}

#[derive(Serialize)]
pub struct Checked {
    current: String,
    update: Option<News>,
}

#[derive(Serialize)]
pub struct News {
    version: String,
    notes: String,
}

#[derive(Clone, Serialize)]
pub struct Progress {
    got: u64,
    total: Option<u64>,
}

#[tauri::command]
pub async fn check_update(app: AppHandle, found: State<'_, Found>) -> Result<Checked, String> {
    let update = look(&app).await.map_err(|e| format!("새 버전을 확인하지 못했습니다. 인터넷 연결을 확인하고 다시 시도해 주세요. ({e})"))?;
    let news = update.as_ref().map(|update| News { version: update.version.clone(), notes: update.body.clone().unwrap_or_default() });
    *found.update.lock().unwrap() = update;
    Ok(Checked { current: app.package_info().version.to_string(), update: news })
}

async fn look(app: &AppHandle) -> Result<Option<Update>, Error> {
    let closing = app.clone();
    app.updater_builder()
        .timeout(CHECK_TIMEOUT)
        .configure_client(|client| client.connect_timeout(CHECK_TIMEOUT).read_timeout(STALLED))
        // 윈도우에서는 설치기를 띄우면 앱이 바로 끝나 RunEvent::Exit가 오지 않는다. 그때 할 일을 여기에서 한다.
        // updater의 기본 처리(cleanup_before_exit)는 창을 숨겨, 설치기를 띄우지 못하면 창이 사라진 채로 남으므로 쓰지 않는다.
        .on_before_exit(move || {
            readable::flush(&closing);
            ai::stop_all();
        })
        .build()?
        .check()
        .await
}

#[tauri::command]
pub async fn download_update(found: State<'_, Found>, progress: Channel<Progress>) -> Result<(), String> {
    let update = found.update.lock().unwrap().clone().ok_or("내려받을 새 버전이 없습니다. 업데이트를 다시 확인해 주세요.")?;
    let mut got = 0;
    let on_chunk = |size: usize, total| {
        got += size as u64;
        let _ = progress.send(Progress { got, total });
    };
    let bytes = update.download(on_chunk, || {}).await.map_err(|e| match e {
        Error::Reqwest(_) | Error::Network(_) => format!("새 버전을 내려받지 못했습니다. 인터넷 연결을 확인하고 다시 시도해 주세요. ({e})"),
        _ => format!("받은 파일의 서명을 확인하지 못해 버렸습니다. ({e})"),
    })?;
    *found.ready.lock().unwrap() = Some((update, bytes));
    Ok(())
}

/// 성공하면 새 버전으로 다시 시작한다. 윈도우에서는 성공하면 돌아오지 않는다.
#[tauri::command(async)]
pub fn install_update(app: AppHandle, found: State<Found>) -> Result<(), String> {
    let ready = found.ready.lock().unwrap();
    let (update, bytes) = ready.as_ref().ok_or("내려받은 새 버전이 없습니다. 다시 내려받아 주세요.")?;
    update.install(bytes).map_err(|e| {
        ai::resume();
        why_not_installed(e)
    })?;
    app.request_restart();
    Ok(())
}

fn why_not_installed(e: Error) -> String {
    match &e {
        Error::PreviousAppNotRestored(path) => {
            format!("설치하지 못했고 지금 버전도 제자리에 되돌리지 못했습니다. 앱을 끄기 전에 「내려받기 페이지」에서 새로 받아 설치해 주세요. 지금 버전은 여기에 있습니다. {}", path.display())
        }
        Error::Io(io) if io.kind() == ErrorKind::ReadOnlyFilesystem => {
            "앱이 읽기만 되는 곳에 있어 설치하지 못했습니다. dmg 안이나 내려받은 자리에서 바로 켰다면 앱을 끄고 「응용 프로그램」 폴더로 옮긴 뒤 다시 켜 주세요. 지금 버전은 그대로입니다.".into()
        }
        Error::Io(io) if io.kind() == ErrorKind::PermissionDenied => {
            format!("앱이 있는 폴더에 쓸 권한을 얻지 못해 설치하지 못했습니다. 지금 버전은 그대로입니다. ({e})")
        }
        _ => format!("설치하지 못했습니다. 지금 버전은 그대로입니다. ({e})"),
    }
}

#[tauri::command(async)]
pub fn open_update_page() -> Result<(), String> {
    feedback::browse(PAGE)
}
