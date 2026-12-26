//! 앞 버전이 앱 데이터 폴더에 둔 주제를 작업 폴더로 복사하고, 거꾸로 앞 버전 형식으로도 저장한다.
//!
//! 앞 버전의 파일은 고치거나 지우지 않는다. 복사한 것을 다시 읽어 값이 모두 같을 때만 마쳤다고 적는다.
//! 중간에 꺼지면 마치지 않은 주제부터 같은 폴더에 다시 하므로 같은 대화가 두 번 생기지 않는다.

use crate::digest::DIGESTS;
use crate::make::{self, DRAFTS};
use crate::source::{self, Source, SOURCES};
use crate::store::{self, load_kept, Loaded, Topic, CONSENT, FOLDERS, TOPICS, TYPING};
use crate::workspace;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

/// 앞 버전의 주제 번호 -> 복사한 기록.
const MOVED: &str = "migrated.json";

type Moved = HashMap<String, Move>;

#[derive(Serialize, Deserialize)]
struct Move {
    /// 새 대화의 번호와 폴더.
    id: String,
    path: String,
    /// 복사할 때 원본 파일을 고친 때. 뒤에 앞 버전의 앱에서 고쳤는지 본다.
    modified: u64,
    done: bool,
}

fn moved(app: &AppHandle) -> Result<Moved, String> {
    Ok(moved_or_kept(app)?.0)
}

/// 읽을 수 없어 따로 보존했으면 그 자리도 준다.
fn moved_or_kept(app: &AppHandle) -> Result<(Moved, Option<String>), String> {
    let Loaded { data, kept } = store::load(&store::data_file(app, MOVED)?)?;
    Ok((data.unwrap_or_default(), kept))
}

fn keep_moved(app: &AppHandle, moved: &Moved) -> Result<(), String> {
    store::save(&store::data_file(app, MOVED)?, moved)
}

#[derive(Serialize)]
pub struct Old {
    id: String,
    title: String,
    /// 복사한 뒤에 앞 버전의 앱에서 고쳤으면 true다. 복사하면 따로 하나가 더 생긴다.
    again: bool,
}

#[derive(Serialize)]
pub struct Olds {
    topics: Vec<Old>,
    problems: Vec<String>,
}

/// 아직 작업 폴더로 복사하지 않은 앞 버전의 주제.
#[tauri::command(async)]
pub fn old_topics(app: AppHandle) -> Result<Olds, String> {
    let (moved, kept) = moved_or_kept(&app)?;
    let problems = kept.map(|kept| format!("앞 버전의 대화를 복사한 기록을 읽을 수 없어 따로 보존했습니다. 이미 복사한 대화가 다시 나올 수 있고, 또 복사하면 하나가 더 생깁니다. {kept}"));
    let mut olds = Olds { topics: Vec::new(), problems: problems.into_iter().collect() };
    let dir = store::data_file(&app, TOPICS)?;
    for id in ids_in(&dir) {
        let path = dir.join(format!("{id}.json"));
        let before = moved.get(&id).filter(|one| one.done);
        if before.is_some_and(|one| one.modified == store::modified_millis(&path).unwrap_or_default()) {
            continue;
        }
        match store::load::<Topic>(&path) {
            Ok(Loaded { data: Some(topic), .. }) => olds.topics.push(Old { again: before.is_some(), id, title: topic.title }),
            Ok(Loaded { kept, .. }) => olds.problems.extend(kept.map(|kept| format!("앞 버전의 주제 하나를 읽을 수 없어 따로 보존했습니다. {kept}"))),
            Err(e) => olds.problems.push(format!("앞 버전의 주제를 열지 못했습니다. {e}")),
        }
    }
    Ok(olds)
}

/// 앞 버전의 주제 하나를, 기억한 상위 위치에 새 폴더를 만들어 복사한다. 화면이 하나씩 부른다.
#[tauri::command(async)]
pub fn copy_old_topic(app: AppHandle, id: String) -> Result<(), String> {
    let path = store::topic_file(&app, &id)?;
    let modified = store::modified_millis(&path).map_err(|e| e.to_string())?;
    let mut old: Topic = load_kept(&path)?.ok_or("앞 버전의 주제 파일이 없습니다.")?;
    let mut moved = moved(&app)?;
    let (new, folder) = match moved.get(&id) {
        Some(one) if !one.done && one.modified == modified && workspace::is_talk(Path::new(&one.path), &one.id) => {
            // 다 확인해 대화가 된 뒤에 꺼졌다. 그 뒤로 고쳤을 수 있어 다시 쓰지 않는다.
            workspace::register(&app, &one.id, Path::new(&one.path), &old.title)?;
            moved.entry(id).and_modify(|one| one.done = true);
            return keep_moved(&app, &moved);
        }
        Some(one) if !one.done && one.modified == modified && workspace::is_half_copied(Path::new(&one.path)) => (one.id.clone(), PathBuf::from(&one.path)),
        // 처음이면 번호를 그대로 써, 등록한 폴더처럼 이 컴퓨터에 둔 것이 이어진다.
        before => (if before.is_none() { id.clone() } else { workspace::new_id() }, workspace::folder_for(&app, &old.title)?),
    };
    let one = Move { id: new.clone(), path: folder.display().to_string(), modified, done: false };
    moved.insert(id.clone(), one);
    keep_moved(&app, &moved)?;
    workspace::copy_into(&app, &folder, &new, &mut old, |old| copy(&app, &id, &new, old))
        .map_err(|why| format!("{why} 앞 버전의 원본은 그대로이고, 복사하다 만 폴더는 남아 있습니다. {}", folder.display()))?;
    moved.entry(id).and_modify(|one| one.done = true);
    keep_moved(&app, &moved)
}

fn value(data: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(data).map_err(|e| e.to_string())
}

/// 보드와 대화는 이미 썼다. 나머지를 복사하고, 모두 다시 읽어 원본과 견준다.
fn copy(app: &AppHandle, id: &str, new: &str, old: &mut Topic) -> Result<(), String> {
    let before = value(old)?;
    store::save(&store::kept_file(app, CONSENT, new, workspace::BOARD)?, &old.take_permits())?;
    store::save(&store::kept_file(app, TYPING, new, workspace::ANSWER)?, &json!({ "text": old.draft }))?;
    if value(&workspace::read_all(app, new)?)? != before {
        return Err("복사한 보드와 대화가 원본과 달라 멈췄습니다.".into());
    }
    let sources = old_dir(app, SOURCES, id)?;
    for name in ids_in(&sources) {
        let mut source: Source = load_kept(&sources.join(format!("{name}.json")))?.ok_or("자료를 읽지 못했습니다.")?;
        let mut before = value(&source)?;
        // 읽을 때마다 세는 값이라 원본에는 없다.
        before.as_object_mut().and_then(|before| before.remove("total"));
        source::keep(app, new, &mut source)?;
        if !includes(&value(&source::load(app, new, &name)?)?, &before) {
            return Err("복사한 자료가 원본과 달라 멈췄습니다.".into());
        }
    }
    for folder in [DIGESTS, DRAFTS] {
        copy_files(&old_dir(app, folder, id)?, &store::kept_dir(app, folder, new)?)?;
    }
    if id != new {
        copy_files(&old_dir(app, FOLDERS, id)?, &old_dir(app, FOLDERS, new)?)?;
    }
    Ok(())
}

/// 지금 대화를 앞 버전의 앱이 읽는 자리에 새 주제로 저장한다. 있던 파일은 덮어쓰지 않는다.
#[tauri::command(async)]
pub fn save_as_old(app: AppHandle, id: String) -> Result<(), String> {
    let new = workspace::new_id();
    for mut source in source::all_sources(&app, &id)?.items {
        source.blocked = None;
        source.seen.clear();
        store::save(&old_dir(&app, SOURCES, &new)?.join(format!("{}.json", source.id)), &source)?;
    }
    // 앞 버전은 편집본의 글을 JSON에서 읽는다.
    for draft in make::list_drafts(app.clone(), id.clone())?.items {
        store::save(&old_dir(&app, DRAFTS, &new)?.join(format!("{}.json", draft.id)), &draft)?;
    }
    for folder in [DIGESTS, FOLDERS] {
        copy_files(&store::kept_dir(&app, folder, &id)?, &old_dir(&app, folder, &new)?)?;
    }
    let path = store::topic_file(&app, &new)?;
    store::save(&path, &workspace::read_all(&app, &id)?)?;
    // 다음에 켤 때 앞 버전의 주제로 보고 다시 복사하자고 하지 않게 한다.
    let mut moved = moved(&app)?;
    let modified = store::modified_millis(&path).map_err(|e| e.to_string())?;
    moved.insert(new, Move { id, path: String::new(), modified, done: true });
    keep_moved(&app, &moved)
}

/// 앞 버전이 쓰던 앱 데이터 폴더의 자리.
fn old_dir(app: &AppHandle, folder: &str, id: &str) -> Result<PathBuf, String> {
    if !store::is_id(id) {
        return Err(format!("주제 번호가 올바르지 않습니다. {id}"));
    }
    Ok(store::data_file(app, folder)?.join(id))
}

/// 따로 보존한 파일을 뺀, 폴더 안 JSON의 번호.
fn ids_in(dir: &Path) -> Vec<String> {
    let names = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok());
    let mut ids: Vec<String> = names.filter_map(|name| Some(name.strip_suffix(".json")?.to_string())).filter(|id| store::is_id(id)).collect();
    ids.sort();
    ids
}

fn copy_files(from: &Path, to: &Path) -> Result<(), String> {
    for id in ids_in(from) {
        let name = format!("{id}.json");
        let read = |dir: &Path| store::read(&dir.join(&name), store::MAX_FILE).map_err(|e| format!("{}: {e}", dir.join(&name).display()));
        let bytes = read(from)?;
        store::save_bytes(&to.join(&name), &bytes)?;
        if read(to)? != bytes {
            return Err("복사한 파일이 원본과 달라 멈췄습니다.".into());
        }
    }
    Ok(())
}

/// old에 있던 값이 now에 모두 그대로 있으면 참이다. 새 형식에 더해진 칸은 보지 않는다.
fn includes(now: &Value, old: &Value) -> bool {
    match (now, old) {
        (Value::Object(now), Value::Object(old)) => old.iter().all(|(key, old)| now.get(key).is_some_and(|now| includes(now, old))),
        (Value::Array(now), Value::Array(old)) => now.len() == old.len() && now.iter().zip(old).all(|(now, old)| includes(now, old)),
        _ => now == old,
    }
}
