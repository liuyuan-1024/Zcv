use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{App, Context, Entity, TestAppContext, VisualTestContext, Window};

use zcv_actions::DeployProjectSearch;
use zcv_editor::init;
use zcv_fs_watch::{FsEventStream, FsWatcher, Watcher};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::ExcerptRange;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, TextRange};
use zcv_workspace::{WindowZoom, WorkspaceStorage};

use super::*;

struct PassiveWatcher {
    watcher: FsWatcher,
}

impl PassiveWatcher {
    fn new() -> Self {
        Self {
            watcher: FsWatcher::new(),
        }
    }
}

impl Watcher for PassiveWatcher {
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

fn test_workspace(root: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) -> Workspace {
    test_workspace_with_roots(vec![root], window, cx)
}

fn test_workspace_with_roots(
    roots: Vec<PathBuf>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Workspace {
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            roots,
            Arc::new(PassiveWatcher::new()),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    init_test_storage(cx);
    Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
}

#[gpui::test]
fn reopening_project_search_reuses_view_and_focuses_query(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let registry = Arc::new(LanguageRegistry::new());
    cx.update(|cx| init(cx, registry));
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        test_workspace(directory.path().to_path_buf(), window, cx)
    });
    workspace.update_in(cx, |workspace, window, cx| {
        crate::install(workspace, window, cx);
        crate::deploy_project_search(workspace, window, cx);
    });
    let view = workspace.read_with(cx, project_search_view);
    let bar = view.read_with(cx, |view, _| view.search_bar.clone());
    assert!(bar.read_with(cx, |bar, _| bar.has_target()));

    workspace.update_in(cx, |workspace, window, cx| {
        crate::deploy_project_search(workspace, window, cx);
    });

    assert_eq!(workspace.read_with(cx, project_search_view), view);
    let focus = bar.read_with(cx, |bar, cx| bar.query_focus_handle(cx));
    cx.update(|window, _| assert!(focus.is_focused(window)));

    cx.dispatch_action(DeployProjectSearch);
    assert_eq!(workspace.read_with(cx, project_search_view), view);
    cx.update(|window, _| assert!(focus.is_focused(window)));
}

#[gpui::test]
fn project_search_folds_all_files_in_one_display_update(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let registry = Arc::new(LanguageRegistry::new());
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![directory.path().to_path_buf()],
            Arc::new(PassiveWatcher::new()),
            registry.clone(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    let view = cx.new(|cx| ProjectSearchView::new(project, cx));
    let source = |path: &str, text: &str, cx: &mut TestAppContext| {
        let buffer = Buffer::from_text(text.into(), BufferConfig::default()).unwrap();
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(path.into(), FileDiskState::Historic)),
                registry.clone(),
                cx,
            )
        })
    };
    let first = source("src/first.rs", "a\nb\nc\nd\n", cx);
    let second = source("src/second.rs", "x\ny\n", cx);
    view.update(cx, |view, cx| {
        view.excerpts.update(cx, |buffer, cx| {
            buffer.set_excerpts_for_path(
                vec![
                    ExcerptRange::line_range(first.clone(), 0..1, cx),
                    ExcerptRange::line_range(first, 2..3, cx),
                ],
                cx,
            );
            buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..1, cx)], cx);
        });
    });
    cx.run_until_parked();

    let editor = cx.read_entity(&view, |view, _| view.results_editor.clone());
    let ids = cx.read_entity(&editor, |editor, cx| editor.file_buffer_ids(cx));
    assert_eq!(ids.len(), 2, "同一文件的多个结果窗口只计一次");
    let events = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = events.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            if matches!(event, EditorEvent::BufferFoldChanged) {
                observed.set(observed.get() + 1);
            }
        })
    });
    editor.update(cx, |editor, cx| editor.set_all_buffers_folded(true, cx));
    cx.run_until_parked();
    assert_eq!(events.get(), 1, "折叠全部文件只发布一次事件");
    cx.read_entity(&editor, |editor, cx| {
        assert!(ids.iter().all(|id| editor.is_buffer_folded(*id, cx)));
    });

    editor.update(cx, |editor, cx| editor.set_all_buffers_folded(true, cx));
    cx.run_until_parked();
    assert_eq!(events.get(), 1, "重复折叠不产生事件");

    editor.update(cx, |editor, cx| editor.set_all_buffers_folded(false, cx));
    cx.run_until_parked();
    assert_eq!(events.get(), 2, "展开全部文件也只发布一次事件");
    cx.read_entity(&editor, |editor, cx| {
        assert!(ids.iter().all(|id| !editor.is_buffer_folded(*id, cx)));
    });
}

#[gpui::test]
async fn project_search_orders_roots_by_root_id_not_absolute_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let later = directory.path().join("z-root");
    let earlier = directory.path().join("a-root");
    fs::create_dir_all(&later).expect("应创建后加入的根");
    fs::create_dir_all(&earlier).expect("应创建先加入的根");
    fs::write(later.join("same.txt"), "needle\n").expect("应创建文件");
    fs::write(earlier.join("same.txt"), "needle\n").expect("应创建文件");
    let later = AbsolutePathBuf::canonicalize(&later)
        .expect("根应可规范化")
        .into_path_buf();
    let earlier = AbsolutePathBuf::canonicalize(&earlier)
        .expect("根应可规范化")
        .into_path_buf();
    cx.update(|cx| init(cx, Arc::new(LanguageRegistry::new())));

    // 根加入顺序与绝对路径字典序相反：先 z-root，后 a-root。
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        test_workspace_with_roots(vec![later, earlier], window, cx)
    });
    workspace.update_in(cx, |workspace, window, cx| {
        deploy(workspace, None, window, cx)
    });
    let view = workspace.read_with(cx, project_search_view);
    view.update_in(cx, |view, window, cx| {
        view.run_search(
            SearchQuery {
                query: "needle".into(),
                ..Default::default()
            },
            window,
            cx,
        )
    });
    cx.run_until_parked();

    let display_paths = view.update(cx, |view, cx| {
        let snapshot = view.excerpts.update(cx, |buffer, cx| buffer.snapshot(cx));
        snapshot
            .excerpts()
            .map(|excerpt| excerpt.display_path().to_path_buf())
            .collect::<Vec<_>>()
    });
    assert_eq!(display_paths.len(), 2);
    assert_eq!(
        display_paths,
        vec![
            PathBuf::from("z-root/same.txt"),
            PathBuf::from("a-root/same.txt"),
        ],
        "跨根结果必须按根 id 顺序装配，不能按绝对路径重排"
    );
}

#[gpui::test]
async fn nested_root_file_is_searched_exactly_once_by_inner_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let outer = directory.path().join("outer");
    let inner = outer.join("packages/app");
    fs::create_dir_all(&inner).expect("应创建嵌套根");
    fs::write(inner.join("same.txt"), "needle\n").expect("应创建文件");
    let outer = AbsolutePathBuf::canonicalize(&outer)
        .expect("根应可规范化")
        .into_path_buf();
    let inner = AbsolutePathBuf::canonicalize(&inner)
        .expect("根应可规范化")
        .into_path_buf();
    cx.update(|cx| init(cx, Arc::new(LanguageRegistry::new())));

    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        test_workspace_with_roots(vec![outer, inner], window, cx)
    });
    workspace.update_in(cx, |workspace, window, cx| {
        deploy(workspace, None, window, cx)
    });
    let view = workspace.read_with(cx, project_search_view);
    view.update_in(cx, |view, window, cx| {
        view.run_search(
            SearchQuery {
                query: "needle".into(),
                ..Default::default()
            },
            window,
            cx,
        )
    });
    cx.run_until_parked();

    let display_paths = view.update(cx, |view, cx| {
        let snapshot = view.excerpts.update(cx, |buffer, cx| buffer.snapshot(cx));
        snapshot
            .excerpts()
            .map(|excerpt| excerpt.display_path().to_path_buf())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        display_paths,
        vec![PathBuf::from("app/same.txt")],
        "嵌套根内的文件只能由最内层根产出一次"
    );
}

#[gpui::test]
async fn project_search_installs_background_loaded_results(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    fs::write(root.join("result.txt"), "needle\n").expect("应创建命中文件");
    cx.update(|cx| init(cx, Arc::new(LanguageRegistry::new())));

    let (workspace, cx) = cx.add_window_view(move |window, cx| test_workspace(root, window, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        deploy(workspace, None, window, cx)
    });
    let view = workspace.read_with(cx, project_search_view);
    view.update_in(cx, |view, window, cx| {
        view.run_search(
            SearchQuery {
                query: "needle".into(),
                ..Default::default()
            },
            window,
            cx,
        )
    });
    cx.run_until_parked();

    assert_eq!(
        view.read_with(cx, |view, cx| SearchableItem::search_count(view, cx).0),
        1,
        "后台加载的命中文档应经唯一 Editor 管线展示"
    );
    let display_paths = view.update(cx, |view, cx| {
        let snapshot = view.excerpts.update(cx, |buffer, cx| buffer.snapshot(cx));
        snapshot
            .excerpts()
            .map(|excerpt| excerpt.display_path().to_path_buf())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        display_paths,
        vec![PathBuf::from("result.txt")],
        "单根项目搜索结果应省略根标签"
    );
}

/// 回归：布局恢复出的项目搜索标签必须与 deploy 新建的一样接上工作区的打开订阅。
///
/// 漏接时点击「打开文件」与 alt-enter 都只发出事件而无人处理，表现为搜索结果无法打开文件。
#[gpui::test]
async fn restored_project_search_tab_opens_excerpt_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    let file = root.join("needle.txt");
    fs::write(&file, "needle").expect("应创建测试文件");
    // 打开文件经 ItemProvider 注册表分发，测试同样需要文本 Provider。
    cx.update(|cx| init(cx, Arc::new(LanguageRegistry::new())));

    let provider = ProjectSearchSerializedItemProvider;
    let (workspace, cx) = cx.add_window_view({
        let root = root.clone();
        move |window, cx| test_workspace(root, window, cx)
    });

    // 按布局恢复路径重建项目搜索标签，再像 restore_pane 一样放进 Pane。
    let state = serde_json::to_value(ProjectSearchState {
        query: "needle".into(),
        options: MatchOptions::default(),
    })
    .expect("搜索栏状态应可序列化");
    let restored = workspace.update_in(cx, |workspace, window, cx| {
        provider.restore(state, workspace.project().clone(), window, cx)
    });
    let item = restored.await.expect("项目搜索标签应可恢复");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_item(item, window, cx)
    });

    let view = cx.read_entity(&workspace, |workspace, cx| {
        workspace
            .active_pane()
            .read(cx)
            .tabs()
            .find_map(|item| item.act_as::<ProjectSearchView>(cx))
            .expect("恢复出的标签应是项目搜索视图")
    });

    cx.read_entity(&view, |view, cx| {
        assert!(
            view.search_bar.read(cx).visible(),
            "恢复的标签应重新打开搜索栏"
        );
        assert_eq!(
            view.search_bar.read(cx).query_text(cx),
            "needle",
            "查询状态应由共享搜索栏恢复"
        );
    });

    // 命中片段请求打开源文件：与点击「打开文件」和 alt-enter 发出的事件同一条路径。
    view.update(cx, |_, cx| {
        cx.emit(ProjectSearchEvent::OpenExcerptsRequested(vec![
            ExcerptLocation {
                path: file.clone(),
                source_range: TextRange::new(ByteOffset::ZERO, ByteOffset::ZERO)
                    .expect("同点源范围必须有效"),
            },
        ]));
    });
    cx.run_until_parked();

    cx.read_entity(&workspace, |workspace, cx| {
        let opened: Vec<_> = workspace
            .active_pane()
            .read(cx)
            .tabs()
            .filter_map(|item| item.item_path(cx))
            .collect();
        assert!(
            opened.contains(&file),
            "恢复的项目搜索标签应能打开命中文件，实际标签：{opened:?}"
        );
    });
}

/// 回归：项目搜索视图与其搜索栏之间不得互相强引用。
///
/// 视图持有 SearchBar，SearchBar 又曾强持有视图作为搜索目标，构成环；
/// 关闭标签/面板（不触发活动 Item 变化、因而不会清 target）时两者都无法释放。
/// 目标改为弱句柄后，释放外部强引用即可让视图与搜索栏一起释放。
#[gpui::test]
fn project_search_view_and_search_bar_release_together(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![directory.path().to_path_buf()],
            Arc::new(PassiveWatcher::new()),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    let view = cx.new(|cx| ProjectSearchView::new(project, cx));
    let search_bar = cx.read_entity(&view, |view, _| view.search_bar.clone());
    let weak_view = view.downgrade();
    let weak_search_bar = search_bar.downgrade();

    // 模拟工具项激活：搜索栏把视图登记为自搜索目标。
    let (_, visual) = cx.add_window_view(|window, cx| {
        let toolbar = cx.new(ProjectSearchToolbar::new);
        toolbar.update(cx, |toolbar, cx| {
            toolbar.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx);
        });
        gpui::Empty
    });
    visual.run_until_parked();

    assert!(
        !search_bar.read_with(visual, |bar, _| bar.has_target()),
        "工具栏释放时应解绑仍然存活的视图会话"
    );
    drop(search_bar);
    drop(view);
    // 实体释放分多轮 effect 完成：逐轮刷新直到视图与搜索栏都被回收。
    for _ in 0..4 {
        visual.update(|_, _| {});
        visual.run_until_parked();
    }

    assert!(
        weak_view.upgrade().is_none(),
        "视图在外部强引用释放后应被回收（不再被搜索栏强持有）"
    );
    assert!(
        weak_search_bar.upgrade().is_none(),
        "搜索栏应随视图一起释放"
    );
}

/// 打开项目搜索后应直接聚焦查询输入框；Item 主焦点默认落在结果编辑器上。
#[gpui::test]
async fn deploying_project_search_focuses_query_input(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    cx.update(|cx| init(cx, Arc::new(LanguageRegistry::new())));

    let (workspace, cx) = cx.add_window_view({
        let root = root.clone();
        move |window, cx| test_workspace(root, window, cx)
    });

    // 首次打开：新建项目搜索标签。
    workspace.update_in(cx, |workspace, window, cx| {
        deploy(workspace, None, window, cx);
    });
    cx.run_until_parked();
    assert_query_input_focused(&workspace, cx, "新建标签后");

    // 已有标签：先把焦点移回结果编辑器，再重新打开项目搜索。
    let results_focus = cx.read_entity(&workspace, |workspace, cx| {
        project_search_view(workspace, cx)
            .read(cx)
            .results_editor
            .read(cx)
            .focus_handle()
    });
    cx.update(|window, cx| window.focus(&results_focus, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        deploy(workspace, None, window, cx);
    });
    cx.run_until_parked();
    assert_query_input_focused(&workspace, cx, "已有标签重新打开后");
}

#[gpui::test]
async fn cmd_f_in_project_search_results_reuses_project_query(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    let result_path = root.join("result.txt");
    cx.update(|cx| init(cx, Arc::new(LanguageRegistry::new())));

    let (workspace, cx) = cx.add_window_view(move |window, cx| test_workspace(root, window, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        crate::install(workspace, window, cx);
        deploy(workspace, Some("alpha".into()), window, cx);
    });
    let view = workspace.read_with(cx, project_search_view);
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            Buffer::from_text("alpha beta\n".into(), BufferConfig::default()).unwrap(),
            Some(FileHandle::new(result_path, FileDiskState::Historic)),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    view.update_in(cx, |view, window, cx| {
        view.excerpts.update(cx, |buffer, cx| {
            buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx)
        });
        view.results_editor.update(cx, |editor, cx| {
            SearchableItem::search(
                editor,
                &SearchQuery {
                    query: "alpha".into(),
                    case_sensitive: false,
                    whole_word: false,
                    regex: false,
                },
                window,
                cx,
            )
        });
    });
    assert!(
        view.read_with(cx, |view, cx| SearchableItem::search_count(view, cx).0) > 0,
        "项目查询应先产生可聚焦的结果"
    );
    let results_focus = view.read_with(cx, |view, cx| view.results_editor.read(cx).focus_handle());
    cx.update(|window, cx| window.focus(&results_focus, cx));
    cx.refresh().unwrap();
    cx.dispatch_action(DeployFind);

    let query_focus = view.read_with(cx, |view, cx| {
        let bar = view.search_bar.read(cx);
        assert!(bar.visible(), "项目搜索栏应随 Item 常驻");
        assert_eq!(bar.query_text(cx), "alpha", "Cmd-F 不应覆盖项目查询");
        bar.query_focus_handle(cx)
    });
    cx.update(|window, _| assert!(query_focus.is_focused(window)));
    cx.dispatch_action(DeployFind);
    cx.update(|window, _| assert!(query_focus.is_focused(window)));
    assert_eq!(
        view.read_with(cx, |view, cx| view.search_bar.read(cx).query_text(cx)),
        "alpha",
    );
}

fn project_search_view(workspace: &Workspace, cx: &App) -> Entity<ProjectSearchView> {
    workspace
        .active_pane()
        .read(cx)
        .tabs()
        .find_map(|item| item.act_as::<ProjectSearchView>(cx))
        .expect("应存在项目搜索标签")
}

fn assert_query_input_focused(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    context: &str,
) {
    let input_focus = cx.read_entity(workspace, |workspace, cx| {
        project_search_view(workspace, cx)
            .read(cx)
            .search_bar
            .read(cx)
            .query_focus_handle(cx)
    });
    cx.update(|window, _| {
        assert!(input_focus.is_focused(window), "{context}应聚焦查询输入框");
    });
}

struct TestStorage {
    _directory: tempfile::TempDir,
}

impl gpui::Global for TestStorage {}

fn init_test_storage(cx: &mut App) {
    if cx.has_global::<TestStorage>() {
        return;
    }
    let directory = tempfile::tempdir().expect("应创建独立的工作区存储目录");
    cx.set_global(WorkspaceStorage::new(directory.path().to_path_buf()));
    cx.set_global(TestStorage {
        _directory: directory,
    });
}
