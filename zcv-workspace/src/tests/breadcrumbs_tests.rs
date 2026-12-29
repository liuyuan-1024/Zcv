use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Modifiers,
    MouseButton, Render, SharedString, Task, TestAppContext, VisualTestContext, Window, div,
};
use zcv_actions::menu;
use zcv_language::LanguageRegistry;
use zcv_path::{AbsolutePathBuf, DisplayPath, ProjectRootDisplay, ProjectRootId, RelativePathBuf};
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};

use super::{Breadcrumbs, breadcrumb_segments};
use crate::{
    Item, ItemEvent, ItemProvider, LoadedFile, OpenOptions, PaneToolbarItemView, ResolvedFilePath,
    Workspace, register_item_provider,
    test_support::{QuietWatcher, workspace_with_project},
};

struct PathTestItem {
    path: PathBuf,
    focus: FocusHandle,
}

impl PathTestItem {
    fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            path,
            focus: cx.focus_handle(),
        }
    }
}

impl EventEmitter<ItemEvent> for PathTestItem {}
impl Focusable for PathTestItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for PathTestItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
    }
}
impl Item for PathTestItem {
    type Event = ItemEvent;
    fn tab_content_text(&self, _: &App) -> SharedString {
        "main.rs".into()
    }
    fn item_path(&self, _: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }
    fn breadcrumbs(
        &self,
        relative_path: Option<&Path>,
        _: &App,
    ) -> Option<(Vec<SharedString>, Option<gpui::Font>)> {
        let segments = relative_path
            .unwrap_or(&self.path)
            .components()
            .map(|c| SharedString::from(c.as_os_str().to_string_lossy().into_owned()))
            .collect();
        Some((segments, None))
    }
}

struct PathProvider;
impl ItemProvider for PathProvider {
    fn supports(&self, _: &Path, _: &App) -> bool {
        true
    }
    fn load(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        _: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        Task::ready(Ok(LoadedFile::new(path.clone(), move |cx| {
            Box::new(cx.new(|cx| PathTestItem::new(path, cx)))
        })))
    }
}

fn project_with_roots(roots: Vec<PathBuf>, cx: &mut TestAppContext) -> Entity<Project> {
    cx.new(|cx| {
        Project::new_with_watcher(
            roots,
            Arc::new(QuietWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目应创建成功")
    })
}

fn click_bounds(
    visual: &mut VisualTestContext,
    bounds: gpui::Bounds<gpui::Pixels>,
    button: MouseButton,
) {
    visual.simulate_mouse_down(bounds.center(), button, Modifiers::default());
    visual.simulate_mouse_up(bounds.center(), button, Modifiers::default());
    visual.run_until_parked();
}

#[test]
fn breadcrumb_segments_prefix_root_and_collapse_long_paths() {
    let directory = tempfile::tempdir().unwrap();
    let full_path = AbsolutePathBuf::canonicalize(directory.path()).unwrap();
    let display_path = DisplayPath::new(
        ProjectRootDisplay {
            id: ProjectRootId::new(1),
            label: "apps/frontend".into(),
            full_path,
        },
        RelativePathBuf::from_path(Path::new("src/main.rs")).unwrap(),
    );
    let segments = vec![SharedString::from("src"), SharedString::from("main.rs")];
    let active = display_path.root().full_path.as_path().join("src/main.rs");

    let with_root = breadcrumb_segments(segments.clone(), Some(&active), Some(&display_path), true);
    assert_eq!(
        with_root
            .iter()
            .map(|s| s.label.as_ref())
            .collect::<Vec<_>>(),
        ["apps/frontend", "src", "main.rs"]
    );
    assert_eq!(
        with_root
            .iter()
            .map(|s| s.directory.as_deref())
            .collect::<Vec<_>>(),
        [
            Some(display_path.root().full_path.as_path()),
            active.parent(),
            active.parent()
        ]
    );

    let without_root = breadcrumb_segments(segments, Some(&active), Some(&display_path), false);
    assert_eq!(
        without_root
            .iter()
            .map(|s| s.label.as_ref())
            .collect::<Vec<_>>(),
        ["src", "main.rs"]
    );

    // 深层路径折叠后省略号无目录目标，其余段目录目标保持对齐。
    let relative = PathBuf::from("a/b/c/d/e/f/g/h/i/j/k/l/m/file.rs");
    let deep_active = directory.path().join(&relative);
    let collapsed = breadcrumb_segments(
        relative
            .components()
            .map(|p| p.as_os_str().to_string_lossy().into_owned().into())
            .collect(),
        Some(&deep_active),
        None,
        false,
    );
    assert_eq!(collapsed.len(), 13);
    assert_eq!(collapsed[6].label.as_ref(), "⋯");
    assert!(collapsed[6].directory.is_none());
    for seg in &collapsed {
        if seg.label.as_ref() != "⋯" && seg.label.as_ref() != "file.rs" {
            assert_eq!(
                seg.directory
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy(),
                seg.label.as_ref()
            );
        }
    }
    assert_eq!(
        collapsed.last().unwrap().directory.as_deref(),
        deep_active.parent()
    );
}

#[gpui::test]
fn breadcrumbs_directory_menu_opens_siblings_and_nested_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| register_item_provider(PathProvider, cx));
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src/nested")).unwrap();
    for path in ["src/main.rs", "src/other.rs", "src/nested/child.rs"] {
        std::fs::write(dir.path().join(path), "").unwrap();
    }
    let root = AbsolutePathBuf::canonicalize(dir.path()).unwrap();
    let project = project_with_roots(vec![root.as_path().to_path_buf()], cx);
    let breadcrumbs = cx.new(|cx| Breadcrumbs::new(project.clone(), cx));
    let (workspace, visual) =
        cx.add_window_view(|window, cx| workspace_with_project(project.clone(), window, cx));
    workspace.update_in(visual, |ws: &mut Workspace, window, cx| {
        ws.active_pane()
            .read(cx)
            .toolbar()
            .clone()
            .update(cx, |tb, cx| tb.add_item(breadcrumbs.clone(), window, cx));
        ws.open_path(
            root.as_path().join("src/main.rs"),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();

    let active_path = |visual: &mut VisualTestContext| {
        workspace.read_with(visual, |ws, cx| {
            ws.active_pane()
                .read(cx)
                .active_item()
                .unwrap()
                .item_path(cx)
        })
    };
    let click_dir = |visual: &mut VisualTestContext| {
        let bounds = visual
            .debug_bounds("breadcrumb-path-0")
            .expect("应显示 src 目录");
        click_bounds(visual, bounds, MouseButton::Left);
    };

    click_dir(visual);
    assert!(breadcrumbs.read_with(visual, |v, _| v.context_menu.is_open()));
    visual.dispatch_action(menu::SelectLast);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    assert_eq!(
        active_path(visual),
        Some(root.as_path().join("src/other.rs"))
    );

    click_dir(visual);
    visual.dispatch_action(menu::SelectFirst);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    assert!(
        breadcrumbs.read_with(visual, |v, _| v.context_menu.is_open()),
        "选择子目录后应继续显示下拉列表"
    );
    visual.dispatch_action(menu::SelectFirst);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    assert_eq!(
        active_path(visual),
        Some(root.as_path().join("src/nested/child.rs"))
    );

    breadcrumbs.update_in(visual, |view, window, cx| {
        view.deploy_directory_menu(
            root.as_path().join("src"),
            gpui::point(gpui::px(0.0), gpui::px(0.0)),
            window,
            cx,
        );
        view.context_menu.dismiss(window, cx);
    });
    visual.run_until_parked();
    assert!(
        !breadcrumbs.read_with(visual, |v, _| v.context_menu.is_open()),
        "取消后后台读取不能重新弹出菜单"
    );
}

#[gpui::test]
fn resolved_file_path_distinguishes_in_project_and_external_paths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path()).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let external = AbsolutePathBuf::canonicalize(outside.path())
        .unwrap()
        .as_path()
        .join("notes.txt");

    let project = project_with_roots(vec![root.as_path().to_path_buf()], cx);
    cx.run_until_parked();

    let inside = root.as_path().join("src/main.rs");
    let nested_script = root.as_path().join("scripts").join("bundle-windows.ps1");
    cx.read_entity(&project, |project, _| {
        for (input, expected_rel) in [
            (inside.as_path(), Some("src/main.rs")),
            (nested_script.as_path(), Some("scripts/bundle-windows.ps1")),
            (root.as_path(), None),
            (external.as_path(), None),
        ] {
            let resolved = ResolvedFilePath::from_project(input, project).unwrap();
            assert_eq!(resolved.absolute.as_path(), input);
            assert_eq!(resolved.relative.as_deref(), expected_rel);
            if cfg!(target_os = "windows") && input == nested_script.as_path() {
                assert!(!resolved.absolute.to_string().contains('/'));
            }
        }
    });

    let source = root.as_path().join("src").join("lib.rs");
    let from_parts = ResolvedFilePath::from_parts(&source, Path::new("src/lib.rs")).unwrap();
    assert_eq!(from_parts.absolute.as_path(), source.as_path());
    assert_eq!(from_parts.relative.as_deref(), Some("src/lib.rs"));

    let external_parts = ResolvedFilePath::from_parts(&external, &external).unwrap();
    assert_eq!(external_parts.absolute.as_path(), external.as_path());
    assert_eq!(external_parts.relative, None);

    // 多根（含重名根）：相对路径前置消歧后的根标签，根自身返回根标签。
    let multi_dir = tempfile::tempdir().unwrap();
    let [first_root, second_root] = ["apps/frontend", "packages/frontend"].map(|rel| {
        let p = multi_dir.path().join(rel);
        std::fs::create_dir_all(p.join("src")).unwrap();
        AbsolutePathBuf::canonicalize(&p).unwrap()
    });
    let first_file = first_root.as_path().join("src").join("main.rs");
    let multi_project = project_with_roots(
        vec![
            first_root.as_path().to_path_buf(),
            second_root.as_path().to_path_buf(),
        ],
        cx,
    );
    cx.run_until_parked();

    cx.read_entity(&multi_project, |project, _| {
        for (input, expected_rel) in [
            (first_file.as_path(), Some("apps/frontend/src/main.rs")),
            (second_root.as_path(), Some("packages/frontend")),
        ] {
            let resolved = ResolvedFilePath::from_project(input, project).unwrap();
            assert_eq!(resolved.absolute.as_path(), input);
            assert_eq!(resolved.relative.as_deref(), expected_rel);
        }
    });
}

#[gpui::test]
fn breadcrumbs_right_click_opens_context_menu_and_copies_paths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path()).unwrap();
    let file = root.as_path().join("src").join("main.rs");
    let project = project_with_roots(vec![root.as_path().to_path_buf()], cx);
    cx.run_until_parked();

    let item = cx.new(|cx| PathTestItem::new(file.clone(), cx));
    let (breadcrumbs, visual) = cx.add_window_view(|_, cx| Breadcrumbs::new(project.clone(), cx));
    breadcrumbs.update_in(visual, |view, window, cx| {
        view.set_active_pane_item(Some(&item), window, cx);
    });
    visual.run_until_parked();

    let bounds = visual
        .debug_bounds("breadcrumbs-button")
        .expect("面包屑应已布局");
    click_bounds(visual, bounds, MouseButton::Right);
    assert!(
        visual.update(|_, cx| cx.read_from_clipboard()).is_none(),
        "右键面包屑不应直接写入剪贴板"
    );
    assert!(breadcrumbs.read_with(visual, |v, _| v.context_menu.is_open()));

    // 第一项「复制绝对路径」，第二项「复制相对路径」。
    let file_str = file.to_string_lossy().into_owned();
    for (steps, expected) in [(1, file_str.as_str()), (2, "src/main.rs")] {
        if steps > 1 {
            click_bounds(visual, bounds, MouseButton::Right);
        }
        for _ in 0..steps {
            visual.dispatch_action(menu::SelectNext);
        }
        visual.dispatch_action(menu::Confirm);
        visual.run_until_parked();
        let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some(expected));
        assert!(!breadcrumbs.read_with(visual, |v, _| v.context_menu.is_open()));
    }

    // 切换活动项应自动关闭已打开的上下文菜单。
    click_bounds(visual, bounds, MouseButton::Right);
    assert!(breadcrumbs.read_with(visual, |v, _| v.context_menu.is_open()));
    breadcrumbs.update_in(visual, |view, window, cx| {
        view.set_active_pane_item(None, window, cx);
    });
    assert!(!breadcrumbs.read_with(visual, |v, _| v.context_menu.is_open()));
}
