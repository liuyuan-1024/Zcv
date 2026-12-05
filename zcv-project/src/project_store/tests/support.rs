use std::{collections::HashSet, sync::Mutex};

use zcv_fs_watch::{FsEventStream, FsWatcher};

use super::super::*;
use crate::git_store::StatusEntry;

pub(super) fn git_status_for_path(project: &Project, path: &Path, cx: &App) -> Option<StatusEntry> {
    project.git_store.read(cx).status_for_path(path).cloned()
}

pub(super) struct FailingWatcher {
    pub(super) watcher: FsWatcher,
}

#[derive(Default)]
pub(super) struct TrackingWatcher {
    pub(super) paths: Mutex<HashSet<PathBuf>>,
    pub(super) fail_add: Mutex<Option<PathBuf>>,
}

impl Watcher for TrackingWatcher {
    fn add(&self, path: &Path) -> anyhow::Result<()> {
        if self.fail_add.lock().unwrap().as_deref() == Some(path) {
            return Err(anyhow::anyhow!("测试监听失败"));
        }
        self.paths.lock().unwrap().insert(path.to_path_buf());
        Ok(())
    }

    fn remove(&self, path: &Path) -> anyhow::Result<()> {
        self.paths.lock().unwrap().remove(path);
        Ok(())
    }

    fn watch(&self, _latency: std::time::Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

impl FailingWatcher {
    pub(super) fn new() -> Self {
        Self {
            watcher: FsWatcher::new(),
        }
    }
}

impl Watcher for FailingWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("测试监听失败"))
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("测试停止监听失败"))
    }

    fn watch(&self, latency: std::time::Duration) -> FsEventStream {
        self.watcher.watch(latency)
    }
}
