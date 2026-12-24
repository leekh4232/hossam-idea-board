//! 주제마다 등록한 폴더. 파일의 목록만 보관하고, 내용은 사람이 고르거나 찾을 때 읽는다.
//!
//! 폴더 하나가 `folders/<주제의 번호>/<폴더의 번호>.json` 하나다. 읽지 않는 이름은 guard.rs가 정한다.
//! 화면은 폴더와 파일을 번호로만 가리킨다. 경로는 여기에 보관한 것만 쓴다.

use crate::ai::TALK_MATERIAL;
use crate::evidence::{self, Passage};
use crate::guard;
use crate::past::topic_terms;
use crate::read::Reading;
use crate::source::{self, apart, now_millis, Batch, Fresh, From, InFolder, Missed, Origin, Source};
use crate::store::{self, Kept, FOLDERS};
use crate::workspace;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering as Order;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// 폴더를 훑는 한도. 재지 않고 정했다. 넘으면 거기까지만 보이고 알린다.
const MAX_FILES: usize = 2000;
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 20;
const MAX_LISTED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_WALK: Duration = Duration::from_secs(10);
/// 관련된 글을 찾느라 내용을 읽는 한도. 이것도 재지 않고 정했다.
const MAX_SEARCH: Duration = Duration::from_secs(30);
const MAX_SEARCH_BYTES: u64 = 100 * 1024 * 1024;
const MAX_SEARCH_CHARS: usize = 5_000_000;
/// 한꺼번에 읽는 파일 수. 파일마다 읽는 프로그램을 따로 띄운다.
const READERS: usize = 4;

/// 앞에 살폈을 때와 견준 것.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Same,
    New,
    Changed,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Item {
    /// 다시 살펴도 같은 파일이면 그대로다.
    id: u32,
    /// 등록한 폴더 기준. `/`로 나눈다.
    pub path: String,
    size: u64,
    modified: u64,
    state: State,
}

#[derive(Serialize, Deserialize)]
pub struct Folder {
    id: String,
    name: String,
    pub root: String,
    scanned_at: u64,
    pub files: Vec<Item>,
    /// 마지막으로 준 파일의 번호. 없어진 파일의 번호를 다시 쓰지 않는다.
    last: u32,
    /// 앞에 살폈을 때는 있었으나 없어진 파일.
    gone: Vec<String>,
    notes: Vec<String>,
}

impl Folder {
    pub fn file(&self, id: u32) -> Result<&Item, String> {
        self.files.iter().find(|file| file.id == id).ok_or("목록에 없는 파일입니다. 폴더를 다시 살펴 주세요.".into())
    }

    fn origin(&self, file: &Item) -> Origin {
        let at = place(&self.root, &file.path);
        Origin {
            from: From::File,
            format: source::format_of(&at).unwrap_or_default().into(),
            at: at.display().to_string(),
            folder: Some(InFolder { root: self.root.clone(), path: file.path.clone() }),
            ..Origin::default()
        }
    }
}

/// 상대 경로를 운영체제의 경로로 바꾼다. 폴더를 벗어나는지는 열 때 guard가 본다.
pub fn place(root: &str, path: &str) -> PathBuf {
    path.split('/').fold(PathBuf::from(root), |dir, name| dir.join(name))
}

/// 폴더 안에만 머무는 상대 경로인지. 남이 준 작업 폴더에 적힌 경로를 쓰기 전에 본다.
/// 윈도우에서는 `\\서버\공유`나 `C:`를 이으면 앞의 폴더가 버려지고, 있는지 보기만 해도 그 서버에 접속한다.
pub fn stays_inside(path: &str) -> bool {
    path.split('/').all(|name| {
        let mut parts = Path::new(name).components();
        matches!((parts.next(), parts.next()), (Some(Component::Normal(only)), None) if only == name)
    })
}

/* ---------- 훑기 ---------- */

#[derive(Default)]
pub struct Walk {
    /// 상대 경로, 크기, 고친 때.
    pub files: Vec<(String, u64, u64)>,
    excluded: usize,
    links: usize,
    unread: usize,
    pub cut: bool,
}

/// 얕은 폴더부터 훑는다. 읽지 않는 폴더에는 들어가지 않고, 링크와 정션은 따라가지 않는다.
pub fn walk(root: &Path) -> Result<Walk, String> {
    let root = guard::resolve(root)?;
    let started = Instant::now();
    let mut walk = Walk::default();
    let (mut seen, mut bytes) = (0, 0);
    let mut waiting = VecDeque::from([(root.clone(), String::new(), 0)]);
    while let Some((dir, above, depth)) = waiting.pop_front() {
        // 목록에 넣은 뒤 링크로 바뀌었을 수 있어 들어가기 직전에 다시 본다.
        let entries = guard::resolve_in(&root, &dir).and_then(|dir| fs::read_dir(&dir).map_err(|e| guard::explain(&dir, &e)));
        let entries = match entries {
            Ok(entries) => entries,
            Err(e) if depth == 0 => return Err(e),
            Err(_) => {
                walk.unread += 1;
                continue;
            }
        };
        let mut entries: Vec<_> = entries.flatten().take(MAX_ENTRIES).collect();
        entries.sort_by(|a, b| natural(&a.file_name().to_string_lossy(), &b.file_name().to_string_lossy()));
        for entry in entries {
            seen += 1;
            if seen > MAX_ENTRIES || walk.files.len() == MAX_FILES || bytes > MAX_LISTED || started.elapsed() > MAX_WALK {
                walk.cut = true;
                return Ok(walk);
            }
            let name = entry.file_name();
            // 앱이 작업 폴더에 쓴 글은 자료로 되돌아오지 않게 한다.
            if guard::excluded(&name).is_some() || name == workspace::INNER {
                walk.excluded += 1;
                continue;
            }
            // 링크를 따라가지 않고 그 자체의 종류를 본다. 윈도우의 정션도 링크로 나온다.
            let (Ok(kind), Some(name)) = (entry.file_type(), name.to_str()) else {
                walk.unread += 1;
                continue;
            };
            let path = if above.is_empty() { name.to_string() } else { format!("{above}/{name}") };
            if kind.is_symlink() {
                walk.links += 1;
            } else if kind.is_dir() && depth < MAX_DEPTH {
                waiting.push_back((entry.path(), path, depth + 1));
            } else if kind.is_dir() {
                walk.cut = true;
            } else if kind.is_file() && source::format_of(Path::new(name)).is_some() {
                let Ok(meta) = entry.metadata() else {
                    walk.unread += 1;
                    continue;
                };
                let modified = meta.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
                bytes += meta.len();
                walk.files.push((path, meta.len(), modified.as_millis() as u64));
            }
        }
    }
    Ok(walk)
}

/// 숫자는 크기로 견주어 `2-a`가 `10-b`보다 앞에 온다. 기호, 숫자, 글자의 차례이고 대소문자는 가리지 않는다.
/// Slidev가 여러 파일을 한꺼번에 불러올 때의 차례도 이것을 쓴다.
pub fn natural(a: &str, b: &str) -> Order {
    let (mut x, mut y) = (a, b);
    while let (Some(first), Some(second)) = (x.chars().next(), y.chars().next()) {
        let order = if first.is_ascii_digit() && second.is_ascii_digit() {
            let digits = |text: &str| text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let ((left, rest_x), (right, rest_y)) = (x.split_at(digits(x)), y.split_at(digits(y)));
            (x, y) = (rest_x, rest_y);
            let (left, right) = (left.trim_start_matches('0'), right.trim_start_matches('0'));
            left.len().cmp(&right.len()).then(left.cmp(right))
        } else {
            (x, y) = (&x[first.len_utf8()..], &y[second.len_utf8()..]);
            let class = |c: char| if c.is_ascii_digit() { 1 } else if c.is_alphanumeric() { 2 } else { 0 };
            class(first).cmp(&class(second)).then_with(|| first.to_lowercase().cmp(second.to_lowercase()))
        };
        if order != Order::Equal {
            return order;
        }
    }
    x.len().cmp(&y.len()).then(a.cmp(b))
}

/// 앞의 목록과 견주어 더해지거나 바뀌거나 없어진 것을 적는다. 다 훑지 못했으면 없어졌다고 단정하지 않는다.
fn settle(folder: &mut Folder, walk: Walk) {
    let first = folder.scanned_at == 0;
    let mut last = folder.last;
    let mut old: HashMap<String, Item> = std::mem::take(&mut folder.files).into_iter().map(|file| (file.path.clone(), file)).collect();
    let files = walk.files.into_iter().map(|(path, size, modified)| {
        let (id, state) = match old.remove(&path) {
            Some(was) if (was.size, was.modified) == (size, modified) => (was.id, State::Same),
            Some(was) => (was.id, State::Changed),
            None => {
                last += 1;
                (last, if first { State::Same } else { State::New })
            }
        };
        Item { id, path, size, modified, state }
    });
    folder.files = files.collect();
    folder.last = last;
    folder.gone = if walk.cut { Vec::new() } else { old.into_keys().collect() };
    folder.gone.sort();
    folder.scanned_at = now_millis();
    folder.notes.clear();
    if walk.cut {
        folder.notes.push(format!(
            "폴더가 커서 일부만 살폈습니다. 파일 {MAX_FILES}개, 폴더 {MAX_DEPTH}단계, 합쳐서 2GB, {}초까지 살핍니다. 필요한 아래 폴더만 따로 등록해 주세요.",
            MAX_WALK.as_secs()
        ));
    }
    if walk.excluded > 0 {
        folder.notes.push(format!("이름이 점(.)으로 시작하거나 node_modules, idea-board인 {}개는 건너뛰었습니다.", walk.excluded));
    }
    if walk.links > 0 {
        folder.notes.push(format!("다른 곳을 가리키는 링크 {}개는 따라가지 않았습니다.", walk.links));
    }
    if walk.unread > 0 {
        folder.notes.push(format!("읽을 수 없는 파일이나 폴더 {}개가 있었습니다.", walk.unread));
    }
}

/* ---------- 등록과 다시 살피기 ---------- */

/// 취소했으면 None이다. 이미 등록한 폴더는 다시 살피고, added와 known에 함께 넣는다.
#[tauri::command]
pub async fn pick_folder(app: AppHandle, window: WebviewWindow, topic: String) -> Result<Option<Batch<Folder>>, String> {
    let dialog = window.dialog().file().set_parent(&window).set_title("폴더 등록");
    let Some(choices) = apart(move || Ok(dialog.blocking_pick_folders())).await? else { return Ok(None) };
    apart(move || {
        let mut known = list_folders(app.clone(), topic.clone())?.items;
        let mut batch = Batch::new();
        // 한꺼번에 여러 개를 등록해도 번호가 겹치지 않게 한다.
        let mut next = known.iter().filter_map(|folder| folder.id.strip_prefix('f')?.parse().ok()).fold(now_millis(), |next, id: u64| next.max(id + 1));
        for choice in choices {
            let path = choice.into_path().map_err(|e| e.to_string())?;
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            let registered = root_of(&path).and_then(|(name, root)| {
                let old = known.iter().position(|folder| folder.root == root).map(|at| known.swap_remove(at));
                let is_old = old.is_some();
                let folder = old.unwrap_or_else(|| Folder {
                    id: format!("f{next}"),
                    name,
                    root,
                    scanned_at: 0,
                    files: Vec::new(),
                    last: 0,
                    gone: Vec::new(),
                    notes: Vec::new(),
                });
                next += 1;
                Ok((scan(&app, &topic, folder)?, is_old))
            });
            match registered {
                Ok((folder, is_old)) => {
                    if is_old {
                        batch.known.push(folder.name.clone());
                    }
                    batch.added.push(folder);
                }
                Err(why) => batch.missed.push(Missed { name, why }),
            }
        }
        Ok(Some(batch))
    })
    .await
}

/// 등록할 폴더의 이름과, 링크를 푼 자리.
fn root_of(path: &Path) -> Result<(String, String), String> {
    let root = guard::plain(&guard::resolve(path)?);
    let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned();
    let root = root.to_str().ok_or("폴더 이름에 읽을 수 없는 글자가 있어 등록하지 못했습니다.")?;
    Ok((name, root.into()))
}

#[tauri::command(async)]
pub fn list_folders(app: AppHandle, topic: String) -> Result<Kept<Folder>, String> {
    store::list_kept(&store::kept_dir(&app, FOLDERS, &topic)?)
}

#[tauri::command(async)]
pub fn scan_folder(app: AppHandle, topic: String, id: String) -> Result<Folder, String> {
    let folder = load(&app, &topic, &id)?;
    scan(&app, &topic, folder)
}

/// 등록만 푼다. 폴더와 그 안의 파일, 보관한 사본은 그대로다.
#[tauri::command(async)]
pub fn forget_folder(app: AppHandle, topic: String, id: String) -> Result<(), String> {
    store::remove_kept(&store::kept_file(&app, FOLDERS, &topic, &id)?)
}

fn scan(app: &AppHandle, topic: &str, mut folder: Folder) -> Result<Folder, String> {
    let walk = walk(Path::new(&folder.root))?;
    settle(&mut folder, walk);
    store::save(&store::kept_file(app, FOLDERS, topic, &folder.id)?, &folder)?;
    Ok(folder)
}

pub fn load(app: &AppHandle, topic: &str, id: &str) -> Result<Folder, String> {
    store::load_kept(&store::kept_file(app, FOLDERS, topic, id)?)?.ok_or("등록한 폴더가 아닙니다.".into())
}

/// 어느 주제에서든 등록한 폴더 안의 자리이면 참이다. 저장할 때 원본을 덮어쓰지 않으려고 본다.
pub fn holds(app: &AppHandle, path: &Path) -> Result<bool, String> {
    let topics = match fs::read_dir(store::data_file(app, FOLDERS)?) {
        Ok(topics) => topics,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("등록한 폴더를 확인하지 못해 저장하지 않았습니다. {e}")),
    };
    // 이미 있는 파일이면 링크를 푼 자리도 본다.
    let spots: Vec<PathBuf> = [Some(path), path.parent()].into_iter().flatten().filter_map(|spot| fs::canonicalize(spot).ok()).collect();
    for topic in topics.flatten().map(|topic| topic.path()).filter(|topic| topic.is_dir()) {
        let Kept { items, problems } = store::list_kept::<Folder>(&topic)?;
        if !problems.is_empty() {
            return Err(format!("등록한 폴더를 확인하지 못해 저장하지 않았습니다. {}", problems.join(" ")));
        }
        let mut roots = items.iter().filter_map(|folder| fs::canonicalize(&folder.root).ok());
        if roots.any(|root| spots.iter().any(|spot| spot.starts_with(&root))) {
            return Ok(true);
        }
    }
    Ok(false)
}

/* ---------- 파일 읽기와 관련된 글 찾기 ---------- */

/// 목록의 파일 하나를 읽는다. 보관하지 않는다.
#[tauri::command(async)]
pub fn read_folder_file(app: AppHandle, topic: String, id: String, file: u32) -> Result<Source, String> {
    let folder = load(&app, &topic, &id)?;
    let file = folder.file(file)?;
    let origin = folder.origin(file);
    let reading = source::read_origin(&origin, None)?;
    Ok(source::new_source(&app.state::<Fresh>(), origin, &file.path, reading, None))
}

/// 관련된 글이 있는 파일 하나. found는 사람이 보고 고를 조각의 번호다.
#[derive(Serialize)]
pub struct Hit {
    source: Source,
    found: Vec<String>,
}

#[derive(Serialize)]
pub struct Search {
    hits: Vec<Hit>,
    notes: Vec<String>,
}

enum Unit {
    /// 이미 보관한 사본. 사람이 고친 글과 고른 표시를 지키려고 원본을 다시 읽지 않는다.
    Kept(Source),
    Read(String, Origin, Reading),
}

/// about의 낱말과 겹치는 글을 이 컴퓨터 안에서 찾는다. AI를 부르지 않고, 고르거나 보관하지도 않는다.
#[tauri::command(async)]
pub fn search_folder(app: AppHandle, topic: String, id: String, about: String) -> Result<Search, String> {
    let terms = topic_terms(&about);
    if terms.is_empty() {
        return Err("찾을 낱말을 두 글자 이상으로 적어 주세요.".into());
    }
    let folder = load(&app, &topic, &id)?;
    let mut units: Vec<Unit> = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    for source in source::all_sources(&app, &topic)?.items {
        // 파일로 골랐거나 다른 등록 폴더에서 보관한 사본도 같은 파일이면 다시 읽지 않는다.
        let listed = folder.files.iter().find(|file| source.chat.is_none() && place(&folder.root, &file.path) == Path::new(&source.origin.at));
        let inside = source.origin.folder.as_ref().filter(|inside| inside.root == folder.root);
        let Some(path) = listed.map(|file| &file.path).or(inside.map(|inside| &inside.path)) else { continue };
        kept.push(path.clone());
        if source.using && source.blocked.is_none() {
            units.push(Unit::Kept(source));
        }
    }
    let mut files: Vec<&Item> = folder.files.iter().filter(|file| !kept.contains(&file.path)).collect();
    // 다 읽지 못할 수도 있으므로 이름에 찾는 낱말이 든 파일부터 읽는다.
    files.sort_by_key(|file| !terms.iter().any(|term| file.path.to_lowercase().contains(term)));
    let (read, notes) = read_all(&folder, &files);
    units.extend(read);

    let mut passages: Vec<Passage> = Vec::new();
    let mut spots: Vec<(usize, usize)> = Vec::new();
    for (at, unit) in units.iter().enumerate() {
        let found: Vec<(usize, Passage)> = match unit {
            Unit::Kept(source) => {
                let left = source.pieces.iter().enumerate().filter(|(_, piece)| !piece.picked);
                left.map(|(n, piece)| (n, source.passage(piece))).collect()
            }
            Unit::Read(name, _, reading) => {
                let pieces = reading.pieces.iter().enumerate();
                pieces.map(|(n, piece)| (n, Passage { source: String::new(), name: name.clone(), place: piece.place.clone(), text: piece.text.clone(), who: None })).collect()
            }
        };
        for (n, passage) in found {
            spots.push((at, n));
            passages.push(passage);
        }
    }
    // 가장 관련이 큰 글이 든 파일부터 보인다.
    let mut order: Vec<(usize, Vec<usize>)> = Vec::new();
    for n in evidence::related(&passages, &[(&about, 1.0)], &TALK_MATERIAL) {
        let (at, piece) = spots[n];
        match order.iter_mut().find(|(known, _)| *known == at) {
            Some((_, pieces)) => pieces.push(piece),
            None => order.push((at, vec![piece])),
        }
    }
    let mut units: Vec<Option<Unit>> = units.into_iter().map(Some).collect();
    let hits = order.into_iter().filter_map(|(at, mut pieces)| {
        let source = match units[at].take()? {
            Unit::Kept(source) => source,
            Unit::Read(name, origin, reading) => {
                let mut source = source::new_source(&app.state::<Fresh>(), origin, &name, reading, None);
                // 여기에서는 사람이 고른 것만 고른 것이 된다.
                source.pieces.iter_mut().for_each(|piece| piece.picked = false);
                source
            }
        };
        pieces.sort_unstable();
        let found = pieces.into_iter().map(|n| source.pieces[n].id.clone()).collect();
        Some(Hit { source, found })
    });
    Ok(Search { hits: hits.collect(), notes })
}

/// 한도 안에서 여럿을 함께 읽는다. 하나를 읽지 못해도 나머지는 계속한다.
fn read_all(folder: &Folder, files: &[&Item]) -> (Vec<Unit>, Vec<String>) {
    let started = Instant::now();
    let (next, left, failed, chars, bytes) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicU64::new(0));
    let read: Mutex<Vec<(usize, Unit)>> = Mutex::default();
    let work = || {
        loop {
            let n = next.fetch_add(1, Ordering::SeqCst);
            let Some(file) = files.get(n) else { break };
            let full = bytes.load(Ordering::SeqCst) + file.size > MAX_SEARCH_BYTES || chars.load(Ordering::SeqCst) > MAX_SEARCH_CHARS;
            if full || started.elapsed() > MAX_SEARCH {
                left.fetch_add(1, Ordering::SeqCst);
                continue;
            }
            bytes.fetch_add(file.size, Ordering::SeqCst);
            let origin = folder.origin(file);
            match source::read_origin(&origin, None) {
                Ok(reading) => {
                    chars.fetch_add(reading.pieces.iter().map(|piece| piece.text.chars().count()).sum(), Ordering::SeqCst);
                    read.lock().unwrap().push((n, Unit::Read(file.path.clone(), origin, reading)));
                }
                Err(_) => {
                    failed.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
    };
    thread::scope(|scope| {
        for _ in 0..READERS {
            scope.spawn(work);
        }
    });
    let mut read = read.into_inner().unwrap();
    read.sort_by_key(|(n, _)| *n);
    let (left, failed) = (left.into_inner(), failed.into_inner());
    let mut notes = Vec::new();
    if left > 0 {
        notes.push(format!(
            "파일 {}개 가운데 {left}개는 읽지 않고 찾았습니다. 한 번에 100MB, 500만 자, {}초까지 읽습니다. 찾는 낱말이 이름에 든 파일부터 읽습니다.",
            files.len(),
            MAX_SEARCH.as_secs()
        ));
    }
    if failed > 0 {
        notes.push(format!("파일 {failed}개는 읽지 못했습니다. 목록에서 그 파일을 고르면 까닭을 볼 수 있습니다."));
    }
    (read.into_iter().map(|(_, unit)| unit).collect(), notes)
}

/// 임시 폴더에 만든 파일만 쓴다.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_skips_excluded_names_and_settle_tells_what_changed() {
        let root = std::env::temp_dir().join(format!("hossam-folder-{}", std::process::id()));
        for (file, text) in [("slides.md", "a"), ("pages/10-b.md", "b"), ("pages/2-a.md", "c"), ("pages/x.png", "d"), ("node_modules/p/README.md", "e"), ("pages/.git/x.md", "f"), (".env.md", "g")] {
            let path = place(root.to_str().unwrap(), file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let first = walk(&root);
        fs::remove_dir_all(&root).unwrap();
        let first = first.unwrap();
        let paths: Vec<&str> = first.files.iter().map(|(path, _, _)| path.as_str()).collect();
        assert_eq!(paths, ["slides.md", "pages/2-a.md", "pages/10-b.md"]);
        assert_eq!((first.excluded, first.cut), (3, false));

        let mut folder = Folder { id: "f1".into(), name: "덱".into(), root: String::new(), scanned_at: 0, files: Vec::new(), last: 0, gone: Vec::new(), notes: Vec::new() };
        let listed = |files: &[(&str, u64)]| Walk { files: files.iter().map(|&(path, size)| (path.to_string(), size, 1)).collect(), ..Walk::default() };
        settle(&mut folder, listed(&[("a.md", 1), ("b.md", 1), ("c.md", 1)]));
        settle(&mut folder, listed(&[("a.md", 1), ("b.md", 2), ("d.md", 1)]));
        let states: Vec<(u32, State)> = folder.files.iter().map(|file| (file.id, file.state)).collect();
        assert_eq!(states, [(1, State::Same), (2, State::Changed), (4, State::New)]);
        assert_eq!(folder.gone, ["c.md"]);
    }
}
