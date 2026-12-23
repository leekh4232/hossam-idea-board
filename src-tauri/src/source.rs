//! 주제마다 자료의 사본을 둔다. 사본에는 뽑은 글만 담고, 원본은 읽기만 한다.
//!
//! 자료 하나가 `sources/<주제의 번호>/<자료의 번호>.json` 하나다. 주제 파일과 따로 두어,
//! 자료를 모르는 앞 버전의 앱이 주제를 다시 저장해도 사라지지 않는다.
//! 원본의 위치는 화면이 정하지 못한다. 사람이 고르거나 적은 것을 여기에서 기억해 두고 그것만 다시 읽는다.

use crate::ai::Ai;
use crate::evidence::Passage;
use crate::past::hide_secrets;
use crate::read::{self, Kind, Reading};
use crate::store::{self, Loaded};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const SOURCES: &str = "sources";
const EXTENSIONS: [&str; 7] = ["md", "markdown", "txt", "text", "ipynb", "pdf", "docx"];
const MAX_NAME: usize = 120;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum From {
    File,
    Url,
    #[default]
    Paste,
}

/// 원본. at은 파일의 경로나 주소이며 이 컴퓨터에서만 쓰고 AI로 보내지 않는다.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Origin {
    from: From,
    format: String,
    at: String,
}

/// 사람이 고친 발췌. 이것이 있으면 뽑은 글 대신 이것을 보낸다.
#[derive(Serialize, Deserialize)]
struct Edit {
    place: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
struct Excerpt {
    id: String,
    kind: Kind,
    place: String,
    text: String,
    /// 사람이 골라 확인한 발췌만 true다.
    picked: bool,
    #[serde(default)]
    edit: Option<Edit>,
    /// 이 글을 보내도 된다고 사람이 확인한 AI. 보관만 해서는 비어 있다.
    #[serde(default)]
    allowed: Vec<Ai>,
}

impl Excerpt {
    /// 보낼 위치와 글.
    fn shown(&self) -> (&str, &str) {
        match &self.edit {
            Some(edit) => (&edit.place, &edit.text),
            None => (&self.place, &self.text),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Source {
    id: String,
    /// 화면에서 받은 값은 쓰지 않고, 저장할 때 기억해 둔 것으로 채운다.
    #[serde(default)]
    origin: Origin,
    /// 보낼 때 쓸 이름. 처음에는 파일 이름이나 주소다.
    alias: String,
    /// 참조를 중단했으면 false다.
    using: bool,
    read_at: u64,
    #[serde(default)]
    notes: Vec<String>,
    pieces: Vec<Excerpt>,
}

#[derive(Serialize)]
pub struct SourceList {
    sources: Vec<Source>,
    problems: Vec<String>,
}

/// 읽었지만 아직 보관하지 않은 자료의 원본.
#[derive(Default)]
pub struct Fresh(Mutex<HashMap<String, Origin>>);

/// 취소했으면 None이다.
#[tauri::command]
pub async fn pick_source(window: WebviewWindow, fresh: State<'_, Fresh>) -> Result<Option<Source>, String> {
    let dialog = window.dialog().file().set_parent(&window).set_title("자료 고르기").add_filter("자료", &EXTENSIONS);
    let choice = apart(move || Ok(dialog.blocking_pick_file())).await?;
    let Some(choice) = choice else { return Ok(None) };
    let path = choice.into_path().map_err(|e| e.to_string())?;
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let format = match extension.as_str() {
        "markdown" => "md",
        "text" => "txt",
        known if EXTENSIONS.contains(&known) => known,
        _ => return Err("MD, TXT, ipynb, PDF, docx 파일만 읽습니다.".into()),
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let origin = Origin { from: From::File, format: format.into(), at: path.display().to_string() };
    add(fresh, origin, name, None).await.map(Some)
}

#[tauri::command]
pub async fn fetch_source(fresh: State<'_, Fresh>, address: String) -> Result<Source, String> {
    let address = read::web_address(&address)?;
    // 물음표 뒤에는 열쇠나 개인정보가 붙기도 해 보낼 이름에는 넣지 않는다.
    let name = format!("{}{}", address.host_str().unwrap_or_default(), address.path().trim_end_matches('/'));
    let origin = Origin { from: From::Url, format: "url".into(), at: address.into() };
    add(fresh, origin, name, None).await
}

/// `#` 제목이 있으면 절마다, 없으면 문단마다 나눈다.
#[tauri::command]
pub async fn paste_source(fresh: State<'_, Fresh>, name: String, text: String) -> Result<Source, String> {
    let name = if name.trim().is_empty() { "붙여 넣은 글".into() } else { name };
    let has_heading = text.lines().any(|line| line.starts_with('#'));
    let origin = Origin { format: if has_heading { "md" } else { "txt" }.into(), ..Origin::default() };
    add(fresh, origin, name, Some(text)).await
}

/// 보관한 자료의 원본을 다시 읽는다. 사본은 바꾸지 않는다.
#[tauri::command]
pub async fn reread_source(app: AppHandle, topic: String, id: String) -> Result<Reading, String> {
    let path = source_file(&app, &topic, &id)?;
    apart(move || {
        let origin = load(&path)?.ok_or("보관한 사본이 없습니다.")?.origin;
        read_origin(&origin, None)
    })
    .await
}

#[tauri::command(async)]
pub fn list_sources(app: AppHandle, topic: String) -> Result<SourceList, String> {
    let mut list = SourceList { sources: Vec::new(), problems: Vec::new() };
    let dir = source_dir(&app, &topic)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(list),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        if !name.strip_suffix(".json").is_some_and(store::is_id) {
            continue;
        }
        match load(&path) {
            Ok(source) => list.sources.extend(source),
            Err(problem) => list.problems.push(problem),
        }
    }
    // 번호는 만든 시각으로 시작하므로 넣은 차례가 된다.
    list.sources.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(list)
}

/// 고친 글과 이름도 가린 뒤 저장하고, 저장한 그대로 돌려준다.
/// 보내도 된다는 확인은 화면에서 받지 않는다. 확인할 때와 보낼 내용이 같은 발췌에만 남긴다.
#[tauri::command(async)]
pub fn save_source(
    app: AppHandle,
    fresh: State<'_, Fresh>,
    topic: String,
    mut source: Source,
) -> Result<Source, String> {
    let path = source_file(&app, &topic, &source.id)?;
    let new = fresh.0.lock().unwrap().get(&source.id).cloned();
    let kept = if new.is_some() { None } else { Some(load(&path)?.ok_or("보관한 사본이 없습니다.")?) };
    source.alias = name_for(&source.alias);
    for edit in source.pieces.iter_mut().filter_map(|piece| piece.edit.as_mut()) {
        edit.place = hide_secrets(&edit.place);
        edit.text = hide_secrets(&edit.text);
    }
    let same_source = kept.as_ref().filter(|old| source.using && old.using && source.alias == old.alias);
    let before: HashMap<&str, &Excerpt> =
        same_source.iter().flat_map(|old| &old.pieces).map(|piece| (piece.id.as_str(), piece)).collect();
    for piece in &mut source.pieces {
        let same = before.get(piece.id.as_str()).filter(|old| piece.picked && old.picked && old.shown() == piece.shown());
        piece.allowed = same.map(|old| old.allowed.clone()).unwrap_or_default();
    }
    source.origin = new.or(kept.map(|old| old.origin)).unwrap_or_default();
    store::save(&path, &source)?;
    fresh.0.lock().unwrap().remove(&source.id);
    Ok(source)
}

/// 화면에 보인 발췌 하나. 보관한 것과 견주어 같을 때만 보내도 된다고 적는다.
#[derive(Deserialize)]
pub struct Seen {
    source: String,
    piece: String,
    name: String,
    place: String,
    text: String,
}

/// 사람이 「질문에 활용하기」를 눌렀을 때만 부른다. 고친 뒤의 자료를 모두 돌려준다.
#[tauri::command(async)]
pub fn allow_sources(app: AppHandle, topic: String, ai: Ai, seen: Vec<Seen>) -> Result<Vec<Source>, String> {
    let SourceList { mut sources, .. } = list_sources(app.clone(), topic.clone())?;
    let seen: HashMap<(&str, &str), &Seen> =
        seen.iter().map(|seen| ((seen.source.as_str(), seen.piece.as_str()), seen)).collect();
    let (mut matched, mut changed) = (0, Vec::new());
    for (n, source) in sources.iter_mut().enumerate().filter(|(_, source)| source.using) {
        let before = matched;
        for piece in source.pieces.iter_mut().filter(|piece| piece.picked) {
            let shown = seen.get(&(source.id.as_str(), piece.id.as_str()));
            if shown.is_some_and(|seen| source.alias == seen.name && piece.shown() == (&seen.place, &seen.text)) {
                matched += 1;
                if !piece.allowed.contains(&ai) {
                    piece.allowed.push(ai);
                }
            }
        }
        if matched > before {
            changed.push(n);
        }
    }
    if matched != seen.len() {
        return Err("보관한 발췌가 화면에 보인 것과 달라 확인을 저장하지 않았습니다. 다시 열어 확인해 주세요.".into());
    }
    for n in changed {
        store::save(&source_file(&app, &topic, &sources[n].id)?, &sources[n])?;
    }
    Ok(sources)
}

/// 이 AI로 보내도 된다고 확인한 발췌. 부를 때마다 사본을 다시 읽어, 참조 중단과 삭제가 바로 듣는다.
pub fn allowed(app: &AppHandle, topic: &str, ai: Ai) -> Result<Vec<Passage>, String> {
    let SourceList { sources, problems } = list_sources(app.clone(), topic.to_string())?;
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    let mut passages = Vec::new();
    for source in sources.iter().filter(|source| source.using) {
        for piece in source.pieces.iter().filter(|piece| piece.picked && piece.allowed.contains(&ai)) {
            let (place, text) = piece.shown();
            passages.push(Passage { source: source.id.clone(), name: source.alias.clone(), place: place.into(), text: text.into() });
        }
    }
    Ok(passages)
}

/// 사본만 지운다. 원본, 대화, 보드는 그대로다.
#[tauri::command(async)]
pub fn delete_source(app: AppHandle, topic: String, id: String) -> Result<(), String> {
    let path = source_file(&app, &topic, &id)?;
    match fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// 고친 발췌를 화면에 보이기 전에 가린다.
#[tauri::command]
pub fn hide_in(texts: Vec<String>) -> Vec<String> {
    texts.iter().map(|text| hide_secrets(text)).collect()
}

async fn add(fresh: State<'_, Fresh>, origin: Origin, name: String, text: Option<String>) -> Result<Source, String> {
    let asked = origin.clone();
    let Reading { pieces, notes } = apart(move || read_origin(&asked, text)).await?;
    let read_at = now_millis();
    let id = format!("s{read_at}");
    fresh.0.lock().unwrap().insert(id.clone(), origin.clone());
    let pieces = pieces.into_iter().enumerate().map(|(n, piece)| Excerpt {
        id: format!("p{}", n + 1),
        kind: piece.kind,
        place: piece.place,
        text: piece.text,
        // 노트북의 설명 셀만 미리 골라 둔다. 사람이 확인하기 전에는 보관하지 않는다.
        picked: piece.kind == Kind::Note,
        edit: None,
        allowed: Vec::new(),
    });
    let pieces = pieces.collect();
    Ok(Source { id, origin, alias: name_for(&name), using: true, read_at, notes, pieces })
}

fn read_origin(origin: &Origin, text: Option<String>) -> Result<Reading, String> {
    let input = match origin.from {
        From::File => read_file(Path::new(&origin.at))?,
        From::Url => origin.at.clone().into_bytes(),
        From::Paste => text.ok_or("붙여 넣은 글은 다시 읽을 원본이 없습니다.")?.into_bytes(),
    };
    read::read_apart(&origin.format, &input)
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let explain = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => format!("원본 파일이 없습니다. 옮겼거나 이름을 바꿨거나 지운 것 같습니다. {}", path.display()),
        ErrorKind::PermissionDenied => format!("원본 파일을 읽을 권한이 없습니다. {}", path.display()),
        _ => format!("원본 파일을 읽지 못했습니다. {}: {e}", path.display()),
    };
    // 파이프 같은 특별한 파일은 열기만 해도 멈출 수 있어 먼저 본다.
    if !fs::metadata(path).map_err(explain)?.is_file() {
        return Err(format!("파일이 아니라 읽지 못했습니다. {}", path.display()));
    }
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take(read::MAX_FILE + 1).read_to_end(&mut bytes)).map_err(explain)?;
    if bytes.len() as u64 > read::MAX_FILE {
        return Err(format!("파일이 커서 읽지 못했습니다. {}MB까지 읽습니다.", read::MAX_FILE / 1024 / 1024));
    }
    Ok(bytes)
}

fn name_for(name: &str) -> String {
    crate::ai::tidy(&hide_secrets(name), MAX_NAME)
}

fn load(path: &Path) -> Result<Option<Source>, String> {
    let Loaded { data, kept } = store::load(path)?;
    match kept {
        Some(kept) => Err(format!("자료 하나를 읽을 수 없어 따로 보존했습니다. {kept}")),
        None => Ok(data),
    }
}

fn source_dir(app: &AppHandle, topic: &str) -> Result<PathBuf, String> {
    if !store::is_id(topic) {
        return Err(format!("주제 번호가 올바르지 않습니다. {topic}"));
    }
    Ok(store::data_file(app, SOURCES)?.join(topic))
}

fn source_file(app: &AppHandle, topic: &str, id: &str) -> Result<PathBuf, String> {
    if !store::is_id(id) {
        return Err(format!("자료 번호가 올바르지 않습니다. {id}"));
    }
    Ok(source_dir(app, topic)?.join(format!("{id}.json")))
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

async fn apart<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?
}
