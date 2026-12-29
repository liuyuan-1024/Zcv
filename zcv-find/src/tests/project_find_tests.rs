use std::{fs, path::PathBuf, sync::Arc};

use gpui::{App, Context, Entity, TestAppContext, VisualTestContext, Window};

use zcv_actions::DeployProjectFind;
use zcv_editor::init;
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::ExcerptRange;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, TextRange};
use zcv_workspace::{PaneToolbarItemLocation, PaneToolbarItemView, WindowZoom, WorkspaceStorage};

use super::*;
use crate::{FindToolbar, tests::support::TestWatcher};

fn test_workspace_with_roots(
    roots: Vec<PathBuf>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Workspace {
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            roots,
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    init_test_storage(cx);
    Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
}

fn setup_workspace(
    cx: &mut TestAppContext,
    roots: Vec<PathBuf>,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| init(cx, Arc::new(LanguageRegistry::new())));
    cx.add_window_view(move |window, cx| test_workspace_with_roots(roots, window, cx))
}

fn canonical_root(path: &std::path::Path) -> PathBuf {
    AbsolutePathBuf::canonicalize(path)
        .expect("根应可规范化")
        .into_path_buf()
}

fn run_search_and_display_paths(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    query: &str,
) -> (Entity<ProjectFindView>, Vec<PathBuf>) {
    workspace.update_in(cx, |workspace, window, cx| {
        deploy(workspace, None, window, cx)
    });
    let view = workspace.read_with(cx, project_find_view);
    view.update_in(cx, |view, window, cx| {
        view.run_search(
            SearchQuery {
                query: query.into(),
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
            .collect()
    });
    (view, display_paths)
}

#[gpui::test]
fn reopening_project_find_reuses_view_and_focuses_query(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let (workspace, cx) = setup_workspace(cx, vec![directory.path().to_path_buf()]);
    workspace.update_in(cx, |workspace, window, cx| {
        crate::install(workspace, window, cx);
        crate::deploy_project_find(workspace, window, cx);
    });
    cx.run_until_parked();
    let view = workspace.read_with(cx, project_find_view);
    let bar = view.read_with(cx, |view, _| view.find_bar.clone());
    assert!(bar.read_with(cx, |bar, _| bar.has_target()));
    assert_query_input_focused(&workspace, cx, "新建标签后");

    // 焦点移回结果编辑器后，再次打开项目内查找应复用视图并重新聚焦查询框。
    let results_focus = view.read_with(cx, |v, cx| v.results_editor.read(cx).focus_handle());
    cx.update(|window, cx| window.focus(&results_focus, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        crate::deploy_project_find(workspace, window, cx);
    });
    assert_eq!(workspace.read_with(cx, project_find_view), view);
    assert_query_input_focused(&workspace, cx, "已有标签重新打开后");

    cx.dispatch_action(DeployProjectFind);
    assert_eq!(workspace.read_with(cx, project_find_view), view);
    assert_query_input_focused(&workspace, cx, "动作触发后");
}

#[gpui::test]
fn project_find_folds_all_files_in_one_display_update(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let registry = Arc::new(LanguageRegistry::new());
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![directory.path().to_path_buf()],
            Arc::new(TestWatcher),
            registry.clone(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    let view = cx.new(|cx| ProjectFindView::new(project, cx));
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

    for (fold, expected_events) in [(true, 1), (true, 1), (false, 2)] {
        editor.update(cx, |editor, cx| editor.set_all_buffers_folded(fold, cx));
        cx.run_until_parked();
        assert_eq!(events.get(), expected_events);
        cx.read_entity(&editor, |editor, cx| {
            assert!(
                ids.iter()
                    .all(|id| editor.is_buffer_folded(*id, cx) == fold)
            );
        });
    }
}

#[gpui::test]
async fn project_find_orders_roots_by_root_id_not_absolute_path(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let later = directory.path().join("z-root");
    let earlier = directory.path().join("a-root");
    fs::create_dir_all(&later).unwrap();
    fs::create_dir_all(&earlier).unwrap();
    fs::write(later.join("same.txt"), "needle\n").unwrap();
    fs::write(earlier.join("same.txt"), "needle\n").unwrap();

    // 根加入顺序与绝对路径字典序相反：先 z-root，后 a-root。
    let (workspace, cx) =
        setup_workspace(cx, vec![canonical_root(&later), canonical_root(&earlier)]);
    let (_, display_paths) = run_search_and_display_paths(&workspace, cx, "needle");
    assert_eq!(
        display_paths,
        vec![
            PathBuf::from("z-root/same.txt"),
            PathBuf::from("a-root/same.txt")
        ],
        "跨根结果必须按根 id 顺序装配，不能按绝对路径重排"
    );
}

#[gpui::test]
async fn nested_root_file_is_searched_exactly_once_by_inner_root(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let outer = directory.path().join("outer");
    let inner = outer.join("packages/app");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("same.txt"), "needle\n").unwrap();

    let (workspace, cx) = setup_workspace(cx, vec![canonical_root(&outer), canonical_root(&inner)]);
    let (_, display_paths) = run_search_and_display_paths(&workspace, cx, "needle");
    assert_eq!(
        display_paths,
        vec![PathBuf::from("app/same.txt")],
        "嵌套根内的文件只能由最内层根产出一次"
    );
}

#[gpui::test]
async fn project_find_installs_background_loaded_results(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let root = canonical_root(directory.path());
    fs::write(root.join("result.txt"), "needle\n").unwrap();

    let (workspace, cx) = setup_workspace(cx, vec![root]);
    let (view, display_paths) = run_search_and_display_paths(&workspace, cx, "needle");
    assert_eq!(
        view.read_with(cx, |view, cx| SearchableItem::search_count(view, cx).0),
        1,
        "后台加载的命中文档应经唯一 Editor 管线展示"
    );
    assert_eq!(
        display_paths,
        vec![PathBuf::from("result.txt")],
        "单根项目内查找结果应省略根标签"
    );
}

/// 回归：布局恢复出的项目内查找标签必须与 deploy 新建的一样接上工作区的打开订阅。
#[gpui::test]
async fn restored_project_find_tab_opens_excerpt_files(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let root = canonical_root(directory.path());
    let file = root.join("needle.txt");
    fs::write(&file, "needle").unwrap();

    let (workspace, cx) = setup_workspace(cx, vec![root]);
    let state = serde_json::to_value(ProjectFindState {
        query: "needle".into(),
        options: MatchOptions::default(),
    })
    .unwrap();
    let restored = workspace.update_in(cx, |workspace, window, cx| {
        ProjectFindSerializedItemProvider.restore(state, workspace.project().clone(), window, cx)
    });
    let item = restored.await.expect("项目内查找标签应可恢复");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_item(item, window, cx)
    });

    let view = workspace.read_with(cx, project_find_view);
    cx.read_entity(&view, |view, cx| {
        assert!(
            view.find_bar.read(cx).visible(),
            "恢复的标签应重新打开查找栏"
        );
        assert_eq!(view.find_bar.read(cx).query_text(cx), "needle");
    });

    view.update(cx, |_, cx| {
        cx.emit(ProjectFindEvent::OpenExcerptsRequested(vec![
            ExcerptLocation {
                path: file.clone(),
                source_range: TextRange::new(ByteOffset::ZERO, ByteOffset::ZERO).unwrap(),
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
            "恢复的项目内查找标签应能打开命中文件，实际标签：{opened:?}"
        );
    });
}

/// 回归：项目内查找视图与其查找栏之间不得互相强引用，关闭后应一起释放。
#[gpui::test]
fn project_find_view_and_find_bar_release_together(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![directory.path().to_path_buf()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .unwrap()
    });
    let view = cx.new(|cx| ProjectFindView::new(project, cx));
    let find_bar = cx.read_entity(&view, |view, _| view.find_bar.clone());
    let weak_view = view.downgrade();
    let weak_find_bar = find_bar.downgrade();

    let (_, visual) = cx.add_window_view(|window, cx| {
        let controls = cx.new(FindToolbar::<ProjectFindView>::new);
        let location = controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx)
        });
        assert_eq!(location, PaneToolbarItemLocation::PrimaryLeft);
        assert!(find_bar.read(cx).has_target());
        gpui::Empty
    });
    visual.run_until_parked();

    assert!(
        !find_bar.read_with(visual, |bar, _| bar.has_target()),
        "工具栏释放时应解绑视图会话"
    );
    drop(find_bar);
    drop(view);
    for _ in 0..4 {
        visual.update(|_, _| {});
        visual.run_until_parked();
    }

    assert!(
        weak_view.upgrade().is_none(),
        "视图在外部强引用释放后应被回收"
    );
    assert!(weak_find_bar.upgrade().is_none(), "查找栏应随视图一起释放");
}

#[gpui::test]
async fn cmd_f_in_project_find_results_reuses_project_query(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let root = canonical_root(directory.path());
    let result_path = root.join("result.txt");

    let (workspace, cx) = setup_workspace(cx, vec![root]);
    workspace.update_in(cx, |workspace, window, cx| {
        crate::install(workspace, window, cx);
        deploy(workspace, Some("alpha".into()), window, cx);
    });
    let view = workspace.read_with(cx, project_find_view);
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
                    ..Default::default()
                },
                window,
                cx,
            )
        });
    });
    assert!(view.read_with(cx, |view, cx| SearchableItem::search_count(view, cx).0) > 0);
    let results_focus = view.read_with(cx, |view, cx| view.results_editor.read(cx).focus_handle());
    cx.update(|window, cx| window.focus(&results_focus, cx));
    cx.refresh().unwrap();
    cx.dispatch_action(DeployDocumentFind);

    let query_focus = view.read_with(cx, |view, cx| {
        let bar = view.find_bar.read(cx);
        assert!(bar.visible(), "项目内查找栏应随 Item 常驻");
        assert_eq!(bar.query_text(cx), "alpha", "Cmd-F 不应覆盖项目查询");
        bar.query_focus_handle(cx)
    });
    cx.update(|window, _| assert!(query_focus.is_focused(window)));
    cx.dispatch_action(DeployDocumentFind);
    cx.update(|window, _| assert!(query_focus.is_focused(window)));
    assert_eq!(
        view.read_with(cx, |v, cx| v.find_bar.read(cx).query_text(cx)),
        "alpha"
    );
}

fn project_find_view(workspace: &Workspace, cx: &App) -> Entity<ProjectFindView> {
    workspace
        .active_pane()
        .read(cx)
        .tabs()
        .find_map(|item| item.act_as::<ProjectFindView>(cx))
        .expect("应存在项目内查找标签")
}

fn assert_query_input_focused(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    context: &str,
) {
    let input_focus = cx.read_entity(workspace, |workspace, cx| {
        project_find_view(workspace, cx)
            .read(cx)
            .find_bar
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
