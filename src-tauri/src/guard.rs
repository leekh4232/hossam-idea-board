//! 읽지 않기로 한 경로를 가려낸다. 이름이 점(.)으로 시작하는 것과 node_modules는 어느 깊이에 있어도 읽지 않는다.
//!
//! 판정은 excluded 하나뿐이다. 파일 고르기, 폴더 훑기, 다시 읽기, Slidev의 참조, AI로 보내기 직전이 모두 이것을 쓴다.
//! 사람이 고른 경로와 링크를 모두 푼 경로를 둘 다 보고, 여는 것은 푼 경로로만 한다.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

/// 읽지 않는 이름이면 그 까닭.
pub fn excluded(name: &OsStr) -> Option<String> {
    let name = name.to_string_lossy();
    if name.eq_ignore_ascii_case("node_modules") {
        Some("node_modules 폴더와 그 안의 파일은 읽지 않습니다.".into())
    } else if name.starts_with('.') {
        Some(format!("이름이 점(.)으로 시작하는 「{name}」과 그 안의 파일은 읽지 않습니다."))
    } else {
        None
    }
}

fn check(path: &Path) -> Result<(), String> {
    let mut names = path.components().filter_map(|part| match part {
        Component::Normal(name) => Some(name),
        _ => None,
    });
    names.find_map(excluded).map_or(Ok(()), Err)
}

/// 고른 경로와 푼 경로가 모두 읽어도 되는 자리일 때만 푼 경로를 준다.
pub fn resolve(path: &Path) -> Result<PathBuf, String> {
    check(path)?;
    let real = fs::canonicalize(path).map_err(|e| explain(path, &e))?;
    check(&real)?;
    Ok(real)
}

/// resolve에 더해, 푼 경로가 root 안에 있어야 한다.
pub fn resolve_in(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let (root, real) = (resolve(root)?, resolve(path)?);
    if real.starts_with(&root) { Ok(real) } else { Err("등록한 폴더 밖의 파일이라 읽지 않습니다.".into()) }
}

/// 읽기 직전에 다시 보고 푼 경로로 연다.
pub fn open(path: &Path, root: Option<&Path>) -> Result<File, String> {
    let failed = |e: io::Error| explain(path, &e);
    let real = match root {
        Some(root) => resolve_in(root, path)?,
        None => resolve(path)?,
    };
    // 파이프 같은 특별한 파일은 열기만 해도 멈출 수 있어 먼저 본다.
    if !fs::metadata(&real).map_err(failed)?.is_file() {
        return Err(format!("파일이 아니라 읽지 못했습니다. {}", path.display()));
    }
    let file = File::open(&real).map_err(failed)?;
    // 보고 여는 사이에 링크로 바뀌었으면 다른 파일을 연 것일 수 있다.
    if fs::canonicalize(&real).map_err(failed)? != real {
        return Err(format!("읽는 사이에 파일의 자리가 바뀌어 읽지 않았습니다. {}", path.display()));
    }
    Ok(file)
}

/// 보관한 사본을 AI로 보내도 되는 자리의 원본인지 본다. 원본이 없어졌으면 남아 있는 가장 가까운 폴더까지 푼다.
pub fn check_origin(path: &Path) -> Result<(), String> {
    check(path)?;
    for near in path.ancestors() {
        match fs::canonicalize(near) {
            Ok(real) => return check(&real),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(e) => return Err(explain(path, &e)),
        }
    }
    Ok(())
}

pub fn explain(path: &Path, e: &io::Error) -> String {
    let path = path.display();
    match e.kind() {
        ErrorKind::NotFound => format!("원본이 없습니다. 옮겼거나 이름을 바꿨거나 지운 것 같습니다. {path}"),
        ErrorKind::PermissionDenied => format!("원본을 읽을 권한이 없습니다. {path}"),
        _ => format!("원본을 읽지 못했습니다. {path}: {e}"),
    }
}

/// 윈도우가 푼 경로 앞에 붙이는 `\\?\`를 화면과 사본에는 적지 않는다.
pub fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(r"UNC\") => PathBuf::from(format!(r"\{}", &rest[3..])),
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// 임시 폴더에 만든 파일만 쓴다.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotted_names_and_node_modules_are_refused_at_any_depth() {
        for path in ["/a/.git/x.md", "/a/.env", "/a/Node_Modules/b/x.md", "/a/b/../.c/x.md"] {
            assert!(check(Path::new(path)).is_err(), "{path}");
        }
        for path in ["/a/slides.md", "/a/../b/x.y.md", "./a.md", "/a/node_modules2/x.md"] {
            assert!(check(Path::new(path)).is_ok(), "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_judged_by_where_they_lead() {
        use std::os::unix::fs::symlink;
        let top = std::env::temp_dir().join(format!("hossam-guard-{}", std::process::id()));
        let root = top.join("root");
        fs::create_dir_all(root.join(".secret")).unwrap();
        for file in ["root/a.md", "root/.secret/b.md", "outside.md"] {
            fs::write(top.join(file), "글").unwrap();
        }
        symlink(root.join(".secret/b.md"), root.join("hidden.md")).unwrap();
        symlink(top.join("outside.md"), root.join("out.md")).unwrap();
        let open_in = |name: &str| open(&root.join(name), Some(&root)).is_ok();
        let opened = [open_in("a.md"), open_in("hidden.md"), open_in("out.md"), open_in("../outside.md")];
        let kept = [check_origin(&root.join("hidden.md")).is_ok(), check_origin(&root.join("gone/x.md")).is_ok()];
        fs::remove_dir_all(&top).unwrap();
        assert_eq!(opened, [true, false, false, false]);
        assert_eq!(kept, [false, true]);
    }

    #[test]
    fn windows_prefixes_are_not_shown() {
        for (from, to) in [(r"\\?\C:\글\a.md", r"C:\글\a.md"), (r"\\?\UNC\서버\글\a.md", r"\\서버\글\a.md"), (r"\\서버\글", r"\\서버\글"), ("/글/a.md", "/글/a.md")] {
            assert_eq!(plain(Path::new(from)), PathBuf::from(to));
        }
    }
}
