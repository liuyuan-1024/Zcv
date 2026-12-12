use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use gpui::{
    AppContext, Context, Entity, FocusHandle, Render, TestAppContext, VisualTestContext, Window,
    div,
};

use zcv_fs_watch::{FsEventStream, FsWatcher, Watcher};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_workspace::{WindowZoom, WorkspaceStorage};

use super::super::*;

/// 项目树测试使用的无事件监听器，避免真实 OS 事件从后台线程唤醒 GPUI 测试调度器。
pub(super) struct TestWatcher {
    pub(super) watcher: FsWatcher,
}

impl TestWatcher {
    pub(super) fn new() -> Self {
        Self {
            watcher: FsWatcher::new(),
        }
    }
}

impl Watcher for TestWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, latency: Duration) -> FsEventStream {
        self.watcher.watch(latency)
    }
}

/// 测试用语言注册表；生产装配层创建应用级唯一实例，测试各自提供一份。
pub(super) fn test_languages() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

pub(super) fn test_project(root: PathBuf, cx: &mut TestAppContext) -> Entity<Project> {
    cx.new(|cx| {
        Project::new_with_watcher(
            vec![root],
            Arc::new(TestWatcher::new()),
            test_languages(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    })
}

pub(super) fn test_tree(
    project: Entity<Project>,
    cx: &mut Context<ProjectTreePanel>,
) -> ProjectTreePanel {
    let owner_project = project.clone();
    let owner = cx
        .open_window(gpui::WindowOptions::default(), move |window, cx| {
            cx.new(|cx| {
                init_test_storage(cx);
                Workspace::new_with_project(
                    owner_project,
                    WindowZoom::default(),
                    window,
                    cx,
                    |_, _, _| {},
                )
            })
        })
        .expect("应创建测试工作区窗口");
    let workspace = owner.root(cx).expect("应读取测试工作区");
    ProjectTreePanel::new(project, workspace.downgrade(), cx)
}

pub(super) fn abs(path: impl Into<PathBuf>) -> AbsolutePathBuf {
    let path = path.into();
    AbsolutePathBuf::canonicalize(&path)
        .or_else(|_| AbsolutePathBuf::new(path))
        .expect("测试树路径必须是绝对路径")
}

pub(super) struct TestView;

impl Render for TestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) struct WorkspaceTreeHost {
    pub(super) workspace: Entity<Workspace>,
    pub(super) tree: Entity<ProjectTreePanel>,
}

impl Render for WorkspaceTreeHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .child(self.workspace.clone())
            .child(div().absolute().inset_0().child(self.tree.clone()))
    }
}

pub(super) fn workspace_tree(
    project: Entity<Project>,
    cx: &mut TestAppContext,
) -> (
    Entity<ProjectTreePanel>,
    Entity<Workspace>,
    &mut VisualTestContext,
) {
    let (host, visual) = cx.add_window_view(|window, cx| {
        let languages = project.read(cx).language_registry();
        zcv_editor::init(cx, languages);
        let workspace = cx.new(|cx| {
            init_test_storage(cx);
            Workspace::new_with_project(
                project.clone(),
                WindowZoom::default(),
                window,
                cx,
                |_, _, _| {},
            )
        });
        let tree = cx.new(|cx| ProjectTreePanel::new(project, workspace.downgrade(), cx));
        WorkspaceTreeHost { workspace, tree }
    });
    let (tree, workspace) =
        visual.read_entity(&host, |host, _| (host.tree.clone(), host.workspace.clone()));
    visual.run_until_parked();
    (tree, workspace, visual)
}

pub(super) struct TreeFocusHost {
    pub(super) tree: Entity<ProjectTreePanel>,
    pub(super) editor_focus: FocusHandle,
}

impl Render for TreeFocusHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(self.tree.clone())
            .child(div().track_focus(&self.editor_focus))
    }
}

pub(super) fn focus_tree(tree: &Entity<ProjectTreePanel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let focus = tree.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
}

/// 创建带一个初始提交的临时 git 仓库，返回 (仓库根, 目录句柄)。
pub(super) fn test_git_repo() -> (PathBuf, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = abs(temp_dir.path()).into_path_buf();
    let run = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .expect("应执行成功");
        assert!(
            output.status.success(),
            "git {:?} 失败：{}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run(&["init", "-q", "-b", "master"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").expect("应写入初始文件");
    run(&["add", "tracked.txt"]);
    run(&["commit", "-q", "-m", "initial"]);
    (root, temp_dir)
}

/// 创建含 a/b/c 三个文件的项目并返回 (临时目录, Project, 各文件路径)。
/// 行序固定为 [根, a.txt, b.txt, c.txt]，供点击坐标计算。
pub(super) fn three_file_project(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<Project>,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    let file_c = root.join("c.txt");
    fs::write(&file_a, "a").expect("应创建测试文件");
    fs::write(&file_b, "b").expect("应创建测试文件");
    fs::write(&file_c, "c").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    (directory, project, file_a, file_b, file_c)
}

// ═══ M3：剪贴板、粘贴与冲突确认 ═══════════════════════════

/// 构造含目标目录的测试项目：root/{a.txt, b.txt, dst/}，返回
/// (临时目录, project, root, a.txt, b.txt, dst)。
pub(super) fn paste_project(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<Project>,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    let target = root.join("dst");
    fs::write(&file_a, "a").expect("应创建测试文件");
    fs::write(&file_b, "b").expect("应创建测试文件");
    fs::create_dir(&target).expect("应创建目标目录");
    let project = test_project(root.clone(), cx);
    (directory, project, root, file_a, file_b, target)
}

/// 构造含三个文件与目标目录的拖拽测试项目：root/{a.txt, b.txt, c.txt, dst/}，返回
/// (临时目录, project, root, a.txt, b.txt, c.txt, dst)。
/// 行序固定为 [根, dst, a.txt, b.txt, c.txt]（目录先于文件），供点击/拖拽坐标计算。
pub(super) fn drag_project(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<Project>,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    let file_c = root.join("c.txt");
    let target = root.join("dst");
    fs::write(&file_a, "a").expect("应创建测试文件");
    fs::write(&file_b, "b").expect("应创建测试文件");
    fs::write(&file_c, "c").expect("应创建测试文件");
    fs::create_dir(&target).expect("应创建目标目录");
    let project = test_project(root.clone(), cx);
    (directory, project, root, file_a, file_b, file_c, target)
}

struct TestStorage {
    _directory: tempfile::TempDir,
}

impl gpui::Global for TestStorage {}

pub(super) fn init_test_storage(cx: &mut App) {
    if cx.has_global::<TestStorage>() {
        return;
    }
    let directory = tempfile::tempdir().expect("应创建独立的工作区存储目录");
    cx.set_global(WorkspaceStorage::new(directory.path().to_path_buf()));
    cx.set_global(TestStorage {
        _directory: directory,
    });
}

/// 返回计算项目树第 `row` 行命中纵坐标的闭包（含顶部 [`tree_vertical_inset`] 留白）。
pub(super) fn tree_row_y(cx: &mut VisualTestContext) -> impl Fn(usize) -> Pixels + use<> {
    let (top, height) = cx.update(|window, cx| {
        (
            zcv_ui::tree_vertical_inset(window, cx),
            zcv_ui::row_height(window, cx),
        )
    });
    move |row| top + height * row as f32 + px(1.)
}
