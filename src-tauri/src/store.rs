//! 보드와 설정을 앱 데이터 폴더의 JSON으로 저장한다.

use crate::ai::Ai;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const BOARD: &str = "board.json";
const SETTINGS: &str = "settings.json";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum NamedBy {
    Ai,
    Human,
}

#[derive(Serialize, Deserialize)]
struct Note {
    x: f64,
    y: f64,
}

#[derive(Serialize, Deserialize)]
struct MapPlace {
    side: i8,
}

#[derive(Serialize, Deserialize)]
struct Item {
    id: String,
    text: String,
    pinned: bool,
}

#[derive(Serialize, Deserialize)]
struct PendingItem {
    id: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
struct Group {
    id: String,
    name: String,
    named_by: NamedBy,
    color: u8,
    note: Note,
    map: MapPlace,
    items: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
pub struct Board {
    title: String,
    skin: String,
    groups: Vec<Group>,
    pending: Vec<PendingItem>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum When {
    Auto,
    Button,
    Each,
}

#[derive(Serialize, Deserialize)]
pub struct Settings {
    when: When,
    ai: Ai,
}

#[derive(Serialize)]
pub struct Loaded<T> {
    data: Option<T>,
    /// 읽을 수 없어 따로 보존한 파일의 경로.
    kept: Option<String>,
}

#[tauri::command(async)]
pub fn load_board(app: AppHandle) -> Result<Loaded<Board>, String> {
    load(&app, BOARD)
}

#[tauri::command(async)]
pub fn save_board(app: AppHandle, board: Board) -> Result<(), String> {
    save(&app, BOARD, &board)
}

#[tauri::command(async)]
pub fn load_settings(app: AppHandle) -> Result<Loaded<Settings>, String> {
    load(&app, SETTINGS)
}

#[tauri::command(async)]
pub fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    save(&app, SETTINGS, &settings)
}

fn data_file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(dir.join(name))
}

/// 오류를 돌려주면 원본이 제자리에 있다는 뜻이므로, 부른 쪽은 그 파일에 저장하면 안 된다.
fn load<T: DeserializeOwned>(app: &AppHandle, name: &str) -> Result<Loaded<T>, String> {
    let path = data_file(app, name)?;
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(Loaded { data: None, kept: None })
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    match serde_json::from_slice(&bytes) {
        Ok(data) => Ok(Loaded { data: Some(data), kept: None }),
        Err(_) => {
            let kept = keep_aside(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(Loaded { data: None, kept: Some(kept.display().to_string()) })
        }
    }
}

fn keep_aside(path: &Path) -> std::io::Result<PathBuf> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let kept = path.with_extension(format!("unreadable-{millis}.json"));
    fs::rename(path, &kept)?;
    Ok(kept)
}

/// 임시 파일에 다 쓴 뒤 바꿔치기해, 쓰다가 꺼져도 이전 파일이 온전히 남는다.
fn save(app: &AppHandle, name: &str, data: &impl Serialize) -> Result<(), String> {
    let path = data_file(app, name)?;
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("json.tmp");
        let mut file = File::create(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(data)?)?;
        file.sync_all()?;
        fs::rename(&temp, &path)
    };
    write().map_err(|e| format!("{}: {e}", path.display()))
}
