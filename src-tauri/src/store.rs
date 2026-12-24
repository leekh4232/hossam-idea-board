//! 주제와 설정을 앱 데이터 폴더의 JSON으로 저장한다. 주제 하나가 파일 하나다.

use crate::ai::Ai;
use crate::read::Who;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::cmp::Reverse;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const TOPICS: &str = "topics";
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
struct Imported {
    who: Who,
    /// 대화의 번호와 제목, 원문의 위치.
    chat: String,
    name: String,
    places: Vec<String>,
    /// 보내도 된다고 사람이 확인한 AI.
    allowed: Vec<Ai>,
}

#[derive(Serialize, Deserialize)]
struct Item {
    id: String,
    text: String,
    pinned: bool,
    #[serde(default)]
    ai: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported: Option<Imported>,
}

#[derive(Serialize, Deserialize)]
struct PendingItem {
    id: String,
    text: String,
    #[serde(default)]
    ai: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported: Option<Imported>,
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
struct PastWork {
    id: String,
    title: String,
    from: String,
    lines: Vec<String>,
    /// 아직 이 작업에서 질문을 받지 않았으면 true다.
    fresh: bool,
}

#[derive(Serialize, Deserialize)]
struct TurnNote {
    id: String,
    text: String,
    group: String,
}

#[derive(Serialize, Deserialize)]
struct Turn {
    id: String,
    ask: Ask,
    answer: String,
    done: bool,
    notes: Vec<TurnNote>,
}

#[derive(Serialize, Deserialize)]
struct Talk {
    topic: String,
    skipped: Vec<String>,
    /// 자료를 근거로 한 것이라, 그 자료를 보내는 동안만 AI에 알려 줄 넘긴 질문.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    skipped_sourced: Vec<Choice>,
    turns: Vec<Turn>,
    now: Option<Ask>,
    #[serde(default)]
    past: Vec<PastWork>,
    #[serde(default)]
    queue: Vec<Ask>,
}

/// 기본값이 있는 칸은 첫 앱의 board.json에 없던 것이다.
#[derive(Serialize, Deserialize)]
pub struct Topic {
    title: String,
    skin: String,
    groups: Vec<Group>,
    pending: Vec<PendingItem>,
    #[serde(default)]
    calls: u32,
    #[serde(default)]
    draft: String,
    #[serde(default)]
    talk: Option<Talk>,
}

impl Topic {
    fn text(&self) -> String {
        let groups = self.groups.iter().flat_map(|group| {
            [&group.name].into_iter().chain(group.items.iter().map(|item| &item.text))
        });
        let turns = self.talk.iter().flat_map(|talk| &talk.turns);
        let said = turns.flat_map(|turn| [&turn.ask.question, &turn.answer]);
        let texts = groups.chain(self.pending.iter().map(|item| &item.text)).chain(said);
        texts.map(String::as_str).collect::<Vec<_>>().join("\n")
    }
}

#[derive(Serialize)]
struct Summary {
    id: String,
    title: String,
    answers: usize,
    modified: u64,
    /// 목록에서 찾을 때 쓸 그룹 이름, 글, 대화의 질문과 답.
    text: String,
}

#[derive(Serialize)]
pub struct TopicList {
    topics: Vec<Summary>,
    problems: Vec<String>,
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
pub fn list_topics(app: AppHandle) -> Result<TopicList, String> {
    let mut list = TopicList { topics: Vec::new(), problems: Vec::new() };
    let dir = data_file(&app, TOPICS)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(list),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let Some(id) = name.strip_suffix(".json").filter(|id| is_id(id)) else { continue };
        match load::<Topic>(&path) {
            Ok(Loaded { data: Some(topic), .. }) => list.topics.push(Summary {
                id: id.to_string(),
                text: topic.text(),
                title: topic.title,
                answers: topic.talk.map_or(0, |talk| talk.turns.len()),
                modified: modified_millis(&path).unwrap_or_default(),
            }),
            Ok(Loaded { kept, .. }) => list.problems.extend(kept.map(unreadable)),
            Err(e) => list.problems.push(format!("주제를 열지 못했습니다. {e}")),
        }
    }
    list.topics.sort_by_key(|topic| Reverse(topic.modified));
    Ok(list)
}

#[tauri::command(async)]
pub fn load_topic(app: AppHandle, id: String) -> Result<Topic, String> {
    let path = topic_file(&app, &id)?;
    let Loaded { data, kept } = load(&path)?;
    data.ok_or_else(|| match kept {
        Some(kept) => unreadable(kept),
        None => format!("주제 파일이 없습니다. {}", path.display()),
    })
}

#[tauri::command(async)]
pub fn save_topic(app: AppHandle, id: String, topic: Topic) -> Result<(), String> {
    save(&topic_file(&app, &id)?, &topic)
}

#[tauri::command(async)]
pub fn load_settings(app: AppHandle) -> Result<Loaded<Settings>, String> {
    load(&data_file(&app, SETTINGS)?)
}

#[tauri::command(async)]
pub fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    save(&data_file(&app, SETTINGS)?, &settings)
}

pub fn data_file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(dir.join(name))
}

fn topic_file(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    if !is_id(id) {
        return Err(format!("주제 번호가 올바르지 않습니다. {id}"));
    }
    Ok(data_file(app, TOPICS)?.join(format!("{id}.json")))
}

/// 번호가 파일 이름이 되므로 폴더를 벗어날 글자를 막는다. 점이 없어 따로 보존한 파일도 걸러진다.
pub fn is_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn unreadable(kept: String) -> String {
    format!("주제 하나를 읽을 수 없어 따로 보존했습니다. {kept}")
}

fn modified_millis(path: &Path) -> std::io::Result<u64> {
    let modified = fs::metadata(path)?.modified()?;
    Ok(modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64)
}

/// 읽을 수 없는 내용이면 덮어쓰지 않도록 이름을 바꿔 보존한다.
pub fn load<T: DeserializeOwned>(path: &Path) -> Result<Loaded<T>, String> {
    let bytes = match fs::read(path) {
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

/// 임시 파일에 다 쓴 뒤 바꿔치기해, 쓰다가 꺼져도 이전 파일이 온전히 남는다.
pub fn save(path: &Path, data: &impl Serialize) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("json.tmp");
        let mut file = File::create(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(data)?)?;
        file.sync_all()?;
        fs::rename(&temp, path)
    };
    write().map_err(|e| format!("{}: {e}", path.display()))
}

/* ---------- 주제마다 따로 두는 것(자료의 사본, 편집본) ---------- */

#[derive(Serialize)]
pub struct Kept<T> {
    pub items: Vec<T>,
    pub problems: Vec<String>,
}

pub fn kept_dir(app: &AppHandle, folder: &str, topic: &str) -> Result<PathBuf, String> {
    if !is_id(topic) {
        return Err(format!("주제 번호가 올바르지 않습니다. {topic}"));
    }
    Ok(data_file(app, folder)?.join(topic))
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
        if !name.strip_suffix(".json").is_some_and(is_id) {
            continue;
        }
        match load_kept(&path) {
            Ok(item) => list.items.extend(item),
            Err(problem) => list.problems.push(problem),
        }
    }
    Ok(list)
}

pub fn remove_kept(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}
