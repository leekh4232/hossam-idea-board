//! 주제마다 자료의 사본을 둔다. 사본에는 뽑은 글만 담고, 원본은 읽기만 한다.
//!
//! 자료 하나가 작업 폴더의 `idea-board/sources/<자료의 번호>.json` 하나다. 원본의 절대 경로와
//! 보내도 된다는 확인은 거기에 적지 않고, 이 컴퓨터의 앱 데이터 폴더에 따로 둔다.
//! 원본의 위치는 화면이 정하지 못한다. 사람이 고르거나 적은 것을 여기에서 기억해 두고 그것만 다시 읽는다.

use crate::ai::Ai;
use crate::chat::{Head, Listing, Service, Wanted};
use crate::digest::DIGESTS;
use crate::evidence::{self, Budget, Passage};
use crate::guard;
use crate::past::{hide_secrets, topic_terms};
use crate::read::{self, Kind, Reading, Who};
use crate::session::{Part, Sessions, Talk};
use crate::store::{self, Checked, Kept, Permit, CONSENT, PLACES};
use crate::workspace;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

pub const SOURCES: &str = "sources";
const ORIGINALS: &str = "originals";
const EXTENSIONS: [&str; 7] = ["md", "markdown", "txt", "text", "ipynb", "pdf", "docx"];
const CHAT_EXTENSIONS: [&str; 6] = ["zip", "json", "md", "markdown", "txt", "text"];
const MAX_NAME: usize = 120;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    File,
    Url,
    #[default]
    Paste,
}

/// 원본. at은 파일의 경로나 주소이며 이 컴퓨터에서만 쓰고 AI로 보내지 않는다.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Origin {
    pub from: From,
    pub format: String,
    pub at: String,
    /// 등록한 폴더에서 읽은 파일이면 있다. 다시 읽을 때도 그 폴더 밖으로 나가지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<InFolder>,
    /// 작업 폴더 안에 원래 있던 파일이면 그 폴더 기준의 상대 경로. 다른 컴퓨터에서도 다시 읽을 수 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
    /// 작업 폴더의 originals에 복사해 둔 원본의 이름.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied: Option<String>,
    /// 원본 내용의 해시. 다른 컴퓨터에서도 같은 파일인지 안다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// 이 컴퓨터에서 원본이 있는 자리.
#[derive(Serialize, Deserialize)]
struct Spot {
    at: String,
    /// 등록한 폴더에서 읽었으면 그 폴더.
    root: Option<String>,
}

/// 등록한 폴더와, 그 폴더 기준의 상대 경로. 상대 경로는 `/`로 나눈다.
#[derive(Clone, Serialize, Deserialize)]
pub struct InFolder {
    pub root: String,
    pub path: String,
}

impl Origin {
    /// 원본이 읽지 않기로 한 자리에 있으면 그 까닭. 사본도 보내지 않는다.
    fn blocked(&self) -> Option<String> {
        matches!(self.from, From::File).then(|| guard::check_origin(Path::new(&self.at)).err())?
    }
}

/// 사람이 고친 발췌. 이것이 있으면 뽑은 글 대신 이것을 보낸다.
#[derive(Serialize, Deserialize)]
struct Edit {
    place: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
pub struct Excerpt {
    pub id: String,
    kind: Kind,
    place: String,
    text: String,
    /// 사람이 골라 확인한 발췌만 true다.
    pub picked: bool,
    #[serde(default)]
    edit: Option<Edit>,
    /// 이 글을 보내도 된다고 사람이 확인한 AI. 보관만 해서는 비어 있다.
    #[serde(default)]
    allowed: Vec<Ai>,
    /// 가져온 대화에서 말한 쪽. 사람이 고칠 수 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    who: Option<Who>,
}

impl Excerpt {
    /// 보낼 위치와 글과 발화자.
    fn shown(&self) -> (&str, &str, Option<Who>) {
        match &self.edit {
            Some(edit) => (&edit.place, &edit.text, self.who),
            None => (&self.place, &self.text, self.who),
        }
    }
}

/// 가져온 대화에만 있는 것. 묶음에서 읽지 못한 값은 비어 있다.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Chat {
    service: Option<Service>,
    time: Option<u64>,
}

#[derive(Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    /// 화면에서 받은 값은 쓰지 않고, 저장할 때 기억해 둔 것으로 채운다.
    #[serde(default)]
    pub origin: Origin,
    /// 보낼 때 쓸 이름. 처음에는 파일 이름이나 주소다.
    alias: String,
    /// 참조를 중단했으면 false다.
    pub using: bool,
    read_at: u64,
    #[serde(default)]
    notes: Vec<String>,
    pub pieces: Vec<Excerpt>,
    /// 내려받은 AI 대화이면 있다. 자료와 달리 질문과 만들기에는 보내지 않고, 정리할 때만 보낸다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<Chat>,
    /// 원본이 읽지 않기로 한 자리에 있어 보내지 않는 까닭. 보관하지 않고 화면에 줄 때마다 새로 본다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// 조각의 전체 개수. 파일에 적힌 값은 믿지 않고 읽을 때마다 센다.
    #[serde(default, skip_deserializing)]
    total: usize,
    /// 고르지 않은 조각을 빼고 준 것이면 true다. 이대로 저장하면 나머지가 사라지므로 받지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    partial: bool,
    /// 방금 고른 낱개 파일이라 원본을 작업 폴더에 복사할 수 있으면 그 크기. 복사할지 물을 때만 쓴다.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    copyable: Option<u64>,
    /// 읽었을 때의 표시(store.rs의 mark). 화면이 그대로 돌려준다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub seen: String,
}

impl Source {
    /// 작업 폴더에 적을 모양. 이 컴퓨터의 경로와 확인, 읽을 때마다 새로 보는 값을 뗀다.
    fn strip(&mut self) {
        if matches!(self.origin.from, From::File) && Path::new(&self.origin.at).is_absolute() {
            self.origin.at = file_name_of(Path::new(&self.origin.at));
            if let Some(folder) = &mut self.origin.folder {
                folder.root.clear();
            }
        }
        self.pieces.iter_mut().for_each(|piece| piece.allowed.clear());
        (self.blocked, self.copyable, self.total) = (None, None, 0);
        self.seen.clear();
    }

    /// 화면의 목록에는 고른 조각만 준다. 나머지는 자료를 열 때 읽는다.
    fn brief(mut self) -> Self {
        self.pieces.retain(|piece| piece.picked);
        self.partial = true;
        self
    }

    /// 보내도 된다는 확인을 견줄 때 보는 것. 하나라도 바뀌면 다시 확인받는다.
    fn seal(&self, piece: &Excerpt) -> Vec<String> {
        let (place, text, who) = piece.shown();
        [self.alias.as_str(), place, text].map(String::from).into_iter().chain([format!("{who:?}")]).collect()
    }

    pub fn passage(&self, piece: &Excerpt) -> Passage {
        let (place, text, who) = piece.shown();
        Passage { source: self.id.clone(), name: self.alias.clone(), place: place.into(), text: text.into(), who }
    }
}

/// 읽었지만 아직 보관하지 않은 자료의 원본.
#[derive(Default)]
pub struct Fresh(Mutex<HashMap<String, Origin>>);

/// 대화 목록을 보고 있는 묶음의 경로. 앱을 끌 때까지만 기억한다.
#[derive(Default)]
pub struct Bundle(Mutex<String>);

/// 취소했으면 None이다.
async fn pick_file(window: WebviewWindow, title: &str, kinds: &[&str]) -> Result<Option<PathBuf>, String> {
    let dialog = window.dialog().file().set_parent(&window).set_title(title).add_filter("읽을 수 있는 파일", kinds);
    let choice = apart(move || Ok(dialog.blocking_pick_file())).await?;
    let path = choice.map(|choice| choice.into_path().map_err(|e| e.to_string())).transpose()?;
    if let Some(path) = &path {
        guard::resolve(path)?;
    }
    Ok(path)
}

fn extension_of(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// 읽을 수 있는 자료의 형식. 확장자로만 본다.
pub fn format_of(path: &Path) -> Option<&'static str> {
    match extension_of(path).as_str() {
        "markdown" => Some("md"),
        "text" => Some("txt"),
        extension => EXTENSIONS.into_iter().find(|&known| known == extension),
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// 한 번에 여럿을 고른 결과. 하나를 등록하지 못해도 나머지는 등록한다.
#[derive(Serialize)]
pub struct Batch<T> {
    pub added: Vec<T>,
    /// 이미 등록해 둔 것의 이름.
    pub known: Vec<String>,
    pub missed: Vec<Missed>,
}

#[derive(Serialize)]
pub struct Missed {
    pub name: String,
    pub why: String,
}

impl<T> Batch<T> {
    pub fn new() -> Self {
        Batch { added: Vec::new(), known: Vec::new(), missed: Vec::new() }
    }
}

/// 취소했으면 None이다. 이 주제에 이미 보관한 파일은 다시 읽지 않는다.
#[tauri::command]
pub async fn pick_source(
    app: AppHandle,
    window: WebviewWindow,
    fresh: State<'_, Fresh>,
    topic: String,
) -> Result<Option<Batch<Source>>, String> {
    let dialog = window.dialog().file().set_parent(&window).set_title("자료 고르기").add_filter("읽을 수 있는 파일", &EXTENSIONS);
    let Some(choices) = apart(move || Ok(dialog.blocking_pick_files())).await? else { return Ok(None) };
    let root = real(&workspace::folder(&app, &topic)?);
    let mut have = apart(move || kept_files(app, topic)).await?;
    let mut batch = Batch::new();
    for choice in choices {
        let path = choice.into_path().map_err(|e| e.to_string())?;
        let name = file_name_of(&path);
        match add_file(&fresh, &path, &mut have).await {
            Ok(Some((mut source, size))) => {
                // 이미 작업 폴더 안에 있는 파일은 복사하지 않는다.
                let inside = root.as_ref().zip(real(&path)).is_some_and(|(root, file)| file.starts_with(root));
                source.copyable = (!inside).then_some(size);
                batch.added.push(source);
            }
            Ok(None) => batch.known.push(name),
            Err(why) => batch.missed.push(Missed { name, why }),
        }
    }
    Ok(Some(batch))
}

/// 보관한 자료의 원본이 있는 자리와 내용의 해시. 자리는 링크를 풀어 견준다.
struct Have {
    files: HashSet<PathBuf>,
    hashes: HashSet<String>,
}

fn kept_files(app: AppHandle, topic: String) -> Result<Have, String> {
    let sources = all_sources(&app, &topic)?.items.into_iter();
    let origins: Vec<Origin> = sources.filter(|source| source.chat.is_none() && matches!(source.origin.from, From::File)).map(|source| source.origin).collect();
    Ok(Have {
        hashes: origins.iter().filter_map(|origin| origin.hash.clone()).collect(),
        files: origins.into_iter().map(|origin| std::fs::canonicalize(&origin.at).map_or(origin.at.into(), |real| guard::plain(&real))).collect(),
    })
}

/// 읽은 자료와 원본의 크기. 이미 보관한 파일이거나, 자리가 달라도 내용이 같으면 None이다.
async fn add_file(fresh: &State<'_, Fresh>, path: &Path, have: &mut Have) -> Result<Option<(Source, u64)>, String> {
    let format = format_of(path).ok_or("MD, TXT, ipynb, PDF, docx 파일만 읽습니다.")?;
    let at = guard::plain(&guard::resolve(path)?);
    let file = at.clone();
    let (hash, size) = apart(move || read_file(&file, None).map(|bytes| (store::hash(&bytes), bytes.len() as u64))).await?;
    if !have.files.insert(at.clone()) || !have.hashes.insert(hash.clone()) {
        return Ok(None);
    }
    let origin = Origin { from: From::File, format: format.into(), at: at.display().to_string(), hash: Some(hash), ..Origin::default() };
    add(fresh.clone(), origin, file_name_of(path), None, None).await.map(|source| Some((source, size)))
}

/// 묶음이면 대화의 목록을, MD나 TXT이면 읽은 대화를 준다.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PickedChat {
    Bundle { name: String, listing: Listing },
    Source(Source),
}

/// 취소했으면 None이다.
#[tauri::command]
pub async fn pick_chat(
    window: WebviewWindow,
    fresh: State<'_, Fresh>,
    bundle: State<'_, Bundle>,
) -> Result<Option<PickedChat>, String> {
    let Some(path) = pick_file(window, "AI 대화 고르기", &CHAT_EXTENSIONS).await? else { return Ok(None) };
    let (extension, name, at) = (extension_of(&path), file_name_of(&path), path.display().to_string());
    if !CHAT_EXTENSIONS.contains(&extension.as_str()) {
        return Err("ChatGPT나 Claude의 내보내기 묶음(ZIP, JSON)과 MD, TXT 파일만 읽습니다.".into());
    }
    if !["zip", "json"].contains(&extension.as_str()) {
        let origin = Origin { from: From::File, format: "chat-text".into(), at, ..Origin::default() };
        return add(fresh, origin, name, None, Some(Chat::default())).await.map(|source| Some(PickedChat::Source(source)));
    }
    let asked = at.clone();
    let listing = apart(move || read::read_apart("chats", asked.as_bytes())).await?;
    *bundle.0.lock().unwrap() = at;
    Ok(Some(PickedChat::Bundle { name, listing }))
}

/// 목록에서 고른 대화 하나만 읽는다. 묶음은 보관하지 않는다.
#[tauri::command]
pub async fn read_chat(fresh: State<'_, Fresh>, bundle: State<'_, Bundle>, head: Head) -> Result<Source, String> {
    let path = bundle.0.lock().unwrap().clone();
    let origin = Origin { from: From::File, format: "chat".into(), at: path.clone(), ..Origin::default() };
    let wanted = serde_json::to_string(&Wanted { path, file: head.file, at: head.at }).map_err(|e| e.to_string())?;
    let chat = Chat { service: Some(head.service), time: head.time };
    add(fresh, origin, head.title, Some(wanted), Some(chat)).await
}

/// 읽은 세션이거나, 길어서 하나를 골라야 하는 범위들.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PickedSession {
    Source(Source),
    Long { title: String, parts: Vec<Part> },
}

/// 목록에서 고른 세션 하나만 읽는다. 원본의 자리는 자료에 적지 않으므로 다시 읽지 않는다.
#[tauri::command]
pub async fn read_session(
    fresh: State<'_, Fresh>,
    sessions: State<'_, Sessions>,
    id: String,
    part: Option<usize>,
) -> Result<PickedSession, String> {
    let wanted = sessions.wanted(&id, part)?;
    let Talk { title, service, time, parts, reading } = apart(move || read::read_apart("session", &wanted)).await?;
    let Some(reading) = reading else { return Ok(PickedSession::Long { title, parts }) };
    let origin = Origin { format: "session".into(), ..Origin::default() };
    let chat = Chat { service: Some(service), time: Some(time) };
    Ok(PickedSession::Source(new_source(&fresh, origin, &title, reading, Some(chat))))
}

#[tauri::command]
pub async fn paste_chat(fresh: State<'_, Fresh>, name: String, text: String) -> Result<Source, String> {
    let name = if name.trim().is_empty() { "붙여 넣은 대화".into() } else { name };
    let origin = Origin { format: "chat-text".into(), ..Origin::default() };
    add(fresh, origin, name, Some(text), Some(Chat::default())).await
}

#[tauri::command]
pub async fn fetch_source(fresh: State<'_, Fresh>, address: String) -> Result<Source, String> {
    let address = read::web_address(&address)?;
    // 물음표 뒤에는 열쇠나 개인정보가 붙기도 해 보낼 이름에는 넣지 않는다.
    let name = format!("{}{}", address.host_str().unwrap_or_default(), address.path().trim_end_matches('/'));
    let origin = Origin { from: From::Url, format: "url".into(), at: address.into(), ..Origin::default() };
    add(fresh, origin, name, None, None).await
}

/// `#` 제목이 있으면 절마다, 없으면 문단마다 나눈다.
#[tauri::command]
pub async fn paste_source(fresh: State<'_, Fresh>, name: String, text: String) -> Result<Source, String> {
    let name = if name.trim().is_empty() { "붙여 넣은 글".into() } else { name };
    let origin = Origin { format: if read::has_heading(&text) { "md" } else { "txt" }.into(), ..Origin::default() };
    add(fresh, origin, name, Some(text), None).await
}

/// 보관한 자료의 원본을 다시 읽는다. 사본은 바꾸지 않는다.
#[tauri::command]
pub async fn reread_source(app: AppHandle, topic: String, id: String) -> Result<Reading, String> {
    apart(move || {
        let origin = load(&app, &topic, &id)?.origin;
        // 원본의 자리를 모르거나 그 자리에 없으면 복사해 둔 원본을 읽는다.
        if let Some(copied) = origin.copied.as_ref().filter(|_| !Path::new(&origin.at).is_file()) {
            let dir = store::kept_dir(&app, ORIGINALS, &topic)?;
            return read::read_apart(&origin.format, &read_file(&dir.join(copied), Some(&dir))?);
        }
        read_origin(&origin, None)
    })
    .await
}

#[tauri::command(async)]
pub fn list_sources(app: AppHandle, topic: String) -> Result<Kept<Source>, String> {
    let Kept { items, problems } = all_sources(&app, &topic)?;
    Ok(Kept { items: items.into_iter().map(Source::brief).collect(), problems })
}

pub fn all_sources(app: &AppHandle, topic: &str) -> Result<Kept<Source>, String> {
    let mut kept: Kept<Source> = store::list_kept(&store::kept_dir(app, SOURCES, topic)?)?;
    for source in &mut kept.items {
        fill(app, topic, source)?;
    }
    Ok(kept)
}

/// 자료 하나를 고르지 않은 조각까지 모두 준다.
#[tauri::command(async)]
pub fn load_source(app: AppHandle, topic: String, id: String) -> Result<Source, String> {
    load(&app, &topic, &id)
}

/// 참조를 중단하거나 다시 참조한다. 보내도 된다는 확인은 어느 쪽이든 다시 받는다.
#[tauri::command(async)]
pub fn use_source(app: AppHandle, topic: String, id: String, using: bool) -> Result<Source, String> {
    let mut source = load(&app, &topic, &id)?;
    source.using = using;
    for piece in &mut source.pieces {
        piece.allowed.clear();
    }
    keep(&app, &topic, &mut source)?;
    Ok(source.brief())
}

/// 고친 글과 이름도 가린 뒤 저장하고, 저장한 것을 목록에 줄 때와 같이 돌려준다.
/// 바깥에서 바뀌었으면 덮어쓰지 않는다. force이면 사람이 화면의 것을 고른 것이라, 폴더에 있던 것을 사본으로 남기고 쓴다.
/// 보내도 된다는 확인은 화면에서 받지 않는다. 확인할 때와 보낼 내용이 같은 발췌에만 남긴다.
#[tauri::command(async)]
pub fn save_source(
    app: AppHandle,
    fresh: State<'_, Fresh>,
    topic: String,
    mut source: Source,
    copy: Option<bool>,
    force: bool,
) -> Result<Checked<Source>, String> {
    if source.partial {
        return Err("고른 조각만 든 자료라 저장하지 않았습니다. 자료를 다시 열어 주세요.".into());
    }
    let new = fresh.0.lock().unwrap().get(&source.id).cloned();
    let kept = if new.is_some() { None } else { Some(load(&app, &topic, &source.id)?) };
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
    source.origin = new.or(kept.as_ref().map(|old| old.origin.clone())).unwrap_or_default();
    if let Some(mut old) = kept.filter(|old| old.seen != source.seen) {
        let file = source_file(&app, &topic, &source.id)?;
        if !force {
            source.strip();
            return store::keep_copy(&file, &source).map(Checked::Conflict);
        }
        old.strip();
        store::keep_copy(&file, &old)?;
    }
    if copy == Some(true) {
        copy_original(&app, &topic, &mut source)?;
    }
    keep(&app, &topic, &mut source)?;
    fresh.0.lock().unwrap().remove(&source.id);
    Ok(Checked::Ok(source.brief()))
}

/// 화면에 보인 발췌 하나. 보관한 것과 견주어 같을 때만 보내도 된다고 적는다.
#[derive(Deserialize)]
pub struct Seen {
    source: String,
    piece: String,
    name: String,
    place: String,
    text: String,
    #[serde(default)]
    who: Option<Who>,
}

/// 사람이 「질문에 활용하기」를 눌렀을 때만 부른다. 고친 뒤의 목록을 돌려준다.
#[tauri::command(async)]
pub fn allow_sources(app: AppHandle, topic: String, ai: Ai, seen: Vec<Seen>) -> Result<Vec<Source>, String> {
    let Kept { items: mut sources, .. } = all_sources(&app, &topic)?;
    let seen: HashMap<(&str, &str), &Seen> =
        seen.iter().map(|seen| ((seen.source.as_str(), seen.piece.as_str()), seen)).collect();
    let (mut matched, mut changed) = (0, Vec::new());
    for (n, source) in sources.iter_mut().enumerate().filter(|(_, source)| source.using && source.blocked.is_none()) {
        let before = matched;
        for piece in source.pieces.iter_mut().filter(|piece| piece.picked) {
            let shown = seen.get(&(source.id.as_str(), piece.id.as_str()));
            if shown.is_some_and(|seen| source.alias == seen.name && piece.shown() == (&seen.place, &seen.text, seen.who)) {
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
        keep(&app, &topic, &mut sources[n])?;
    }
    Ok(sources.into_iter().map(Source::brief).collect())
}

/// 관련된 발췌로 한 번에 보일 개수.
const RELATED: Budget = Budget { chars: usize::MAX, pieces: 60 };

/// 참조하는 모든 자료에서 about과 낱말이 겹치는 조각의 번호. 자료의 번호마다 담는다. AI를 부르지 않고, 고르지도 않는다.
#[tauri::command(async)]
pub fn related_pieces(app: AppHandle, topic: String, about: String) -> Result<HashMap<String, Vec<String>>, String> {
    if topic_terms(&about).is_empty() {
        return Err("찾을 낱말을 두 글자 이상으로 적어 주세요.".into());
    }
    let (mut passages, mut ids) = (Vec::new(), Vec::new());
    let sources = all_sources(&app, &topic)?.items;
    for source in sources.iter().filter(|source| source.using && source.chat.is_none() && source.blocked.is_none()) {
        for piece in &source.pieces {
            passages.push(source.passage(piece));
            ids.push(&piece.id);
        }
    }
    let mut found: HashMap<String, Vec<String>> = HashMap::new();
    for n in evidence::related(&passages, &[(&about, 1.0)], &RELATED) {
        found.entry(passages[n].source.clone()).or_default().push(ids[n].clone());
    }
    Ok(found)
}

/// 자료 가운데 이 AI로 보내도 된다고 확인한 발췌. 가져온 대화는 넣지 않는다. 부를 때마다 사본을 다시 읽고 원본의 자리도 다시 보아, 참조 중단과 삭제가 바로 듣는다.
pub fn allowed(app: &AppHandle, topic: &str, ai: Ai) -> Result<Vec<Passage>, String> {
    let Kept { items: sources, problems } = all_sources(app, topic)?;
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    let mut passages = Vec::new();
    for source in sources.iter().filter(|source| source.using && source.chat.is_none() && source.blocked.is_none()) {
        for piece in source.pieces.iter().filter(|piece| piece.picked && piece.allowed.contains(&ai)) {
            passages.push(source.passage(piece));
        }
    }
    Ok(passages)
}

/// 가져온 대화 하나에서 고른 발화. ai가 있으면 그 AI로 보내도 된다고 확인한 것만 준다. 참조를 중단했으면 비어 있다.
pub fn chat_passages(app: &AppHandle, topic: &str, id: &str, ai: Option<Ai>) -> Result<Vec<Passage>, String> {
    let chat = load(app, topic, id)?;
    if let Some(reason) = chat.origin.blocked() {
        return Err(format!("{reason} 그래서 이 대화도 보내지 않습니다."));
    }
    let sent = chat.pieces.iter().filter(|piece| chat.using && piece.picked && ai.is_none_or(|ai| piece.allowed.contains(&ai)));
    Ok(sent.map(|piece| chat.passage(piece)).collect())
}

/// 사본과 작업 폴더에 복사한 원본만 지운다. 원래 자리의 원본, 대화, 보드는 그대로다. 가져온 대화이면 그 정리도 지운다.
/// 화면이 읽은 뒤로 바깥에서 바뀌었으면 지우지 않는다.
#[tauri::command(async)]
pub fn delete_source(app: AppHandle, topic: String, id: String, seen: String) -> Result<(), String> {
    let source = load(&app, &topic, &id)?;
    if source.seen != seen {
        return Err("다른 곳에서 바뀐 자료라 지우지 않았습니다. 바뀐 내용을 다시 읽었으니 확인한 뒤 다시 지워 주세요.".into());
    }
    if let Some(copied) = source.origin.copied {
        store::remove_kept(&store::kept_dir(&app, ORIGINALS, &topic)?.join(copied))?;
    }
    for folder in [CONSENT, PLACES] {
        store::remove_kept(&store::kept_file(&app, folder, &topic, &id)?)?;
    }
    store::remove_kept(&store::kept_file(&app, DIGESTS, &topic, &id)?)?;
    store::remove_kept(&source_file(&app, &topic, &id)?)
}

/// 고친 발췌를 화면에 보이기 전에 가린다.
#[tauri::command]
pub fn hide_in(texts: Vec<String>) -> Vec<String> {
    texts.iter().map(|text| hide_secrets(text)).collect()
}

/// text는 원본에서 읽지 않고 그대로 넘길 글이다.
async fn add(
    fresh: State<'_, Fresh>,
    origin: Origin,
    name: String,
    text: Option<String>,
    chat: Option<Chat>,
) -> Result<Source, String> {
    let asked = origin.clone();
    let reading = apart(move || read_origin(&asked, text)).await?;
    Ok(new_source(&fresh, origin, &name, reading, chat))
}

/// 읽은 것을 아직 보관하지 않은 자료로 만들고 원본의 자리를 기억한다.
pub fn new_source(fresh: &Fresh, origin: Origin, name: &str, reading: Reading, chat: Option<Chat>) -> Source {
    let Reading { pieces, notes } = reading;
    let read_at = now_millis();
    let mut waiting = fresh.0.lock().unwrap();
    // 한꺼번에 여러 개를 만들어도 번호가 겹치지 않게 한다.
    let id = (read_at..).map(|n| format!("s{n}")).find(|id| !waiting.contains_key(id)).unwrap();
    waiting.insert(id.clone(), origin.clone());
    let pieces = pieces.into_iter().enumerate().map(|(n, piece)| Excerpt {
        id: format!("p{}", n + 1),
        kind: piece.kind,
        place: piece.place,
        text: piece.text,
        // 노트북의 설명 셀과 대화의 발화만 미리 골라 둔다. 사람이 확인하기 전에는 보관하지 않는다.
        picked: piece.kind == Kind::Note || piece.who.is_some(),
        edit: None,
        allowed: Vec::new(),
        who: piece.who,
    });
    let pieces: Vec<Excerpt> = pieces.collect();
    let total = pieces.len();
    Source { id, origin, alias: name_for(name), using: true, read_at, notes, pieces, chat, blocked: None, total, partial: false, copyable: None, seen: String::new() }
}

pub fn read_origin(origin: &Origin, text: Option<String>) -> Result<Reading, String> {
    let input = match (text, &origin.from) {
        (Some(text), _) => text.into_bytes(),
        (None, From::File) if !Path::new(&origin.at).is_absolute() => {
            return Err("이 컴퓨터에서는 원본이 있는 자리를 모릅니다. 원본을 다시 고르면 새 자료로 넣을 수 있습니다.".into())
        }
        (None, From::File) => read_file(Path::new(&origin.at), origin.folder.as_ref().map(|folder| Path::new(&folder.root)))?,
        (None, From::Url) => origin.at.clone().into_bytes(),
        (None, From::Paste) => return Err("붙여 넣은 글은 다시 읽을 원본이 없습니다.".into()),
    };
    read::read_apart(&origin.format, &input)
}

/// 등록한 폴더의 MD를 나누지 않은 글 그대로 읽는다. 가리기는 부른 쪽이 한다.
pub fn read_whole(path: &Path, root: &Path) -> Result<String, String> {
    read::read_apart("whole", &read_file(path, Some(root))?)
}

fn read_file(path: &Path, root: Option<&Path>) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let file = guard::open(path, root)?;
    file.take(read::MAX_FILE + 1).read_to_end(&mut bytes).map_err(|e| guard::explain(path, &e))?;
    if bytes.len() as u64 > read::MAX_FILE {
        return Err(format!("파일이 커서 읽지 못했습니다. {}MB까지 읽습니다.", read::MAX_FILE / 1024 / 1024));
    }
    Ok(bytes)
}

pub fn name_for(name: &str) -> String {
    crate::ai::tidy(&hide_secrets(name), MAX_NAME)
}

/// 자료를 작업 폴더에 쓴다. 확인과 절대 경로는 떼어 이 컴퓨터에만 둔다.
/// 확인은 글의 해시와 함께 적으므로, 둘 사이에 꺼져도 확인하지 않은 글이 확인한 것이 되지 않는다.
pub fn keep(app: &AppHandle, topic: &str, source: &mut Source) -> Result<(), String> {
    let origin = source.origin.clone();
    if matches!(origin.from, From::File) && Path::new(&origin.at).is_absolute() {
        let spot = Spot { at: origin.at.clone(), root: origin.folder.as_ref().map(|folder| folder.root.clone()) };
        store::save(&store::kept_file(app, PLACES, topic, &source.id)?, &spot)?;
        source.origin.inside = inside(app, topic, Path::new(&origin.at))?;
    }
    let mut permits: HashMap<String, Permit> = HashMap::new();
    for n in 0..source.pieces.len() {
        let ais = std::mem::take(&mut source.pieces[n].allowed);
        if !ais.is_empty() {
            permits.insert(source.pieces[n].id.clone(), Permit::new(&source.seal(&source.pieces[n]), ais));
        }
    }
    source.strip();
    store::save(&store::kept_file(app, CONSENT, topic, &source.id)?, &permits)?;
    store::save(&source_file(app, topic, &source.id)?, source)?;
    fill(app, topic, source)
}

/// 떼어 둔 것을 되돌린다. 작업 폴더에 적힌 경로는 믿지 않고 이름만 쓴다.
fn fill(app: &AppHandle, topic: &str, source: &mut Source) -> Result<(), String> {
    source.seen.clear();
    source.seen = store::mark(source);
    if matches!(source.origin.from, From::File) {
        let spot: Option<Spot> = store::load_kept(&store::kept_file(app, PLACES, topic, &source.id)?)?;
        let path = source.origin.folder.take().map(|folder| folder.path).filter(|path| crate::folder::stays_inside(path));
        source.origin.inside = source.origin.inside.take().filter(|path| crate::folder::stays_inside(path));
        source.origin.at = file_name_of(Path::new(&source.origin.at));
        source.origin.copied = source.origin.copied.take().map(|name| file_name_of(Path::new(&name))).filter(|name| !name.is_empty());
        if let Some(inside) = &source.origin.inside {
            let root = workspace::folder(app, topic)?.display().to_string();
            source.origin.at = crate::folder::place(&root, inside).display().to_string();
            source.origin.folder = Some(InFolder { root, path: inside.clone() });
        } else if let Some(Spot { at, root }) = spot {
            source.origin.at = at;
            source.origin.folder = root.zip(path).map(|(root, path)| InFolder { root, path });
        }
    }
    let permits: HashMap<String, Permit> = store::load_kept(&store::kept_file(app, CONSENT, topic, &source.id)?)?.unwrap_or_default();
    for n in 0..source.pieces.len() {
        let seal = source.seal(&source.pieces[n]);
        source.pieces[n].allowed = permits.get(&source.pieces[n].id).map(|permit| permit.ais(&seal)).unwrap_or_default();
    }
    source.blocked = source.origin.blocked();
    source.total = source.pieces.len();
    Ok(())
}

/// 링크를 푼 자리. 없으면 None이다.
fn real(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).map(|real| guard::plain(&real)).ok()
}

/// 작업 폴더 안에 있던 파일이면 그 폴더 기준의 상대 경로. `/`로 나눈다.
fn inside(app: &AppHandle, topic: &str, path: &Path) -> Result<Option<String>, String> {
    let (Some(root), Some(file)) = (real(&workspace::folder(app, topic)?), real(path)) else { return Ok(None) };
    let names = file.strip_prefix(&root).ok().and_then(|rest| rest.iter().map(|name| name.to_str()).collect::<Option<Vec<_>>>());
    Ok(names.map(|names| names.join("/")))
}

/// 원본을 작업 폴더에 복사한다. 이미 그 안에 있는 파일이면 복사하지 않는다. 한도는 읽을 때와 같다.
fn copy_original(app: &AppHandle, topic: &str, source: &mut Source) -> Result<(), String> {
    let at = PathBuf::from(&source.origin.at);
    if !matches!(source.origin.from, From::File) || inside(app, topic, &at)?.is_some() {
        return Ok(());
    }
    let extension = extension_of(&at);
    let name = format!("{}-{}.{extension}", source.id, workspace::folder_name(&at.file_stem().unwrap_or_default().to_string_lossy()));
    let bytes = read_file(&at, None).map_err(|e| format!("원본을 복사하지 못했습니다. {e}"))?;
    store::save_bytes(&store::kept_dir(app, ORIGINALS, topic)?.join(&name), &bytes)?;
    source.origin.copied = Some(name);
    Ok(())
}

pub fn load(app: &AppHandle, topic: &str, id: &str) -> Result<Source, String> {
    let mut source: Source = store::load_kept(&source_file(app, topic, id)?)?.ok_or("보관한 사본이 없습니다.")?;
    fill(app, topic, &mut source)?;
    Ok(source)
}

fn source_file(app: &AppHandle, topic: &str, id: &str) -> Result<PathBuf, String> {
    store::kept_file(app, SOURCES, topic, id)
}

pub fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub async fn apart<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 저장한 파일에는 이 컴퓨터의 경로와 확인이 없고, 다시 읽은 표시가 저장할 때의 표시와 같다.
    #[test]
    fn a_kept_source_reads_back_with_the_same_mark_and_no_local_paths() {
        let mut source: Source = serde_json::from_value(serde_json::json!({
            "id": "s1", "alias": "자료", "using": true, "read_at": 1, "seen": "꾸민 표시",
            "origin": { "from": "file", "format": "md", "at": if cfg!(windows) { "C:\\집\\글.md" } else { "/집/글.md" }, "folder": { "root": "/집", "path": "글.md" } },
            "pieces": [{ "id": "p1", "kind": "text", "place": "1줄", "text": "글", "picked": true, "allowed": ["Codex"] }],
        })).unwrap();
        source.total = 1;
        source.strip();
        let text = serde_json::to_string_pretty(&source).unwrap();
        let back: Source = serde_json::from_str(&text).unwrap();
        assert!(!text.contains("집") && !text.contains("Codex") && !text.contains("seen"), "{text}");
        assert_eq!(store::mark(&back), store::mark(&source));
    }
}
