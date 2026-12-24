//! 내보낼 자리를 운영체제의 저장 창에서 고르게 하고, 화면이 만든 파일을 그 자리에만 쓴다.
//!
//! 화면은 경로를 넘기지 않는다. 사람이 고른 자리는 여기에 기억해 두고 한 번만 쓴다. 대화는 그 옆에 따로 쓴다.

use crate::folder;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
pub struct Picked {
    path: Mutex<Option<PathBuf>>,
    /// 방금 쓴 파일. 그 옆에 대화를 한 번 쓴다.
    written: Mutex<Option<PathBuf>>,
}

/// 취소했으면 false다. name에는 확장자가 없다.
#[tauri::command]
pub async fn pick_export(
    window: WebviewWindow,
    picked: State<'_, Picked>,
    name: String,
    kind: String,
) -> Result<bool, String> {
    let dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("내보내기")
        .set_file_name(format!("{name}.{kind}"))
        .add_filter(kind.to_uppercase(), &[&kind]);
    let choice = tauri::async_runtime::spawn_blocking(|| dialog.blocking_save_file())
        .await
        .map_err(|e| e.to_string())?;
    let path = choice.map(|path| path.into_path()).transpose().map_err(|e| e.to_string())?;
    let chosen = path.is_some();
    *picked.path.lock().unwrap() = path;
    *picked.written.lock().unwrap() = None;
    Ok(chosen)
}

/// 쓴 파일의 경로를 돌려준다. 등록한 폴더 안에서는 없던 이름으로만 써서 원본을 덮어쓰지 않는다.
/// 옆에 임시 파일을 만들지 않고 고른 파일에 바로 쓴다. 맥은 바탕 화면 같은 폴더에서 사람이 고른 파일만 묻지 않고 쓰게 한다.
#[tauri::command(async)]
pub fn write_export(app: AppHandle, request: Request<'_>, picked: State<'_, Picked>) -> Result<String, String> {
    let bytes = body(&request)?;
    let path = picked.path.lock().unwrap().take().ok_or("저장할 곳을 고르지 않았습니다.")?;
    let written = if folder::holds(&app, &path)? {
        File::create_new(&path).and_then(|mut file| file.write_all(bytes))
    } else {
        fs::write(&path, bytes)
    };
    written.map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => "등록한 폴더에 이미 있는 파일이라 덮어쓰지 않았습니다. 다른 이름으로 저장해 주세요.".into(),
        _ => format!("{}: {e}", path.display()),
    })?;
    let shown = path.display().to_string();
    *picked.written.lock().unwrap() = Some(path);
    Ok(shown)
}

/// 방금 쓴 파일 옆에 대화를 따로 쓰고 그 경로를 돌려준다. 저장 창은 이 파일을 덮어쓸지 묻지 않으므로 없던 이름으로만 쓴다.
#[tauri::command(async)]
pub fn write_talk(request: Request<'_>, picked: State<'_, Picked>) -> Result<String, String> {
    let bytes = body(&request)?;
    let beside = picked.written.lock().unwrap().take().ok_or("보드를 먼저 저장해야 합니다.")?;
    let (path, mut file) = create_beside(&beside)?;
    if let Err(e) = file.write_all(bytes) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(path.display().to_string())
}

fn body<'a>(request: &'a Request<'_>) -> Result<&'a [u8], String> {
    match request.body() {
        InvokeBody::Raw(bytes) => Ok(bytes),
        _ => Err("파일의 내용을 받지 못했습니다.".into()),
    }
}

/// `여행.html` 옆의 `여행 대화.md`. 있으면 뒤에 번호를 붙인다.
fn create_beside(path: &Path) -> Result<(PathBuf, File), String> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    for n in 1.. {
        let number = if n == 1 { String::new() } else { format!(" {n}") };
        let new = path.with_file_name(format!("{stem} 대화{number}.md"));
        match File::create_new(&new) {
            Ok(file) => return Ok((new, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", new.display())),
        }
    }
    unreachable!()
}
