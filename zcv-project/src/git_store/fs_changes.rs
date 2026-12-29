//! 将一批文件系统事件解释为 Git 失效范围，保留目录事件与子项事件之间的关系。

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use zcv_fs_watch::{PathEvent, PathEventKind};
use zcv_path::RelativePathBuf;

pub(crate) struct GitFsChanges {
    pub(crate) rediscover: bool,
    pub paths: Vec<PathBuf>,
}

impl GitFsChanges {
    pub(crate) fn new(events: &[&PathEvent], repositories: &[PathBuf]) -> Self {
        let mut changes = Self {
            rediscover: false,
            paths: Vec::new(),
        };
        let mut bare_directories = Vec::new();
        let mut explained_directories = HashSet::new();
        for event in events {
            let path = event.path.as_path();
            if let Some(directory) = git_directory(path) {
                let relative = path
                    .strip_prefix(directory)
                    .expect("Git 目录必须是事件路径的祖先");
                if relative.as_os_str().is_empty() {
                    if event.kind == Some(PathEventKind::Changed) && !path.is_file() {
                        bare_directories.push(directory);
                    } else {
                        changes.rediscover = true;
                    }
                } else {
                    explained_directories.insert(directory);
                    if metadata_path(relative) || status_path(relative) {
                        changes.paths.push(path.to_path_buf());
                    }
                }
            } else {
                changes.rediscover |= matches!(event.kind, None | Some(PathEventKind::Rescan))
                    || (event.kind == Some(PathEventKind::Removed)
                        && repositories.iter().any(|root| root.starts_with(path)))
                    || (event.kind == Some(PathEventKind::Created) && path.join(".git").exists());
                changes.paths.push(path.to_path_buf());
            }
        }
        for directory in bare_directories {
            if !explained_directories.contains(directory) {
                changes.paths.push(directory.to_path_buf());
            }
        }
        changes
    }
}

pub(super) struct RefreshScope {
    pub paths: Vec<RelativePathBuf>,
    pub(crate) metadata: bool,
}

impl RefreshScope {
    pub(super) fn new(paths: &[RelativePathBuf]) -> Self {
        let mut metadata = false;
        let mut whole_repository = false;
        for path in paths {
            let native = path.to_native_path_buf();
            let path = native.as_path();
            if let Some(directory) = git_directory(path) {
                let relative = path
                    .strip_prefix(directory)
                    .expect("Git 目录必须是路径的祖先");
                whole_repository = true;
                metadata |= relative.as_os_str().is_empty() || metadata_path(relative);
            } else if path.as_os_str().is_empty() {
                whole_repository = true;
                metadata = true;
            } else if path.file_name().is_some_and(|name| name == ".gitignore") {
                whole_repository = true;
            }
        }
        let paths = if whole_repository {
            vec![RelativePathBuf::from_path(Path::new("")).expect("空路径表达整个仓库")]
        } else {
            paths.to_vec()
        };
        Self { paths, metadata }
    }
}

fn git_directory(path: &Path) -> Option<&Path> {
    path.ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == ".git"))
}

fn metadata_path(path: &Path) -> bool {
    !path
        .extension()
        .is_some_and(|extension| extension == "lock")
        && (path == Path::new("HEAD")
            || path.starts_with("refs")
            || path == Path::new("packed-refs")
            || path == Path::new("config"))
}

fn status_path(path: &Path) -> bool {
    path == Path::new("index") || path == Path::new("info/exclude")
}

#[cfg(test)]
#[path = "tests/fs_changes_tests.rs"]
mod tests;
