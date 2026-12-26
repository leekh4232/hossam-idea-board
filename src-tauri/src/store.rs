//! 주제와 설정의 형식, JSON 파일을 안전하게 읽고 쓰는 방법. 주제를 작업 폴더에 나눠 담는 일은 workspace.rs가 한다.

use crate::ai::Ai;
use crate::read::Who;
use crate::source;
use crate::workspace;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

/// 앞 버전이 주제를 두던 자리. 지금은 작업 폴더로 복사할 때와 앞 버전 형식으로 저장할 때만 쓴다.
pub const TOPICS: &str = "topics";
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

/// 가져온 대화에서 고른 글의 표시. 사람이 글을 고쳐도 남아, 과거의 AI 제안이 내 생각으로 바뀌지 않는다.
#[derive(Serialize, Deserialize)]
pub struct Imported {
    who: Who,
    /// 대화의 번호와 제목, 원문의 위치.
    chat: String,
    name: String,
    places: Vec<String>,
    /// 보내도 된다고 사람이 확인한 AI. 작업 폴더에는 적지 않고 이 컴퓨터에만 따로 둔다.
    #[serde(default)]
    allowed: Vec<Ai>,
}

#[derive(Serialize, Deserialize)]
pub struct Item {
    id: String,
    text: String,
    pinned: bool,
    #[serde(default)]
    ai: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported: Option<Imported>,
    /// 그룹 바로 아래가 0. 뒤에 이어지는 더 깊은 글이 이 글의 하위다.
    /// 글 안에 글을 넣지 않는다. serde_json은 128겹까지만 읽어, 깊게 쌓은 보드를 열지 못하게 된다.
    #[serde(default, skip_serializing_if = "is_default")]
    depth: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    folded: bool,
    /// 그룹이었다가 다른 글의 하위가 된 것이면 그 이름을 지은 쪽.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    named_by: Option<NamedBy>,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Serialize, Deserialize)]
pub struct PendingItem {
    id: String,
    text: String,
    #[serde(default)]
    ai: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported: Option<Imported>,
}

#[derive(Serialize, Deserialize)]
pub struct Group {
    id: String,
    name: String,
    named_by: NamedBy,
    color: u8,
    note: Note,
    map: MapPlace,
    #[serde(default, skip_serializing_if = "is_default")]
    folded: bool,
    items: Vec<Item>,
}

/// 질문을 만들 때 보낸 발췌 하나. 근거로 든 것이면 그때 보낸 글도 있어, 사본을 지운 뒤에도 뜻이 통한다.
#[derive(Clone, Serialize, Deserialize)]
pub struct SentPiece {
    /// 자료의 번호. 없으면 어느 자료였는지 모르는 것으로 본다.
    #[serde(default)]
    pub source: String,
    pub name: String,
    pub place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// 질문을 만들 때 보낸 자료. kept는 그때 보내도 된다고 확인해 둔 발췌의 전체 개수다.
#[derive(Clone, Serialize, Deserialize)]
pub struct Material {
    pub kept: usize,
    pub sent: Vec<SentPiece>,
}

#[derive(Serialize, Deserialize)]
pub struct Choice {
    pub question: String,
    pub hints: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<Material>,
}

#[derive(Serialize, Deserialize)]
pub struct Ask {
    pub reflect: String,
    pub question: String,
    pub hints: Vec<String>,
    pub others: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<Material>,
    /// 차례를 기다렸다가 묻는 질문의 표시. 지난 작업의 번호이거나, 미뤄 둔 원래 질문이면 "later"다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<String>,
}

/// 참고하기로 고른 지난 작업. 화면에 보인 글을 그대로 담아 그대로 보낸다.
#[derive(Serialize, Deserialize)]
pub struct PastWork {
    id: String,
    title: String,
    from: String,
    lines: Vec<String>,
    /// 아직 이 작업에서 질문을 받지 않았으면 true다.
    fresh: bool,
}

#[derive(Serialize, Deserialize)]
pub struct TurnNote {
    id: String,
    text: String,
    group: String,
}

#[derive(Serialize, Deserialize)]
pub struct Turn {
    pub id: String,
    pub ask: Ask,
    pub answer: String,
    pub done: bool,
    pub notes: Vec<TurnNote>,
}

#[derive(Serialize, Deserialize)]
pub struct Talk {
    pub topic: String,
    pub skipped: Vec<String>,
    /// 자료를 근거로 한 것이라, 그 자료를 보내는 동안만 AI에 알려 줄 넘긴 질문.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_sourced: Vec<Choice>,
    pub turns: Vec<Turn>,
    pub now: Option<Ask>,
    #[serde(default)]
    pub past: Vec<PastWork>,
    #[serde(default)]
    pub queue: Vec<Ask>,
}

/// 기본값이 있는 칸은 첫 앱의 board.json에 없던 것이다.
#[derive(Serialize, Deserialize)]
pub struct Topic {
    pub title: String,
    pub skin: String,
    pub groups: Vec<Group>,
    pub pending: Vec<PendingItem>,
    #[serde(default)]
    pub calls: u32,
    #[serde(default)]
    pub draft: String,
    #[serde(default)]
    pub talk: Option<Talk>,
}

impl Topic {
    pub fn blank(title: &str) -> Self {
        Topic { title: title.into(), skin: "studio".into(), groups: Vec::new(), pending: Vec::new(), calls: 0, draft: String::new(), talk: None }
    }

    /// 앞 버전의 앱이 저장하면 잃을 것이 있으면 true다.
    pub fn is_deep(&self) -> bool {
        self.groups.iter().flat_map(|group| &group.items).any(|item| item.depth > 0 || item.named_by.is_some())
    }

    /// 목록에서 찾을 때 볼 글. 제목, 그룹 이름, 글, 대화의 질문과 답이다.
    pub fn text(&self) -> String {
        let groups = self.groups.iter().flat_map(|group| {
            [&group.name].into_iter().chain(group.items.iter().map(|item| &item.text))
        });
        let turns = self.talk.iter().flat_map(|talk| &talk.turns);
        let said = turns.flat_map(|turn| [&turn.ask.question, &turn.answer]);
        let texts = [&self.title].into_iter().chain(groups).chain(self.pending.iter().map(|item| &item.text)).chain(said);
        texts.map(String::as_str).collect::<Vec<_>>().join("\n")
    }

    fn imported(&mut self) -> impl Iterator<Item = (&String, &String, &mut Imported)> {
        let items = self.groups.iter_mut().flat_map(|group| &mut group.items).map(|item| (&item.id, &item.text, &mut item.imported));
        let pending = self.pending.iter_mut().map(|item| (&item.id, &item.text, &mut item.imported));
        items.chain(pending).filter_map(|(id, text, imported)| Some((id, text, imported.as_mut()?)))
    }

    /// 가져온 글을 보내도 된다는 확인을 떼어 낸다.
    pub fn take_permits(&mut self) -> HashMap<String, Permit> {
        let taken = self.imported().map(|(id, text, imported)| {
            let ais = std::mem::take(&mut imported.allowed);
            (id.clone(), Permit::new(&imported.parts(text), ais))
        });
        taken.filter(|(_, permit)| !permit.ais.is_empty()).collect()
    }

    /// 떼어 둔 확인을 되돌린다. 확인한 뒤에 글이 바깥에서 바뀌었으면 되돌리지 않는다.
    pub fn give_permits(&mut self, permits: &HashMap<String, Permit>) {
        for (id, text, imported) in self.imported() {
            imported.allowed = permits.get(id).map(|permit| permit.ais(&imported.parts(text))).unwrap_or_default();
        }
    }
}

impl Imported {
    fn parts(&self, text: &str) -> Vec<String> {
        let who = format!("{:?}", self.who);
        [text.to_string(), who, self.chat.clone(), self.name.clone()].into_iter().chain(self.places.clone()).collect()
    }
}

/// 이 글을 이 AI로 보내도 된다고 사람이 확인한 기록. 글은 해시로만 적는다.
/// 작업 폴더는 남이 준 것일 수도 있어, 확인은 그 안에 두지 않고 앱 데이터 폴더에 둔다.
#[derive(Serialize, Deserialize)]
pub struct Permit {
    hash: String,
    ais: Vec<Ai>,
}

impl Permit {
    pub fn new(parts: &[String], ais: Vec<Ai>) -> Self {
        Permit { hash: hash_parts(parts), ais }
    }

    /// 확인한 그대로일 때만 그 AI들을 준다.
    pub fn ais(&self, parts: &[String]) -> Vec<Ai> {
        if self.hash == hash_parts(parts) { self.ais.clone() } else { Vec::new() }
    }
}

/// 조각의 경계가 다르면 다른 값이 되도록 길이도 함께 넣는다.
fn hash_parts(parts: &[String]) -> String {
    hash(parts.iter().flat_map(|part| [part.len().to_string(), ":".into(), part.clone()]).collect::<String>().as_bytes())
}

pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum When {
    Auto,
    Button,
    Each,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum View {
    #[default]
    Note,
    Map,
}

/// 기본값이 있는 칸은 앞 버전의 settings.json에 없던 것이다.
#[derive(Serialize, Deserialize)]
pub struct Settings {
    when: When,
    ai: Ai,
    /// 화면이 모르는 이름이면 기본 스킨을 쓴다.
    #[serde(default)]
    skin: String,
    #[serde(default)]
    view: View,
    /// Claude Code를 사용자가 해 둔 API 키로 부른다. 키는 적지 않는다.
    #[serde(default)]
    api_key: bool,
}

/// 읽지 못하면 끈 것으로 보지 않고 실패한다. 켠 사람의 글이 말없이 구독으로 가지 않게 한다.
pub fn uses_api_key(app: &AppHandle) -> Result<bool, String> {
    api_key_in(&data_file(app, SETTINGS)?)
}

fn api_key_in(path: &Path) -> Result<bool, String> {
    let failed = |e: String| format!("「API 키 사용」 설정을 읽지 못했습니다. {e}");
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(|settings: Settings| settings.api_key).map_err(|e| failed(e.to_string())),
        // 읽을 수 없어 이름을 바꿔 보존한 뒤로 아직 새로 저장하지 않았다.
        Err(e) if e.kind() == ErrorKind::NotFound && kept_aside(path).is_some() => {
            Err(failed("저장된 설정이 깨져 켜 두었는지 알 수 없습니다. 앱을 다시 켜면 어느 쪽으로 부를지 묻습니다.".into()))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(failed(e.to_string())),
    }
}

#[derive(Serialize)]
pub struct Loaded<T> {
    pub data: Option<T>,
    /// 읽을 수 없어 따로 보존한 파일의 경로.
    pub kept: Option<String>,
}

/// 첫 앱의 board.json을 주제 하나로 옮긴다. 읽을 수 없어 따로 보존했으면 그 경로를 돌려준다.
/// 주제의 번호를 원본의 수정 시각으로 지어, 옮기다가 꺼져도 다시 켤 때 같은 주제가 두 번 생기지 않는다.
#[tauri::command(async)]
pub fn move_old_board(app: AppHandle) -> Result<Option<String>, String> {
    let old = data_file(&app, "board.json")?;
    let Loaded { data, kept } = load::<Topic>(&old)?;
    let Some(topic) = data else { return Ok(kept) };
    let move_file = || -> Result<(), String> {
        let millis = modified_millis(&old).map_err(|e| e.to_string())?;
        let new = topic_file(&app, &format!("board-{millis}"))?;
        if !new.try_exists().map_err(|e| e.to_string())? {
            save(&new, &topic)?;
        }
        fs::rename(&old, old.with_extension(format!("moved-{millis}.json"))).map_err(|e| e.to_string())
    };
    move_file().map_err(|e| format!("{}: {e}", old.display()))?;
    Ok(None)
}

#[tauri::command(async)]
pub fn load_settings(app: AppHandle) -> Result<Loaded<Settings>, String> {
    let path = data_file(&app, SETTINGS)?;
    path.parent().into_iter().for_each(sweep);
    let Loaded { data, kept } = load(&path)?;
    // 깨진 설정을 보존한 뒤로 아직 새로 저장하지 않았으면 다시 켜도 알린다.
    let kept = kept.or_else(|| kept_aside(&path).filter(|_| data.is_none()).map(|kept| kept.display().to_string()));
    Ok(Loaded { data, kept })
}

#[tauri::command(async)]
pub fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    save(&data_file(&app, SETTINGS)?, &settings)
}

pub fn data_file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(dir.join(name))
}

/// 앞 버전 형식의 주제 파일.
pub fn topic_file(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    if !is_id(id) {
        return Err(format!("주제 번호가 올바르지 않습니다. {id}"));
    }
    Ok(data_file(app, TOPICS)?.join(format!("{id}.json")))
}

/// 번호가 파일 이름이 되므로 폴더를 벗어날 글자를 막는다. 점이 없어 따로 보존한 파일도 걸러진다.
pub fn is_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn modified_millis(path: &Path) -> std::io::Result<u64> {
    let modified = fs::metadata(path)?.modified()?;
    Ok(modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64)
}

/// 앱이 쓰는 파일 하나의 한도. 자료는 100만 자, 고친 발췌를 모두 더해도 이보다 한참 작다.
pub const MAX_FILE: u64 = 128 * 1024 * 1024;

/// 작업 폴더는 남이 준 것일 수도 있어, 끝없는 파일이나 파이프에 걸려 멈추지 않게 읽는다.
pub fn read(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::other("파일이 아니라 읽지 않았습니다."));
    }
    let mut bytes = Vec::new();
    if meta.len() <= max {
        File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    }
    if meta.len().max(bytes.len() as u64) > max {
        return Err(io::Error::other(format!("{}MB보다 커서 읽지 않았습니다.", max.div_ceil(1024 * 1024))));
    }
    Ok(bytes)
}

/// 읽을 수 없는 내용이면 덮어쓰지 않도록 이름을 바꿔 보존한다.
pub fn load<T: DeserializeOwned>(path: &Path) -> Result<Loaded<T>, String> {
    let bytes = match read(path, MAX_FILE) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(Loaded { data: None, kept: None })
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    match serde_json::from_slice(&bytes) {
        Ok(data) => Ok(Loaded { data: Some(data), kept: None }),
        Err(_) => {
            let kept = keep_aside(path).map_err(|e| format!("{}: {e}", path.display()))?;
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

/// 읽을 수 없어 이름을 바꿔 보존한 것이 있으면 그 자리다.
pub fn kept_aside(path: &Path) -> Option<PathBuf> {
    let start = format!("{}.unreadable-", path.file_stem().unwrap_or_default().to_string_lossy());
    let entries = path.parent().and_then(|dir| fs::read_dir(dir).ok()).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&start))).max()
}

/// 임시 파일에 다 쓴 뒤 바꿔치기해, 쓰다가 꺼져도 이전 파일이 온전히 남는다.
pub fn save(path: &Path, data: &impl Serialize) -> Result<(), String> {
    save_bytes(path, &serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?)
}

pub fn save_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // 이름을 미리 알 수 있으면 그 자리에 둔 링크를 따라 폴더 밖의 파일을 덮어쓸 수 있다.
        let mut temp = path.as_os_str().to_owned();
        temp.push(format!(".{:016x}{TEMP}", RandomState::new().build_hasher().finish()));
        let mut file = File::create_new(&temp)?;
        let done = file.write_all(bytes).and_then(|_| file.sync_all());
        drop(file);
        done.and_then(|_| fs::rename(&temp, path)).inspect_err(|_| drop(fs::remove_file(&temp)))
    };
    // 동기화 프로그램이나 백신이 파일을 잠깐 잡고 있을 수 있어 1초 안에서 다시 쓴다.
    let mut written = write();
    for _ in 0..4 {
        if written.is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(200));
        written = write();
    }
    written.map_err(|e| format!("{}: {e}", path.display()))
}

const TEMP: &str = ".tmp";

/// 쓰다가 꺼져 남은 임시 파일을 치운다. 다른 컴퓨터에서 쓰는 중인 것일 수 있어 하루가 지난 것만 지운다.
pub fn sweep(dir: &Path) {
    let ours = |name: &str| {
        name.strip_suffix(TEMP).and_then(|name| name.rsplit_once('.')).is_some_and(|(_, id)| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let age = entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|at| at.elapsed().ok());
        if entry.file_name().to_str().is_some_and(ours) && age.is_some_and(|age| age > Duration::from_secs(24 * 60 * 60)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/* ---------- 주제마다 따로 두는 것 ---------- */

/// 작업 폴더가 아니라 이 컴퓨터의 앱 데이터 폴더에 두는 것. 절대 경로와 보내도 된다는 확인, 등록하기 전의 글이다.
pub const FOLDERS: &str = "folders";
pub const CONSENT: &str = "consent";
pub const PLACES: &str = "places";
pub const TYPING: &str = "typing";

#[derive(Serialize)]
pub struct Kept<T> {
    pub items: Vec<T>,
    pub problems: Vec<String>,
}

pub fn kept_dir(app: &AppHandle, folder: &str, topic: &str) -> Result<PathBuf, String> {
    if !is_id(topic) {
        return Err(format!("주제 번호가 올바르지 않습니다. {topic}"));
    }
    if [FOLDERS, CONSENT, PLACES, TYPING].contains(&folder) {
        return Ok(data_file(app, folder)?.join(topic));
    }
    Ok(workspace::inner(app, topic)?.join(folder))
}

pub fn kept_file(app: &AppHandle, folder: &str, topic: &str, id: &str) -> Result<PathBuf, String> {
    if !is_id(id) {
        return Err(format!("보관한 파일의 번호가 올바르지 않습니다. {id}"));
    }
    Ok(kept_dir(app, folder, topic)?.join(format!("{id}.json")))
}

pub fn load_kept<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let Loaded { data, kept } = load(path)?;
    match kept {
        Some(kept) => Err(format!("보관한 파일 하나를 읽을 수 없어 따로 보존했습니다. {kept}")),
        None => Ok(data),
    }
}

/// 번호의 차례로 돌려준다. 번호는 만든 시각으로 시작하므로 넣은 차례가 된다.
pub fn list_kept<T: DeserializeOwned>(dir: &Path) -> Result<Kept<T>, String> {
    let Kept { items, problems } = list_named(dir)?;
    Ok(Kept { items: items.into_iter().map(|(_, item)| item).collect(), problems })
}

/// 파일 이름의 번호와 함께 준다.
pub fn list_named<T: DeserializeOwned>(dir: &Path) -> Result<Kept<(String, T)>, String> {
    let mut list = Kept { items: Vec::new(), problems: Vec::new() };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(list),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let Some(id) = name.strip_suffix(".json").filter(|id| is_id(id)) else { continue };
        match load_kept(&path) {
            Ok(item) => list.items.extend(item.map(|item| (id.to_string(), item))),
            Err(problem) => list.problems.push(problem),
        }
    }
    Ok(list)
}

/// 화면이 읽은 뒤로 폴더의 것이 바뀌었는지 견주는 표시. 화면은 받은 것을 그대로 돌려주고, 파일에는 적지 않는다.
pub fn mark(data: &impl Serialize) -> String {
    hash(&serde_json::to_vec(data).unwrap_or_default())
}

/// 저장한 결과. 바깥에서도 바뀌었으면 덮어쓰지 않고, 화면의 것을 이 이름으로 옆에 두었다.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Checked<T> {
    Ok(T),
    Conflict(String),
}

/// 같은 자리에 사본으로 남긴다. 이름에 점이 있어 목록에는 나오지 않는다. `idea-board/` 아래의 이름을 준다.
pub fn keep_copy(path: &Path, data: &impl Serialize) -> Result<String, String> {
    let mut copies = (source::now_millis()..).map(|millis| path.with_extension(format!("conflict-{millis}.json")));
    let copy = copies.find(|copy| !copy.exists()).unwrap();
    save(&copy, data)?;
    let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let dir = path.parent().map(name).filter(|dir| dir != workspace::INNER);
    Ok(dir.into_iter().chain([name(&copy)]).collect::<Vec<_>>().join("/"))
}

pub fn remove_kept(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// 0.0.9가 만든 작업 폴더의 파일. 0.0.9의 코드로 지어낸 대화를 저장한 것이다.
#[cfg(test)]
pub fn made_by_0_0_9(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/0.0.9").join(workspace::INNER).join(name)
}

/// 0.0.9의 파일을 읽어 다시 저장해도 글자까지 같은지 본다. 같으면 0.0.9도 이 버전이 저장한 것을 연다.
#[cfg(test)]
pub fn assert_unchanged<T: Serialize + DeserializeOwned>(name: &str) {
    let old = made_by_0_0_9(name);
    let data: T = load_kept(&old).unwrap().unwrap();
    assert_eq!(serde_json::to_string_pretty(&data).unwrap(), fs::read_to_string(old).unwrap(), "{name}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_setting_does_not_quietly_turn_the_api_key_off() {
        let path = std::env::temp_dir().join(format!("hossam-settings-{}", std::process::id())).join(SETTINGS);
        let none = api_key_in(&path);
        save_bytes(&path, "{ 깨짐".as_bytes()).unwrap();
        let broken = api_key_in(&path);
        let kept = load::<Settings>(&path).unwrap().kept.is_some();
        let aside = api_key_in(&path);
        save_bytes(&path, br#"{"when":"auto","ai":"Claude Code","api_key":true}"#).unwrap();
        let again = api_key_in(&path);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        assert_eq!((none, broken.is_err(), kept, aside.is_err(), again), (Ok(false), true, true, true, Ok(true)));
    }

    #[test]
    fn a_copy_beside_does_not_show_up_in_the_list() {
        let dir = std::env::temp_dir().join(format!("hossam-copy-{}", std::process::id())).join("sources");
        save(&dir.join("s1.json"), &"폴더의 것").unwrap();
        let name = keep_copy(&dir.join("s1.json"), &"화면의 것").unwrap();
        let listed: Vec<String> = list_kept(&dir).unwrap().items;
        let copied = fs::read_to_string(dir.parent().unwrap().join(&name)).unwrap();
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
        assert!(name.starts_with("sources/s1.conflict-"), "{name}");
        assert_eq!((listed, copied.as_str()), (vec!["폴더의 것".to_string()], "\"화면의 것\""));
    }

    #[test]
    fn files_of_0_0_9_are_kept_as_they_were() {
        assert_unchanged::<source::Source>("sources/s1.json");
        assert_unchanged::<crate::digest::Digest>("digests/s1.json");
        assert_unchanged::<crate::make::Draft>("drafts/d1.json");
    }
}
