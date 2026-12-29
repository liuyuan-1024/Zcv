use std::{
    collections::HashSet,
    fs,
    sync::{Arc, Mutex},
};

use gpui::{AppContext, Entity, TestAppContext};
use zcv_fs_watch::FsEventStream;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::super::*;
use crate::{
    git_store::StatusEntry,
    test_support::{TestWatcher, test_languages, test_project},
};

pub(super) fn git_status_for_path(project: &Project, path: &Path, cx: &App) -> Option<StatusEntry> {
    project.git_store.read(cx).status_for_path(path).cloned()
}

pub(super) fn init_settings(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
}

pub(super) fn empty_project(cx: &mut TestAppContext) -> Entity<Project> {
    cx.new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(TestWatcher::new()), cx))
}

pub(super) fn open_buf(
    project: &Entity<Project>,
    path: &Path,
    cx: &mut TestAppContext,
) -> Entity<LanguageBuffer> {
    project
        .update(cx, |project, cx| project.open_buffer(path, cx))
        .unwrap()
}

pub(super) fn setup_file(
    name: &str,
    content: &str,
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    PathBuf,
    Entity<Project>,
    Entity<LanguageBuffer>,
) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    fs::write(&path, content).unwrap();
    let project = test_project(dir.path().to_path_buf(), cx);
    let buffer = open_buf(&project, &path, cx);
    (dir, path, project, buffer)
}

pub(super) fn buffer_text(buffer: &Entity<LanguageBuffer>, cx: &TestAppContext) -> String {
    buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.text_snapshot();
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str()
            .to_owned()
    })
}

pub(super) fn append_text(buffer: &Entity<LanguageBuffer>, text: &str, cx: &mut TestAppContext) {
    buffer
        .update(cx, |buffer, cx| {
            let offset = buffer.len_bytes();
            buffer.edit(
                [Edit::insert(offset, text).unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .unwrap();
}

pub(super) fn prepend_text(buffer: &Entity<LanguageBuffer>, text: &str, cx: &mut TestAppContext) {
    buffer
        .update(cx, |buffer, cx| {
            buffer.edit(
                [Edit::insert(ByteOffset::ZERO, text).unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .unwrap();
}

pub(super) fn save_buf(
    project: &Entity<Project>,
    buffer: &Entity<LanguageBuffer>,
    path: &Path,
    policy: FileSaveConflictPolicy,
    cx: &mut TestAppContext,
) -> Result<(), BufferSaveError> {
    project.update(cx, |project, cx| {
        project.save_file_buffers(vec![(buffer.clone(), path.to_path_buf())], policy, cx)
    })
}

pub(super) fn emit_fs_events(
    project: &Entity<Project>,
    events: impl IntoIterator<Item = (PathBuf, Option<PathEventKind>)>,
    cx: &mut TestAppContext,
) {
    let events = events
        .into_iter()
        .map(|(path, kind)| PathEvent::new(path, kind).unwrap())
        .collect();
    project.update(cx, |project, cx| project.process_fs_events(events, cx));
    cx.run_until_parked();
}

pub(super) fn emit_fs_event(
    project: &Entity<Project>,
    path: &Path,
    kind: Option<PathEventKind>,
    cx: &mut TestAppContext,
) {
    emit_fs_events(project, [(path.to_path_buf(), kind)], cx);
}

pub(super) struct FailingWatcher;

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
        Self
    }
}

impl Watcher for FailingWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("测试监听失败"))
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Err(anyhow::anyhow!("测试停止监听失败"))
    }

    fn watch(&self, _latency: std::time::Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}
