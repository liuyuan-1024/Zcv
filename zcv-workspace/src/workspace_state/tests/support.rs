//! 跨测试模块共享的工作区构造助手。

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{App, AppContext as _, Context, Entity, Window};

use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::LanguageRegistry;
use zcv_project::Project;

use crate::{WindowZoom, Workspace, WorkspaceStorage};

/// 不产生任何文件系统事件的静默监听夹具，供不需要真实文件监听的工作区测试共用。
pub(crate) struct QuietWatcher;

impl Watcher for QuietWatcher {
    fn add(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, _: Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

/// 在指定持久化目录中构造工作区，用于验证布局与窗口边界持久化。
pub(crate) fn workspace_in_dir(
    project: Entity<Project>,
    layout_directory: PathBuf,
    bounds_path: PathBuf,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Workspace {
    init_test_storage(cx);
    Workspace::build(
        project,
        layout_directory,
        bounds_path,
        WindowZoom::default(),
        window,
        cx,
        |_, _, _| {},
    )
}

/// 每个工作区使用独立的持久化目录；夹具不读取或覆盖用户布局。
pub(crate) fn workspace_with_project(
    project: Entity<Project>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Workspace {
    let directory = tempfile::tempdir().expect("应创建独立的工作区存储目录");
    let layout_directory = directory.path().to_path_buf();
    let bounds_path = directory.path().join("bounds.json");
    cx.on_release(move |_, _| drop(directory)).detach();
    workspace_in_dir(project, layout_directory, bounds_path, window, cx)
}

/// 每个工作区使用独立的持久化目录；夹具不读取或覆盖用户布局。
pub(crate) fn empty_workspace(
    languages: Arc<LanguageRegistry>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Workspace {
    let project = empty_project(languages, cx);
    workspace_with_project(project, window, cx)
}

pub(crate) fn empty_project(languages: Arc<LanguageRegistry>, cx: &mut App) -> Entity<Project> {
    cx.new(|cx| Project::empty_with_watcher(languages, Arc::new(QuietWatcher), cx))
}

pub(crate) fn empty_project_default(cx: &mut App) -> Entity<Project> {
    empty_project(Arc::new(LanguageRegistry::new()), cx)
}

struct TestStorage {
    _directory: tempfile::TempDir,
}

impl gpui::Global for TestStorage {}

pub(crate) fn init_test_storage(cx: &mut App) {
    if cx.has_global::<TestStorage>() {
        return;
    }
    let directory = tempfile::tempdir().expect("应创建独立的工作区存储目录");
    cx.set_global(WorkspaceStorage::new(directory.path().to_path_buf()));
    cx.set_global(TestStorage {
        _directory: directory,
    });
}
