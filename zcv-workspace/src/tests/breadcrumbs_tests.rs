use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, Focusable, Modifiers, MouseButton, SharedString, TestAppContext};
use zcv_actions::menu;
use zcv_language::LanguageRegistry;
use zcv_path::{AbsolutePathBuf, DisplayPath, ProjectRootDisplay, ProjectRootId, RelativePathBuf};
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};

use super::{Breadcrumbs, breadcrumb_segments};
use crate::{Item, ItemEvent, PaneToolbarItemView, ResolvedFilePath};

struct PathTestItem {
    path: PathBuf,
    focus: gpui::FocusHandle,
}

impl PathTestItem {
    fn new(path: PathBuf, cx: &mut gpui::Context<Self>) -> Self {
        Self {
            path,
            focus: cx.focus_handle(),
        }
    }
}

impl gpui::EventEmitter<ItemEvent> for PathTestItem {}

impl Focusable for PathTestItem {
    fn focus_handle(&self, _: &gpui::App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl gpui::Render for PathTestItem {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}

impl Item for PathTestItem {
    type Event = ItemEvent;

    fn tab_content_text(&self, _: &gpui::App) -> SharedString {
        "main.rs".into()
    }

    fn item_path(&self, _: &gpui::App) -> Option<PathBuf> {
        Some(self.path.clone())
    }

    fn breadcrumbs(
        &self,
        relative_path: Option<&Path>,
        _: &gpui::App,
    ) -> Option<(Vec<SharedString>, Option<gpui::Font>)> {
        let path = relative_path.unwrap_or(&self.path);
        let segments = path
            .components()
            .map(|component| {
                SharedString::from(component.as_os_str().to_string_lossy().into_owned())
            })
            .collect();
        Some((segments, None))
    }
}

#[test]
fn multi_root_breadcrumbs_prefix_the_disambiguated_root_label() {
    let directory = tempfile::tempdir().expect("应创建临时项目根目录");
    let full_path = AbsolutePathBuf::canonicalize(directory.path()).expect("项目根应可规范化");
    let display_path = DisplayPath::new(
        ProjectRootDisplay {
            id: ProjectRootId::new(1),
            label: "apps/frontend".into(),
            full_path,
        },
        RelativePathBuf::from_path(Path::new("src/main.rs")).expect("相对路径应有效"),
    );
    let segments = vec![SharedString::from("src"), SharedString::from("main.rs")];

    let active = display_path.root().full_path.as_path().join("src/main.rs");
    let with_root = breadcrumb_segments(segments.clone(), Some(&active), Some(&display_path), true);
    assert_eq!(
        with_root
            .iter()
            .map(|segment| segment.label.as_ref())
            .collect::<Vec<_>>(),
        ["apps/frontend", "src", "main.rs"]
    );
    assert_eq!(
        with_root
            .iter()
            .map(|segment| segment.directory.as_deref())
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
            .map(|segment| segment.label.as_ref())
            .collect::<Vec<_>>(),
        ["src", "main.rs"]
    );
}

#[test]
fn collapsed_breadcrumbs_keep_directory_targets_aligned() {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let relative = PathBuf::from("a/b/c/d/e/f/g/h/i/j/k/l/m/file.rs");
    let active = directory.path().join(&relative);
    let segments = breadcrumb_segments(
        relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned().into())
            .collect(),
        Some(&active),
        None,
        false,
    );
    assert_eq!(segments.len(), 13);
    assert_eq!(segments[6].label.as_ref(), "⋯");
    assert!(segments[6].directory.is_none());
    for segment in &segments {
        if segment.label.as_ref() != "⋯" && segment.label.as_ref() != "file.rs" {
            assert_eq!(
                segment
                    .directory
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy(),
                segment.label.as_ref()
            );
        }
    }
    assert_eq!(
        segments.last().unwrap().directory.as_deref(),
        active.parent()
    );
}

struct PathProvider;

impl crate::ItemProvider for PathProvider {
    fn supports(&self, _: &Path, _: &gpui::App) -> bool {
        true
    }

    fn load(
        &self,
        path: PathBuf,
        _: gpui::Entity<Project>,
        _: &mut gpui::App,
    ) -> gpui::Task<anyhow::Result<crate::LoadedFile>> {
        gpui::Task::ready(Ok(crate::LoadedFile::new(path.clone(), move |cx| {
            Box::new(cx.new(|cx| PathTestItem::new(path, cx)))
        })))
    }
}

#[gpui::test]
fn breadcrumbs_directory_menu_opens_siblings_and_nested_files(cx: &mut TestAppContext) {
    use crate::{OpenOptions, Workspace};
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::register_item_provider(PathProvider, cx));
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("src/nested")).unwrap();
    for path in ["src/main.rs", "src/other.rs", "src/nested/child.rs"] {
        std::fs::write(directory.path().join(path), "").unwrap();
    }
    let root = AbsolutePathBuf::canonicalize(directory.path()).unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.as_path().to_path_buf()],
            Arc::new(crate::test_support::QuietWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目应创建成功")
    });
    let breadcrumbs = cx.new(|cx| Breadcrumbs::new(project.clone(), cx));
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::workspace_with_project(project.clone(), window, cx)
    });
    workspace.update_in(visual, |workspace: &mut Workspace, window, cx| {
        workspace
            .active_pane()
            .read(cx)
            .toolbar()
            .clone()
            .update(cx, |toolbar, cx| {
                toolbar.add_item(breadcrumbs.clone(), window, cx);
            });
        workspace.open_path(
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
    let click_directory = |visual: &mut gpui::VisualTestContext| {
        let bounds = visual
            .debug_bounds("breadcrumb-path-0")
            .expect("应显示 src 目录");
        visual.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
    };
    click_directory(visual);
    assert!(breadcrumbs.read_with(visual, |view, _| view.context_menu.is_open()));
    visual.dispatch_action(menu::SelectLast);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    workspace.read_with(visual, |workspace, cx| {
        assert_eq!(
            workspace
                .active_pane()
                .read(cx)
                .active_item()
                .unwrap()
                .item_path(cx),
            Some(root.as_path().join("src/other.rs"))
        );
    });

    click_directory(visual);
    visual.dispatch_action(menu::SelectFirst);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    assert!(
        breadcrumbs.read_with(visual, |view, _| view.context_menu.is_open()),
        "选择子目录后应继续显示下拉列表"
    );
    visual.dispatch_action(menu::SelectFirst);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    workspace.read_with(visual, |workspace, cx| {
        assert_eq!(
            workspace
                .active_pane()
                .read(cx)
                .active_item()
                .unwrap()
                .item_path(cx),
            Some(root.as_path().join("src/nested/child.rs"))
        );
    });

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
        !breadcrumbs.read_with(visual, |view, _| view.context_menu.is_open()),
        "取消后后台读取不能重新弹出菜单"
    );
}

#[gpui::test]
fn resolved_file_path_distinguishes_in_project_and_external_paths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(dir.path()).expect("项目根应可规范化");
    let inside = root.as_path().join("src/main.rs");
    let outside = tempfile::tempdir().expect("应创建项目外目录");
    let external = AbsolutePathBuf::canonicalize(outside.path())
        .expect("外部目录应可规范化")
        .as_path()
        .join("notes.txt");

    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.as_path().to_path_buf()],
            Arc::new(crate::test_support::QuietWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目应创建成功")
    });
    cx.run_until_parked();

    cx.read_entity(&project, |project, _| {
        let resolved_inside =
            ResolvedFilePath::from_project(&inside, project).expect("项目内文件应可解析");
        assert_eq!(resolved_inside.absolute.as_path(), inside.as_path());
        assert_eq!(resolved_inside.relative.as_deref(), Some("src/main.rs"));

        let nested_script = root.as_path().join("scripts").join("bundle-windows.ps1");
        let resolved_nested =
            ResolvedFilePath::from_project(&nested_script, project).expect("多级子路径应可解析");
        assert_eq!(resolved_nested.absolute.as_path(), nested_script.as_path());
        if cfg!(target_os = "windows") {
            assert!(!resolved_nested.absolute.to_string().contains('/'));
        }
        assert_eq!(
            resolved_nested.relative.as_deref(),
            Some("scripts/bundle-windows.ps1")
        );

        let resolved_root =
            ResolvedFilePath::from_project(root.as_path(), project).expect("项目根应可解析");
        assert_eq!(resolved_root.absolute.as_path(), root.as_path());
        assert_eq!(resolved_root.relative, None);

        let resolved_external =
            ResolvedFilePath::from_project(&external, project).expect("项目外绝对路径应可解析");
        assert_eq!(resolved_external.absolute.as_path(), external.as_path());
        assert_eq!(resolved_external.relative, None);
    });

    let source = root.as_path().join("src").join("lib.rs");
    let from_parts = ResolvedFilePath::from_parts(&source, Path::new("src/lib.rs"))
        .expect("组合文档文件头路径应可解析");
    assert_eq!(from_parts.absolute.as_path(), source.as_path());
    assert_eq!(from_parts.relative.as_deref(), Some("src/lib.rs"));

    let external_parts =
        ResolvedFilePath::from_parts(&external, &external).expect("外部显示路径应可解析");
    assert_eq!(external_parts.absolute.as_path(), external.as_path());
    assert_eq!(external_parts.relative, None);

    // 多根（含重名根）：相对路径前置消歧后的根标签，根自身返回根标签。
    let multi_dir = tempfile::tempdir().expect("应创建多根临时目录");
    let first_root_dir = multi_dir.path().join("apps/frontend");
    let second_root_dir = multi_dir.path().join("packages/frontend");
    std::fs::create_dir_all(first_root_dir.join("src")).expect("应创建第一个根");
    std::fs::create_dir_all(second_root_dir.join("src")).expect("应创建第二个根");
    let first_root = AbsolutePathBuf::canonicalize(&first_root_dir).expect("第一个根应可规范化");
    let second_root = AbsolutePathBuf::canonicalize(&second_root_dir).expect("第二个根应可规范化");
    let first_file = first_root.as_path().join("src").join("main.rs");
    let multi_project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![
                first_root.as_path().to_path_buf(),
                second_root.as_path().to_path_buf(),
            ],
            Arc::new(crate::test_support::QuietWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("多根测试项目应创建成功")
    });
    cx.run_until_parked();

    cx.read_entity(&multi_project, |project, _| {
        let resolved_file =
            ResolvedFilePath::from_project(&first_file, project).expect("多根文件应可解析");
        assert_eq!(resolved_file.absolute.as_path(), first_file.as_path());
        assert_eq!(
            resolved_file.relative.as_deref(),
            Some("apps/frontend/src/main.rs")
        );

        let resolved_root =
            ResolvedFilePath::from_project(second_root.as_path(), project).expect("多根根应可解析");
        assert_eq!(resolved_root.absolute.as_path(), second_root.as_path());
        assert_eq!(resolved_root.relative.as_deref(), Some("packages/frontend"));
    });
}

#[gpui::test]
fn breadcrumbs_right_click_opens_context_menu_and_copies_paths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(dir.path()).expect("项目根应可规范化");
    let file = root.as_path().join("src").join("main.rs");

    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.as_path().to_path_buf()],
            Arc::new(crate::test_support::QuietWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目应创建成功")
    });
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
    let right_click = |visual: &mut gpui::VisualTestContext| {
        visual.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::default());
        visual.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
    };
    right_click(visual);

    // 右键只部署菜单，不静默覆盖系统剪贴板。
    assert!(
        visual.update(|_, cx| cx.read_from_clipboard()).is_none(),
        "右键面包屑不应直接写入剪贴板"
    );
    assert!(
        breadcrumbs.read_with(visual, |view, _| view.context_menu.is_open()),
        "右键面包屑应部署上下文菜单"
    );

    // 选中第一项「复制绝对路径」，确认后写入绝对路径。
    visual.dispatch_action(menu::SelectNext);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    let copied_abs = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied_abs.as_deref(), Some(file.to_string_lossy().as_ref()));
    assert!(
        !breadcrumbs.read_with(visual, |view, _| view.context_menu.is_open()),
        "确认后上下文菜单应关闭"
    );

    // 再次右键并选中第二项「复制相对路径」，确认后写入相对路径。
    right_click(visual);
    visual.dispatch_action(menu::SelectNext);
    visual.dispatch_action(menu::SelectNext);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    let copied_rel = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied_rel.as_deref(), Some("src/main.rs"));

    // 再次右键后切换活动项：旧菜单应自动关闭。
    right_click(visual);
    assert!(breadcrumbs.read_with(visual, |view, _| view.context_menu.is_open()));
    breadcrumbs.update_in(visual, |view, window, cx| {
        view.set_active_pane_item(None, window, cx);
    });
    assert!(
        !breadcrumbs.read_with(visual, |view, _| view.context_menu.is_open()),
        "切换活动项后应关闭已打开的上下文菜单"
    );
}
