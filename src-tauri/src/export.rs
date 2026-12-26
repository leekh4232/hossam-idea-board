//! 내보낼 자리를 운영체제의 저장 창에서 고르게 하고, 화면이 만든 파일을 그 자리에만 쓴다.
//!
//! 화면은 경로를 넘기지 않는다. 사람이 고른 자리는 여기에 기억해 두고 한 번만 쓴다. 대화는 그 옆에 따로 쓴다.

use crate::folder;
use crate::source;
use crate::store;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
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
/// 그래서 있던 파일은 쓰는 동안 앱의 자리에 사본을 두고, 쓰지 못하면 되돌린다.
#[tauri::command(async)]
pub fn write_export(app: AppHandle, request: Request<'_>, picked: State<'_, Picked>) -> Result<String, String> {
    let bytes = body(&request)?;
    let path = picked.path.lock().unwrap().take().ok_or("저장할 곳을 고르지 않았습니다.")?;
    let fill = |file: &mut File| file.write_all(bytes);
    if !path.exists() {
        File::create_new(&path).and_then(|file| fill_new(&path, file, fill)).map_err(|e| format!("{}: {e}", path.display()))?;
    } else if folder::holds(&app, &path)? {
        return Err("등록한 폴더에 이미 있는 파일이라 덮어쓰지 않았습니다. 다른 이름으로 저장해 주세요.".into());
    } else {
        overwrite(&path, &store::data_file(&app, OLD)?, fill)?;
    }
    let shown = path.display().to_string();
    *picked.written.lock().unwrap() = Some(path);
    Ok(shown)
}

/// 방금 쓴 파일 옆에 대화를 따로 쓰고 그 경로를 돌려준다. 저장 창은 이 파일을 덮어쓸지 묻지 않으므로 없던 이름으로만 쓴다.
#[tauri::command(async)]
pub fn write_talk(request: Request<'_>, picked: State<'_, Picked>) -> Result<String, String> {
    let bytes = body(&request)?;
    let beside = picked.written.lock().unwrap().take().ok_or("보드를 먼저 저장해야 합니다.")?;
    let (path, file) = create_beside(&beside)?;
    fill_new(&path, file, |file| file.write_all(bytes)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// 새로 만든 파일에 쓴다. 다 쓰지 못하면 쓰다 만 파일을 남기지 않는다.
fn fill_new(path: &Path, mut file: File, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let filled = fill(&mut file);
    drop(file);
    filled.inspect_err(|_| drop(fs::remove_file(path)))
}

/// 덮어쓰는 동안 있던 파일의 사본을 두는 자리.
const OLD: &str = "before-export";
/// 되돌리지 못했거나 쓰다가 꺼져 남은 사본의 폴더에 붙인다. 한 번만 알리게 한다.
const KEPT: &str = "kept";

/// 있던 파일에 덮어쓴다. 다 쓰지 못하면 있던 내용으로 되돌리고, 그것도 안 되면 사본의 자리를 알린다.
fn overwrite(path: &Path, old: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>) -> Result<(), String> {
    let problem = |e: io::Error| format!("{}: {e}", path.display());
    // 쓸 수 없는 파일이면 아무것도 바꾸기 전에 여기에서 끝난다.
    let mut file = File::options().write(true).open(path).map_err(problem)?;
    let dir = old.join(source::now_millis().to_string());
    let copy = dir.join(path.file_name().unwrap_or_default());
    if let Err(e) = fs::create_dir_all(&dir).and_then(|_| fs::copy(path, &copy)) {
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("있던 파일을 보존하지 못해 덮어쓰지 않았습니다. {}", problem(e)));
    }
    let written = file.set_len(0).and_then(|_| fill(&mut file));
    if let Err(e) = written {
        let back = file.set_len(0).and_then(|_| file.rewind()).and_then(|_| io::copy(&mut File::open(&copy)?, &mut file));
        if back.is_err() {
            let copy = set_aside(&dir).unwrap_or(copy);
            return Err(format!("{} 있던 내용으로 되돌리지도 못했습니다. 있던 파일의 사본을 여기에 두었습니다. {}", problem(e), copy.display()));
        }
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("있던 파일은 그대로 두었습니다. {}", problem(e)));
    }
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// 남은 사본의 폴더 이름을 바꾸고 사본의 자리를 준다.
fn set_aside(dir: &Path) -> Option<PathBuf> {
    let kept = dir.with_extension(KEPT);
    fs::rename(dir, &kept).ok()?;
    fs::read_dir(kept).ok()?.flatten().next().map(|entry| entry.path())
}

/// 지난번에 덮어쓰다가 꺼져 남은 사본을 알릴 말. 지금 쓰는 중인 것을 건드리지 않게 켠 뒤 한 번만 본다.
pub fn left_over(app: &AppHandle) -> Vec<String> {
    static LOOKED: Once = Once::new();
    let mut left = Vec::new();
    LOOKED.call_once(|| left = store::data_file(app, OLD).map(|old| left_in(&old)).unwrap_or_default());
    left
}

fn left_in(old: &Path) -> Vec<String> {
    let dirs = fs::read_dir(old).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|dir| dir.extension().is_none());
    dirs.filter_map(|dir| set_aside(&dir))
        .map(|copy| format!("파일에 덮어써 내보내다가 앱이 꺼졌습니다. 그 파일이 깨졌으면 덮어쓰기 전의 사본을 쓰고, 필요 없으면 지워 주세요. {}", copy.display()))
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn full(file: &mut File) -> io::Result<()> {
        file.write_all(b"half")?;
        Err(ErrorKind::StorageFull.into())
    }

    #[test]
    fn a_failed_export_leaves_the_old_file_as_it_was() {
        let base = std::env::temp_dir().join(format!("hossam-export-{}", std::process::id()));
        let (path, old) = (base.join("여행.md"), base.join(OLD));
        fs::create_dir_all(&base).unwrap();
        let left = || fs::read_dir(&old).unwrap().count();
        fs::write(&path, "있던 내용").unwrap();
        let failed = overwrite(&path, &old, full).unwrap_err();
        assert!(failed.starts_with("있던 파일은 그대로"), "{failed}");
        assert_eq!((fs::read_to_string(&path).unwrap().as_str(), left()), ("있던 내용", 0));
        overwrite(&path, &old, |file| file.write_all(b"new")).unwrap();
        assert_eq!((fs::read_to_string(&path).unwrap().as_str(), left()), ("new", 0));
        // 되돌리지도 못하면 사본의 자리를 알린다.
        let failed = overwrite(&path, &old, |file| {
            full(file).inspect_err(|_| *file = File::open(&path).unwrap())
        });
        let copy = failed.unwrap_err().rsplit_once("두었습니다. ").unwrap().1.to_string();
        assert_eq!(fs::read_to_string(copy).unwrap(), "new");
        // 쓰다가 꺼져 남은 사본은 한 번만 알린다.
        fs::create_dir_all(old.join("1")).unwrap();
        fs::write(old.join("1").join("여행.md"), "꺼지기 전").unwrap();
        let told = left_in(&old);
        assert_eq!((told.len(), left_in(&old).len()), (1, 0));
        assert_eq!(fs::read_to_string(told[0].rsplit_once("주세요. ").unwrap().1).unwrap(), "꺼지기 전");
        // 새 파일은 쓰다 만 것을 남기지 않는다.
        let new = base.join("새 파일.md");
        assert!(fill_new(&new, File::create_new(&new).unwrap(), full).is_err() && !new.exists());
        // 쓸 수 없는 파일은 건드리지 않는다.
        let mut locked = fs::metadata(&path).unwrap().permissions();
        locked.set_readonly(true);
        fs::write(&path, "잠긴 내용").unwrap();
        fs::set_permissions(&path, locked.clone()).unwrap();
        assert!(overwrite(&path, &old, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "잠긴 내용");
        #[allow(clippy::permissions_set_readonly_false)]
        locked.set_readonly(false);
        fs::set_permissions(&path, locked).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }
}
