//! 대화마다 하나인 작업 폴더. 사람이 고른 폴더 안의 `idea-board/`에 보드와 대화, 자료를 나눠 담는다.
//!
//! 고른 폴더의 나머지 파일은 고치지 않는다. 작업 폴더는 남이 준 것일 수도 있어 믿지 않는다.
//! 보내도 된다는 확인, 이 컴퓨터의 절대 경로, 등록하기 전의 글은 앱 데이터 폴더에만 둔다(store.rs의 kept_dir).
//! 경로는 화면이 정하지 못한다. 사람이 운영체제의 창에서 고른 것과 여기에 적어 둔 것만 쓴다.

use crate::readable;
use crate::source::{apart, now_millis};
use crate::store::{self, load_kept, Kept, Loaded, Talk, Topic, Turn, CONSENT, FOLDERS, PLACES, TYPING};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// 고른 폴더 안에서 앱이 쓰는 폴더.
pub const INNER: &str = "idea-board";
const FORMAT: u64 = 1;
/// 글에 하위 단계가 있는 대화의 형식. 이 번호를 모르는 앱은 열지도 저장하지도 않아 단계를 잃지 않는다.
/// 단계를 쓰지 않는 대화는 앞 버전에서도 열리게 FORMAT으로 둔다.
const DEEP: u64 = 2;
const MARK: &str = "workspace.json";
const TOPIC: &str = "topic.json";
const TURNS: &str = "turns";
/// memory.rs가 쓴다.
pub const MEMORY: &str = "memory.json";
const PARTS: [&str; 5] = [TURNS, "sources", "originals", "digests", "drafts"];
const REGISTRY: &str = "workspaces.json";
const RESCUE: &str = "rescue";
/// 한 번에 화면에 올리는 문답의 개수.
const PAGE: usize = 20;

/* ---------- 이 컴퓨터가 아는 폴더 ---------- */

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Registry {
    /// 새 폴더를 만들 상위 위치.
    #[serde(default)]
    parent: Option<String>,
    /// 마지막에 연 대화.
    #[serde(default)]
    last: Option<String>,
    #[serde(default)]
    places: Vec<Place>,
}

/// 목록에 보일 것을 함께 적어, 바뀌지 않은 대화는 열어 보지 않는다.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Place {
    id: String,
    path: String,
    title: String,
    answers: usize,
    /// topic.json의 크기와 고친 때.
    stamp: Stamp,
}

type Stamp = (u64, u64);

static KNOWN_PLACES: Mutex<Option<Registry>> = Mutex::new(None);

/// 아는 폴더의 목록을 보거나 고친다. 바뀌었으면 저장한다.
fn registry<T>(app: &AppHandle, work: impl FnOnce(&mut Registry) -> T) -> Result<T, String> {
    let mut known = KNOWN_PLACES.lock().unwrap();
    let path = store::data_file(app, REGISTRY)?;
    if known.is_none() {
        *known = Some(store::load(&path)?.data.unwrap_or_default());
    }
    let registry = known.as_mut().unwrap();
    let before = registry.clone();
    let result = work(registry);
    if *registry != before {
        store::save(&path, registry)?;
    }
    Ok(result)
}

/// 목록에 넣는다. 이미 있으면 폴더를 바꾼다.
pub fn register(app: &AppHandle, id: &str, folder: &Path, title: &str) -> Result<(), String> {
    let path = text_of(folder)?;
    let inner = folder.join(INNER);
    let (answers, stamp) = (turn_files(&inner)?.len(), stamp_of(&inner.join(TOPIC)).unwrap_or_default());
    registry(app, |known| {
        known.places.retain(|place| place.id != id);
        known.places.push(Place { id: id.into(), path, title: title.into(), answers, stamp });
    })
}

fn text_of(path: &Path) -> Result<String, String> {
    path.to_str().map(String::from).ok_or("폴더 이름에 읽을 수 없는 글자가 있어 쓰지 못했습니다.".into())
}

/// 앞 버전에서 복사하는 중인 대화의 번호와 폴더. 다 확인할 때까지 대화로 보이지 않게 표시와 목록 없이 쓴다.
static COPYING: Mutex<Option<(String, PathBuf)>> = Mutex::new(None);

fn copying(id: &str) -> Option<PathBuf> {
    COPYING.lock().unwrap().as_ref().filter(|(copying, _)| copying == id).map(|(_, folder)| folder.clone())
}

/// 고른 폴더. 원래 있던 파일이 있는 자리다.
pub fn folder(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    if let Some(folder) = copying(id) {
        return Ok(folder);
    }
    let path = registry(app, |known| known.places.iter().find(|place| place.id == id).map(|place| place.path.clone()))?;
    path.map(PathBuf::from).ok_or("이 컴퓨터가 모르는 대화입니다. 「다른 폴더 열기」로 그 폴더를 골라 주세요.".into())
}

/// 앱이 쓰는 폴더. 없어졌거나 다른 대화의 폴더이면 까닭을 준다. 저절로 만들지 않는다.
pub fn inner(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    if let Some(folder) = copying(id) {
        return Ok(folder.join(INNER));
    }
    let folder = folder(app, id)?;
    match look(&folder)? {
        Look::Talk(found) if found == id => Ok(folder.join(INNER)),
        Look::Talk(_) => Err(format!("이 폴더에는 다른 대화가 들어 있습니다. {}", folder.display())),
        Look::Newer => Err(NEWER.into()),
        _ => Err(format!("찾을 수 없음: 작업 폴더를 옮겼거나 이름을 바꿨거나 지운 것 같습니다. {}", folder.display())),
    }
}

const NEWER: &str = "더 새 버전의 앱이 쓴 폴더라 열지 않았습니다. 앱을 새로 받아 주세요.";

enum Look {
    Talk(String),
    /// 대화가 아직 없는 폴더.
    Empty,
    /// 이름만 같은 다른 폴더이거나, 바깥을 가리키는 링크가 있다.
    Foreign,
    Newer,
    Missing,
}

fn look(folder: &Path) -> Result<Look, String> {
    let failed = |e: std::io::Error| format!("{}: {e}", folder.display());
    if !folder.is_dir() {
        return Ok(Look::Missing);
    }
    let inner = folder.join(INNER);
    match fs::symlink_metadata(&inner) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Look::Empty),
        Err(e) => return Err(failed(e)),
        Ok(meta) if !meta.is_dir() => return Ok(Look::Foreign),
        Ok(_) => {}
    }
    if has_links(&inner) {
        return Ok(Look::Foreign);
    }
    let bytes = match store::read(&inner.join(MARK), 64 * 1024) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let empty = fs::read_dir(&inner).map_err(failed)?.next().is_none();
            return Ok(if empty { Look::Empty } else { Look::Foreign });
        }
        Err(e) => return Err(failed(e)),
    };
    let mark: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    Ok(match (mark["format"].as_u64(), mark["id"].as_str()) {
        (Some(format), _) if format > DEEP => Look::Newer,
        (Some(_), Some(id)) if store::is_id(id) => Look::Talk(id.into()),
        _ => Look::Foreign,
    })
}

/// 링크를 따라 폴더 밖에 쓰거나 밖의 파일을 읽지 않는다.
fn has_links(inner: &Path) -> bool {
    let linked = |name: &&str| fs::symlink_metadata(inner.join(name)).is_ok_and(|meta| meta.is_symlink());
    PARTS.iter().chain(&[MARK, TOPIC, MEMORY]).any(|name| linked(&name))
}

pub fn is_talk(folder: &Path, id: &str) -> bool {
    matches!(look(folder), Ok(Look::Talk(found)) if found == id)
}

/// 앞 버전에서 복사하다 만 폴더. 표시가 없어 대화로 보이지 않으므로 이어서 써도 된다.
pub fn is_half_copied(folder: &Path) -> bool {
    let inner = folder.join(INNER);
    let real = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    real(folder) && !has_links(&inner) && fs::symlink_metadata(inner.join(MARK)).is_err() && (real(&inner) || fs::symlink_metadata(&inner).is_err())
}

/* ---------- 폴더 고르기와 만들기 ---------- */

/// 사람이 마지막에 고른 폴더. 화면에는 경로를 보이기만 하고 돌려받지 않는다.
#[derive(Default)]
pub struct Chosen(Mutex<Option<PathBuf>>);

#[derive(Serialize)]
pub struct Found {
    path: String,
    name: String,
    /// 이미 대화가 들었으면 그 제목.
    title: Option<String>,
    /// 대화 말고 다른 파일이 있으면 true다.
    files: bool,
}

async fn ask_folder(window: &WebviewWindow, title: &str) -> Result<Option<PathBuf>, String> {
    let dialog = window.dialog().file().set_parent(window).set_title(title).set_can_create_directories(true);
    let choice = apart(move || Ok(dialog.blocking_pick_folder())).await?;
    choice.map(|choice| choice.into_path().map_err(|e| e.to_string())).transpose()
}

/// 새 폴더를 만들 상위 위치를 고른다. 취소했으면 None이다.
#[tauri::command]
pub async fn pick_parent(app: AppHandle, window: WebviewWindow) -> Result<Option<String>, String> {
    let Some(path) = ask_folder(&window, "새 폴더를 만들 위치 고르기").await? else { return Ok(None) };
    let path = text_of(&path)?;
    registry(&app, |known| known.parent = Some(path.clone()))?;
    Ok(Some(path))
}

/// 대화를 담거나 열 폴더를 고른다. 아직 아무것도 쓰지 않는다. 취소했으면 None이다.
#[tauri::command]
pub async fn pick_workspace(window: WebviewWindow, chosen: State<'_, Chosen>) -> Result<Option<Found>, String> {
    let Some(path) = ask_folder(&window, "작업 폴더 고르기").await? else { return Ok(None) };
    let title = match look(&path)? {
        Look::Talk(_) => Some(read_head(&path.join(INNER))?.title),
        Look::Empty => None,
        Look::Newer => return Err(NEWER.into()),
        Look::Missing => return Err("폴더를 찾을 수 없습니다.".into()),
        Look::Foreign => return Err(format!("이 폴더의 {INNER}는 이 앱이 만든 것이 아니라 쓰지 않았습니다. 다른 폴더를 골라 주세요.")),
    };
    let files = fs::read_dir(&path).map_err(|e| e.to_string())?.flatten().any(|entry| !entry.file_name().to_string_lossy().starts_with('.') && entry.file_name() != INNER);
    let found = Found { path: text_of(&path)?, name: name_of(&path), title, files };
    *chosen.0.lock().unwrap() = Some(path);
    Ok(Some(found))
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn chosen_path(chosen: &State<'_, Chosen>) -> Result<PathBuf, String> {
    chosen.0.lock().unwrap().clone().ok_or("폴더를 먼저 골라 주세요.".into())
}

/// 고른 폴더에서 새 대화를 시작한다. 이미 대화가 있으면 덮어쓰지 않는다.
#[tauri::command(async)]
pub fn start_here(app: AppHandle, chosen: State<'_, Chosen>) -> Result<String, String> {
    let folder = chosen_path(&chosen)?;
    if !matches!(look(&folder)?, Look::Empty) {
        return Err("이미 다른 대화가 든 폴더라 새로 시작하지 않았습니다.".into());
    }
    let id = new_id();
    settle(&app, &folder, &id, &Topic::blank(&name_of(&folder)))?;
    Ok(id)
}

/// 고른 폴더의 대화를 목록에 넣는다. 다른 컴퓨터에서 받은 폴더도 이 길로 연다.
#[tauri::command(async)]
pub fn open_here(app: AppHandle, chosen: State<'_, Chosen>) -> Result<String, String> {
    let path = chosen_path(&chosen)?;
    let Look::Talk(mut id) = look(&path)? else { return Err("이 폴더에는 대화가 없습니다.".into()) };
    // 폴더를 통째로 복사한 것이면 번호가 같다. 원래 폴더가 그대로 있으면 새 번호를 준다.
    if let Ok(old) = folder(&app, &id) {
        let same = fs::canonicalize(&old).ok() == fs::canonicalize(&path).ok();
        if !same && matches!(look(&old), Ok(Look::Talk(other)) if other == id) {
            id = new_id();
            write_mark(&path, &id, format_of(&path.join(INNER)))?;
        }
    }
    register(&app, &id, &path, &read_head(&path.join(INNER))?.title)?;
    Ok(id)
}

/// 기억한 상위 위치에 제목으로 새 폴더를 만들어 대화를 시작한다.
#[tauri::command(async)]
pub fn create_topic(app: AppHandle, title: String) -> Result<String, String> {
    let folder = folder_for(&app, &title)?;
    let id = new_id();
    settle(&app, &folder, &id, &Topic::blank(title.trim()))?;
    Ok(id)
}

/// 기억한 상위 위치에 만든 새 폴더.
pub fn folder_for(app: &AppHandle, title: &str) -> Result<PathBuf, String> {
    let parent = registry(app, |known| known.parent.clone())?.ok_or("새 폴더를 만들 위치를 먼저 골라 주세요.")?;
    make_folder(Path::new(&parent), title)
}

/// 같은 이름이 있으면 뒤에 번호를 붙여, 있던 폴더를 건드리지 않는다.
fn make_folder(parent: &Path, title: &str) -> Result<PathBuf, String> {
    if !parent.is_dir() {
        return Err(format!("새 폴더를 만들 위치를 찾을 수 없습니다. 다시 골라 주세요. {}", parent.display()));
    }
    let name = folder_name(title);
    for n in 1.. {
        let path = parent.join(if n == 1 { name.clone() } else { format!("{name} {n}") });
        // 윈도우의 경로는 기본 260자까지다. 안에 만들 가장 긴 이름의 몫을 남긴다.
        if cfg!(windows) && too_long(&path) {
            return Err("폴더의 경로가 너무 길어 윈도우에서 쓸 수 없습니다. 더 짧은 위치를 골라 주세요.".into());
        }
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("폴더를 만들지 못했습니다. {}: {e}", path.display())),
        }
    }
    unreachable!()
}

fn too_long(path: &Path) -> bool {
    path.to_string_lossy().encode_utf16().count() > 150
}

/// 윈도우에서 쓸 수 없는 글자와 이름을 바꾼다. 화면의 fileName(ui/export.js)과 같은 규칙이다.
pub fn folder_name(title: &str) -> String {
    let plain: String = title.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) || c.is_control() { ' ' } else { c }).collect();
    let plain: String = plain.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(30).collect();
    let name = plain.trim_matches(['.', ' ']);
    if name.is_empty() {
        return "새 대화".into();
    }
    let stem = name.split('.').next().unwrap_or_default().to_lowercase();
    let numbered = ["com", "lpt"].iter().any(|kind| stem.strip_prefix(kind).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit()));
    if ["con", "prn", "aux", "nul"].contains(&stem.as_str()) || numbered { format!("_{name}") } else { name.into() }
}

pub fn new_id() -> String {
    // 한꺼번에 만들어도 겹치지 않게 한다.
    static LAST: Mutex<u64> = Mutex::new(0);
    let mut last = LAST.lock().unwrap();
    *last = now_millis().max(*last + 1);
    format!("w{last}")
}

fn write_mark(folder: &Path, id: &str, format: u64) -> Result<(), String> {
    store::save(&folder.join(INNER).join(MARK), &json!({ "format": format, "id": id }))
}

/// 폴더에 적힌 형식.
fn format_of(inner: &Path) -> u64 {
    let mark: Value = store::read(&inner.join(MARK), 64 * 1024).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    mark["format"].as_u64().unwrap_or(FORMAT)
}

/// 이 주제를 담는 데 필요한 형식.
fn format_for(topic: &Topic) -> u64 {
    if topic.is_deep() { DEEP } else { FORMAT }
}

/// 빈 폴더에 대화를 처음 쓰고 목록에 넣는다. 표시를 마지막에 써서, 중간에 꺼지면 대화로 보이지 않게 한다.
pub fn settle(app: &AppHandle, folder: &Path, id: &str, topic: &Topic) -> Result<(), String> {
    write_whole(&folder.join(INNER), topic)?;
    write_mark(folder, id, format_for(topic))?;
    register(app, id, folder, &topic.title)
}

/// 앞 버전의 대화를 쓴다. fill이 나머지를 복사하고 모두 견준 뒤에야 표시를 쓰고 목록에 넣는다.
pub fn copy_into(app: &AppHandle, folder: &Path, id: &str, topic: &mut Topic, fill: impl FnOnce(&mut Topic) -> Result<(), String>) -> Result<(), String> {
    *COPYING.lock().unwrap() = Some((id.into(), folder.into()));
    let filled = write_whole(&folder.join(INNER), topic).and_then(|_| fill(topic));
    *COPYING.lock().unwrap() = None;
    filled?;
    write_mark(folder, id, format_for(topic))?;
    register(app, id, folder, &topic.title)
}

/// 옮긴 폴더를 다시 찾는다. 같은 대화일 때만 잇는다. 취소했으면 false다.
#[tauri::command]
pub async fn find_workspace(app: AppHandle, window: WebviewWindow, id: String) -> Result<bool, String> {
    let Some(path) = ask_folder(&window, "옮긴 작업 폴더 찾기").await? else { return Ok(false) };
    match look(&path)? {
        Look::Talk(found) if found == id => {}
        _ => return Err("고른 폴더에 이 대화가 없습니다. idea-board 폴더가 바로 안에 있는 폴더를 골라 주세요.".into()),
    }
    let path = text_of(&path)?;
    registry(&app, |known| known.places.iter_mut().filter(|place| place.id == id).for_each(|place| place.path = path.clone()))?;
    Ok(true)
}

/// 목록에서만 뺀다. 폴더와 그 안의 글은 그대로다.
#[tauri::command(async)]
pub fn forget_topic(app: AppHandle, id: String) -> Result<(), String> {
    registry(&app, |known| known.places.retain(|place| place.id != id))
}

/* ---------- 목록과 찾기 ---------- */

#[derive(Serialize)]
pub struct Summary {
    id: String,
    title: String,
    answers: usize,
    modified: u64,
    path: String,
    /// 열 수 없으면 그 까닭.
    missing: Option<String>,
}

#[derive(Serialize)]
pub struct TopicList {
    topics: Vec<Summary>,
    last: Option<String>,
    parent: Option<String>,
}

/// 최근에 고친 차례로 준다. topic.json이 바뀐 대화만 다시 읽는다.
/// 적어 둔 것만 바로 준다. 끊긴 네트워크 폴더는 보기만 해도 오래 멈추므로 폴더는 check_topic으로 하나씩 본다.
#[tauri::command(async)]
pub fn list_topics(app: AppHandle) -> Result<TopicList, String> {
    let known = registry(&app, |known| known.clone())?;
    let mut topics: Vec<Summary> = known.places.into_iter().map(|place| summary(place, None)).collect();
    topics.sort_by_key(|topic| Reverse(topic.modified));
    Ok(TopicList { topics, last: known.last, parent: known.parent })
}

fn summary(place: Place, missing: Option<String>) -> Summary {
    Summary { id: place.id, title: place.title, answers: place.answers, modified: place.stamp.1, path: place.path, missing }
}

/// 폴더를 직접 보고 새로 적는다. 오래 걸려도 다른 명령을 막지 않게 따로 돈다.
#[tauri::command]
pub async fn check_topic(app: AppHandle, id: String) -> Result<Summary, String> {
    apart(move || {
        let place = registry(&app, |known| known.places.iter().find(|place| place.id == id).cloned())?;
        let mut place = place.ok_or("목록에 없는 대화입니다.")?;
        let missing = inner(&app, &id).and_then(|inner| refresh(&inner, &mut place)).err();
        if missing.is_none() {
            registry(&app, |known| known.places.iter_mut().filter(|old| old.id == id && old.path == place.path).for_each(|old| *old = place.clone()))?;
        }
        Ok(summary(place, missing))
    })
    .await
}

fn refresh(inner: &Path, place: &mut Place) -> Result<(), String> {
    let stamp = stamp_of(&inner.join(TOPIC)).ok_or(NO_TOPIC)?;
    if stamp != place.stamp {
        place.title = read_head(inner)?.title;
        place.answers = turn_files(inner)?.len();
        place.stamp = stamp;
    }
    Ok(())
}

const NO_TOPIC: &str = "대화 파일이 없습니다. 동기화 폴더이면 다 받은 뒤에 다시 열어 주세요.";

/// 제목, 글, 대화에 찾는 말이 든 대화의 번호. 내용을 화면에 넘기지 않는다.
#[tauri::command]
pub async fn find_topics(app: AppHandle, words: String) -> Result<Vec<String>, String> {
    apart(move || topics_with(&app, words)).await
}

fn topics_with(app: &AppHandle, words: String) -> Result<Vec<String>, String> {
    let words = words.to_lowercase();
    let places = registry(app, |known| known.places.clone())?;
    let holds = |place: &Place| {
        place.title.to_lowercase().contains(&words)
            || inner(app, &place.id).and_then(|inner| read_whole(&inner)).is_ok_and(|topic| topic.text().to_lowercase().contains(&words))
    };
    Ok(places.iter().filter(|place| holds(place)).map(|place| place.id.clone()).collect())
}

/* ---------- 읽기와 쓰기 ---------- */

/// 앱이 마지막으로 읽거나 쓴 모습. 바깥에서 바뀌었는지 견준다.
#[derive(Default)]
struct Known {
    topic: Seen,
    /// 파일 이름 -> 모습.
    turns: HashMap<String, Seen>,
}

#[derive(Clone, Default)]
struct Seen {
    stamp: Stamp,
    /// 내용을 읽지 않았으면 비어 있다.
    hash: String,
}

static KNOWN: Mutex<Option<HashMap<String, Known>>> = Mutex::new(None);

fn stamp_of(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).unwrap_or_default();
    Some((meta.len(), modified.as_millis() as u64))
}

fn seen_of(path: &Path) -> Seen {
    let stamp = stamp_of(path).unwrap_or_default();
    Seen { stamp, hash: store::read(path, store::MAX_FILE).map(|bytes| store::hash(&bytes)).unwrap_or_default() }
}

impl Seen {
    fn is_now(&self, path: &Path) -> bool {
        stamp_of(path).is_some_and(|stamp| stamp == self.stamp || !self.hash.is_empty() && seen_of(path).hash == self.hash)
    }
}

/// 문답 파일의 이름을 차례대로. 앱이 짓는 모양(`000001-번호.json`)만 본다.
fn turn_files(inner: &Path) -> Result<Vec<String>, String> {
    let dir = inner.join(TURNS);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut names: Vec<String> = entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| parts_of(name).is_some()).collect();
    names.sort();
    Ok(names)
}

fn parts_of(name: &str) -> Option<(u32, &str)> {
    let (number, id) = name.strip_suffix(".json")?.split_once('-')?;
    (number.len() == 6 && store::is_id(id)).then(|| Some((number.parse().ok()?, id)))?
}

fn read_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let Loaded { data, kept } = store::load(path)?;
    data.ok_or_else(|| kept.map_or(NO_TOPIC.into(), |kept| format!("대화의 파일 하나를 읽을 수 없어 따로 보존했습니다. {kept}")))
}

/// 문답을 뺀 topic.json.
fn read_head(inner: &Path) -> Result<Topic, String> {
    read_file(&inner.join(TOPIC))
}

fn read_turns(inner: &Path, names: &[String]) -> Result<Vec<Turn>, String> {
    names.iter().map(|name| read_file(&inner.join(TURNS).join(name))).collect()
}

/// 문답까지 모두 든 주제. 확인과 적던 답은 없다.
fn read_whole(inner: &Path) -> Result<Topic, String> {
    let turns = read_turns(inner, &turn_files(inner)?)?;
    Ok(join(read_head(inner)?, turns))
}

/// 이 컴퓨터에 따로 둔 확인과 적던 답까지 더한 것.
pub fn read_all(app: &AppHandle, id: &str) -> Result<Topic, String> {
    add_own(app, id, read_whole(&inner(app, id)?)?)
}

fn add_own(app: &AppHandle, id: &str, mut topic: Topic) -> Result<Topic, String> {
    topic.give_permits(&load_kept(&board_permits(app, id)?)?.unwrap_or_default());
    let typed: Option<Value> = load_kept(&store::kept_file(app, TYPING, id, ANSWER)?)?;
    topic.draft = typed.and_then(|typed| Some(typed["text"].as_str()?.to_string())).unwrap_or_default();
    Ok(topic)
}

/// 문답 파일은 topic.json보다 먼저 쓴다. 그 사이에 꺼졌으면 문답 파일을 따른다.
fn join(mut topic: Topic, turns: Vec<Turn>) -> Topic {
    if turns.is_empty() {
        return topic;
    }
    let title = topic.title.clone();
    let talk = topic.talk.get_or_insert_with(|| Talk {
        topic: title, skipped: Vec::new(), skipped_sourced: Vec::new(), turns: Vec::new(), now: None, past: Vec::new(), queue: Vec::new(),
    });
    // AI의 답을 기다리는 문답이 있으면 지금 질문은 없다.
    if turns.last().is_some_and(|turn| !turn.done) {
        talk.now = None;
    }
    talk.turns = turns;
    topic
}

/// 빈 자리에 주제 전체를 쓴다. 옮길 때와 새로 만들 때 쓴다.
fn write_whole(inner: &Path, topic: &Topic) -> Result<(), String> {
    fs::create_dir_all(inner).map_err(|e| format!("이 폴더에 쓸 수 없습니다. {}: {e}", inner.display()))?;
    for (n, turn) in topic.talk.iter().flat_map(|talk| &talk.turns).enumerate() {
        store::save(&inner.join(TURNS).join(turn_name(n + 1, turn)?), turn)?;
    }
    store::save(&inner.join(TOPIC), &head_of(topic, format_for(topic))?)
}

fn turn_name(n: usize, turn: &Turn) -> Result<String, String> {
    if !store::is_id(&turn.id) {
        return Err(format!("문답의 번호가 올바르지 않습니다. {}", turn.id));
    }
    Ok(format!("{n:06}-{}.json", turn.id))
}

/// 문답과 적던 답과 확인을 뺀 것. 그 셋은 따로 둔다.
/// 단계가 있는 대화에는 형식을 여기에도 적는다. 앞 버전의 앱이 저장하면 사라지므로 lost_depth가 알아낸다.
fn head_of(topic: &Topic, format: u64) -> Result<Value, String> {
    let mut head = serde_json::to_value(topic).map_err(|e| e.to_string())?;
    if format > FORMAT {
        head["format"] = json!(format);
    }
    head["draft"] = json!("");
    if let Some(turns) = head.pointer_mut("/talk/turns") {
        *turns = json!([]);
    }
    let groups = head["groups"].as_array_mut().into_iter().flatten().filter_map(|group| group["items"].as_array_mut()).flatten();
    groups.for_each(forget_permits);
    head["pending"].as_array_mut().into_iter().flatten().for_each(forget_permits);
    Ok(head)
}

fn forget_permits(item: &mut Value) {
    if let Some(allowed) = item.pointer_mut("/imported/allowed") {
        *allowed = json!([]);
    }
}

/// 동기화하는 폴더에서 topic.json이 workspace.json보다 먼저 옮겨지면, 그 사이에 앞 버전의 앱이 저장해 단계가 풀릴 수 있다.
fn lost_depth(inner: &Path) -> Result<bool, String> {
    Ok(format_of(inner) > FORMAT && read_file::<Value>(&inner.join(TOPIC))?["format"].is_null())
}

#[derive(Serialize)]
pub struct Opened {
    topic: Topic,
    /// 화면에 올리지 않은 앞의 문답 개수.
    earlier: usize,
    modified: u64,
    path: String,
    /// 폴더에 쓰지 못해 이 컴퓨터에 따로 둔 것.
    rescue: Option<Topic>,
    notices: Vec<String>,
}

#[tauri::command(async)]
pub fn load_topic(app: AppHandle, id: String) -> Result<Opened, String> {
    let inner = inner(&app, &id)?;
    let names = turn_files(&inner)?;
    let head = read_head(&inner)?;
    let earlier = names.len().saturating_sub(PAGE);
    let topic = add_own(&app, &id, join(head, read_turns(&inner, &names[earlier..])?))?;
    let notices = notices(&inner, &names)?;
    let path = inner.join(TOPIC);
    let known = Known {
        topic: seen_of(&path),
        turns: names.iter().enumerate().map(|(n, name)| {
            let at = inner.join(TURNS).join(name);
            (name.clone(), if n < earlier { Seen { stamp: stamp_of(&at).unwrap_or_default(), hash: String::new() } } else { seen_of(&at) })
        }).collect(),
    };
    let modified = known.topic.stamp.1;
    store::sweep(&inner);
    PARTS.iter().for_each(|part| store::sweep(&inner.join(part)));
    for part in [FOLDERS, CONSENT, PLACES, TYPING] {
        store::sweep(&store::kept_dir(&app, part, &id)?);
    }
    KNOWN.lock().unwrap().get_or_insert_default().insert(id.clone(), known);
    let title = topic.title.clone();
    registry(&app, |known| {
        known.last = Some(id.clone());
        note(known, &id, &title, names.len(), &path);
    })?;
    let rescue = load_kept(&rescue_file(&app, &id)?)?;
    Ok(Opened { topic, earlier, modified, path: text_of(&folder(&app, &id)?)?, rescue, notices })
}

fn note(known: &mut Registry, id: &str, title: &str, answers: usize, path: &Path) {
    for place in known.places.iter_mut().filter(|place| place.id == id) {
        (place.title, place.answers, place.stamp) = (title.into(), answers, stamp_of(path).unwrap_or_default());
    }
}

/// 자동으로 합치지 않는 것을 알린다. 동기화 프로그램이 만든 사본은 이름의 언어에 기대지 않고 앱이 짓지 않는 이름으로 가린다.
fn notices(inner: &Path, names: &[String]) -> Result<Vec<String>, String> {
    let names_in = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| name.ends_with(".json")).collect::<Vec<_>>();
    let ours = |name: &String| name == TOPIC || name.starts_with("topic.conflict-") || name.starts_with("topic.unreadable-");
    let mut copies: Vec<String> = names_in(inner).into_iter().filter(|name| name.starts_with("topic") && !ours(name)).collect();
    copies.extend(names_in(&inner.join(TURNS)).into_iter().filter(|name| parts_of(name).is_none() && !name.contains(".unreadable-")));
    let mut notices = Vec::new();
    if !copies.is_empty() {
        notices.push(format!("동기화하면서 생긴 사본이 있습니다. 합치지 않고 그대로 두었으니 폴더에서 견주어 주세요. {}", copies.join(", ")));
    }
    let numbers: Vec<Option<u32>> = names.iter().map(|name| parts_of(name).map(|(number, _)| number)).collect();
    if numbers.windows(2).any(|pair| pair[0] == pair[1]) {
        notices.push("다른 컴퓨터에서 같은 차례에 답한 문답이 있어 둘 다 남겼습니다.".into());
    }
    if lost_depth(inner)? {
        notices.push("앞 버전의 앱이 저장해 글의 단계가 풀렸을 수 있습니다. 글은 그대로 있습니다. 동기화 서비스에 남은 topic.json의 이전 버전으로 되살릴 수 있습니다.".into());
    }
    Ok(notices)
}

#[derive(Serialize)]
pub struct Page {
    turns: Vec<Turn>,
    earlier: usize,
}

/// before보다 앞의 문답을 PAGE개, all이면 모두 준다. before가 비어 있으면 맨 끝부터다.
#[tauri::command(async)]
pub fn load_turns(app: AppHandle, id: String, before: String, all: bool) -> Result<Page, String> {
    let inner = inner(&app, &id)?;
    let names = turn_files(&inner)?;
    let found = names.iter().position(|name| parts_of(name).is_some_and(|(_, turn)| turn == before));
    let end = if before.is_empty() { Some(names.len()) } else { found }.ok_or("앞의 문답을 찾지 못했습니다. 대화를 다시 열어 주세요.")?;
    let earlier = if all { 0 } else { end.saturating_sub(PAGE) };
    Ok(Page { turns: read_turns(&inner, &names[earlier..end])?, earlier })
}

fn changed_outside(inner: &Path, known: &Known) -> Result<bool, String> {
    let names = turn_files(inner)?;
    let same_turns = names.len() == known.turns.len() && names.iter().all(|name| known.turns.get(name).is_some_and(|seen| seen.is_now(&inner.join(TURNS).join(name))));
    Ok(!same_turns || !known.topic.is_now(&inner.join(TOPIC)))
}

/// 창으로 돌아왔을 때 화면이 묻는다. 폴더를 볼 수 없으면 까닭을 준다.
#[tauri::command(async)]
pub fn topic_changed(app: AppHandle, id: String) -> Result<bool, String> {
    let inner = inner(&app, &id)?;
    let known = KNOWN.lock().unwrap();
    known.as_ref().and_then(|known| known.get(&id)).map_or(Ok(false), |known| changed_outside(&inner, known))
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Saved {
    Ok,
    /// 바깥에서도 바뀌었다. 화면의 것은 이 이름으로 옆에 두었다.
    Conflict(String),
    /// 폴더에 쓰지 못해 이 컴퓨터에 따로 두었다. 화면에 보일 까닭이다.
    Rescued(String),
}

/// 화면의 주제를 쓴다. 문답 파일을 먼저 쓰고, 바뀐 것만 쓴다.
/// removed는 사람이 화면에서 뺀 문답의 번호이며, 이것의 파일만 지운다.
/// 바깥에서 바뀌었으면 덮어쓰지 않는다. force이면 사람이 이쪽을 고른 것이라, 폴더에 있던 것을 사본으로 남기고 쓴다. 그때는 문답을 지우지 않는다.
#[tauri::command(async)]
pub fn save_topic(app: AppHandle, id: String, topic: Topic, removed: Vec<String>, force: bool) -> Result<Saved, String> {
    write_topic(&app, &id, &topic, &removed, force).or_else(|why| match rescue_file(&app, &id).and_then(|path| store::save(&path, &topic)) {
        Ok(()) => Ok(Saved::Rescued(format!("{why} 적은 글은 이 컴퓨터에 따로 두었고, 이 대화를 다시 열 때 되살릴 수 있습니다."))),
        Err(_) => Err(why),
    })
}

fn write_topic(app: &AppHandle, id: &str, topic: &Topic, removed: &[String], force: bool) -> Result<Saved, String> {
    let inner = inner(app, id)?;
    let mut all = KNOWN.lock().unwrap();
    let known = all.get_or_insert_default().entry(id.into()).or_default();
    let name = format!("topic.conflict-{}.json", now_millis());
    if force {
        store::save(&inner.join(&name), &read_whole(&inner)?)?;
    } else if changed_outside(&inner, known)? {
        let mut mine = serde_json::to_value(topic).map_err(|e| e.to_string())?;
        mine["draft"] = json!("");
        store::save(&inner.join(&name), &mine)?;
        // 따로 두었던 것도 이 안에 있다.
        store::remove_kept(&rescue_file(app, id)?)?;
        return Ok(Saved::Conflict(name));
    }
    let mut permitted: Topic = serde_json::from_value(serde_json::to_value(topic).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    store::save(&board_permits(app, id)?, &permitted.take_permits())?;

    let mut names = turn_files(&inner)?;
    let mut shown: HashSet<&str> = HashSet::new();
    for turn in topic.talk.iter().flat_map(|talk| &talk.turns) {
        let old = names.iter().find(|name| parts_of(name).is_some_and(|(_, id)| id == turn.id)).cloned();
        let last = names.last().and_then(|name| parts_of(name)).map_or(0, |(number, _)| number);
        let name = old.map_or_else(|| turn_name(last as usize + 1, turn), Ok)?;
        let bytes = serde_json::to_vec_pretty(turn).map_err(|e| e.to_string())?;
        let hash = store::hash(&bytes);
        if known.turns.get(&name).is_none_or(|seen| seen.hash != hash) {
            let path = inner.join(TURNS).join(&name);
            store::save_bytes(&path, &bytes)?;
            known.turns.insert(name.clone(), Seen { stamp: stamp_of(&path).unwrap_or_default(), hash });
        }
        if !names.contains(&name) {
            names.push(name);
        }
        shown.insert(&turn.id);
    }
    // 단계가 처음 생겼으면 형식부터 올린다. 중간에 꺼져도 앞 버전의 앱이 단계를 지우지 못한다.
    let now = format_of(&inner);
    let format = now.max(format_for(topic));
    if format > now {
        store::save(&inner.join(MARK), &json!({ "format": format, "id": id }))?;
    }
    let path = inner.join(TOPIC);
    let bytes = serde_json::to_vec_pretty(&head_of(topic, format)?).map_err(|e| e.to_string())?;
    let hash = store::hash(&bytes);
    if force || known.topic.hash != hash {
        store::save_bytes(&path, &bytes)?;
        known.topic = Seen { stamp: stamp_of(&path).unwrap_or_default(), hash };
    }
    if force {
        known.turns = names.iter().map(|name| (name.clone(), seen_of(&inner.join(TURNS).join(name)))).collect();
    } else {
        let gone = |name: &String| parts_of(name).is_some_and(|(_, id)| !shown.contains(id) && removed.iter().any(|removed| removed == id));
        for name in names.extract_if(.., |name| gone(name)) {
            store::remove_kept(&inner.join(TURNS).join(&name))?;
            known.turns.remove(&name);
        }
    }
    drop(all);
    registry(app, |known| note(known, id, &topic.title, names.len(), &path))?;
    store::remove_kept(&rescue_file(app, id)?)?;
    readable::later(app, id);
    Ok(Saved::Ok)
}

/// 보드에 넣은 가져온 글의 확인.
pub const BOARD: &str = "board";

fn board_permits(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    store::kept_file(app, CONSENT, id, BOARD)
}

fn rescue_file(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    if !store::is_id(id) {
        return Err(format!("주제 번호가 올바르지 않습니다. {id}"));
    }
    Ok(store::data_file(app, RESCUE)?.join(format!("{id}.json")))
}

/// 따로 둔 것을 쓰지 않기로 했을 때. 지우지 않고 이름을 바꿔 남긴다.
#[tauri::command(async)]
pub fn drop_rescue(app: AppHandle, id: String) -> Result<(), String> {
    let path = rescue_file(&app, &id)?;
    fs::rename(&path, path.with_extension(format!("unused-{}.json", now_millis()))).map_err(|e| e.to_string())
}

/* ---------- 적는 중인 글 ---------- */

/// 보내지 않은 답. 붙여 넣기 칸은 저마다 다른 번호를 쓴다.
pub const ANSWER: &str = "answer";

/// 비밀값을 가리기 전의 글이라 동기화될 수 있는 작업 폴더가 아니라 이 컴퓨터에만 둔다. data가 없으면 지운다.
#[tauri::command(async)]
pub fn save_typing(app: AppHandle, topic: String, id: String, data: Option<Value>) -> Result<(), String> {
    let path = store::kept_file(&app, TYPING, &topic, &id)?;
    match data {
        Some(data) => store::save(&path, &data),
        None => store::remove_kept(&path),
    }
}

/// 등록하지 않고 남겨 둔 붙여 넣은 글. 보내지 않은 답은 뺀다.
#[tauri::command(async)]
pub fn load_pastes(app: AppHandle, topic: String) -> Result<Kept<Value>, String> {
    let dir = store::kept_dir(&app, TYPING, &topic)?;
    let mut kept: Kept<Value> = store::list_kept(&dir)?;
    kept.items.retain(|item| item.get("id").is_some_and(|id| id != ANSWER));
    Ok(kept)
}

/// 임시 폴더에 만든 파일만 쓴다.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_split_into_files_reads_back_the_same() {
        let inner = std::env::temp_dir().join(format!("hossam-workspace-{}", std::process::id())).join(INNER);
        let ask = |question: &str| json!({ "reflect": "", "question": question, "hints": [], "others": [] });
        let turn = |id: &str| json!({ "id": id, "ask": ask("묻는 말"), "answer": "답", "done": true, "notes": [] });
        let topic: Topic = serde_json::from_value(json!({
            "title": "제목", "skin": "studio", "groups": [], "pending": [{ "id": "i1", "text": "글" }], "calls": 2,
            "talk": { "topic": "제목", "skipped": [], "turns": [turn("t1"), turn("t2")], "now": ask("다음") },
        })).unwrap();
        let written = write_whole(&inner, &topic);
        let back = read_whole(&inner);
        let names = turn_files(&inner);
        fs::remove_dir_all(inner.parent().unwrap()).unwrap();
        written.unwrap();
        assert_eq!(serde_json::to_value(back.unwrap()).unwrap(), serde_json::to_value(&topic).unwrap());
        assert_eq!(names.unwrap(), ["000001-t1.json", "000002-t2.json"]);
    }

    #[test]
    fn a_deep_topic_keeps_its_levels_and_marks_its_format() {
        let folder = std::env::temp_dir().join(format!("hossam-workspace-deep-{}", std::process::id()));
        let item = |id: &str, depth: u32| json!({ "id": id, "text": "글", "pinned": true, "depth": depth });
        let topic: Topic = serde_json::from_value(json!({
            "title": "제목", "skin": "studio", "pending": [],
            "groups": [{ "id": "g1", "name": "묶음", "named_by": "ai", "color": 1, "note": { "x": 0, "y": 0 }, "map": { "side": 1 }, "items": [item("i1", 0), item("i2", 1), item("i3", 2)] }],
        })).unwrap();
        let inner = folder.join(INNER);
        let written = write_whole(&inner, &topic).and_then(|_| write_mark(&folder, "w1", format_for(&topic)));
        let (back, format, lost) = (read_whole(&inner), format_of(&inner), lost_depth(&inner));
        // 단계를 모르는 앱이 저장한 모습.
        let flat = store::save(&inner.join(TOPIC), &head_of(&topic, FORMAT).unwrap()).and_then(|_| lost_depth(&inner));
        let newer = write_mark(&folder, "w1", DEEP + 1).and_then(|_| look(&folder));
        fs::remove_dir_all(&folder).unwrap();
        written.unwrap();
        assert_eq!(serde_json::to_value(back.unwrap()).unwrap(), serde_json::to_value(&topic).unwrap());
        assert_eq!((format, lost, flat), (DEEP, Ok(false), Ok(true)));
        assert!(matches!(newer, Ok(Look::Newer)));
    }

    #[test]
    fn folder_names_are_safe_on_windows() {
        for (title, name) in [("봄 특강: 기획?", "봄 특강 기획"), ("...", "새 대화"), ("CON", "_CON"), ("com1.txt", "_com1.txt"), ("comet", "comet")] {
            assert_eq!(folder_name(title), name);
        }
    }

    #[test]
    fn a_korean_path_is_measured_the_way_windows_does() {
        assert!(!too_long(Path::new(&"가".repeat(150))));
        assert!(too_long(Path::new(&"가".repeat(151))));
    }
}
