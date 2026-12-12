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
use crate::{Item, ItemEvent, ResolvedFilePath, ToolbarItemView};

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

    let with_root = breadcrumb_segments(segments.clone(), Some(&display_path), true)
        .into_iter()
        .map(|segment| segment.to_string())
        .collect::<Vec<_>>();
    assert_eq!(with_root, ["apps/frontend", "src", "main.rs"]);

    let without_root = breadcrumb_segments(segments, Some(&display_path), false)
        .into_iter()
        .map(|segment| segment.to_string())
        .collect::<Vec<_>>();
    assert_eq!(without_root, ["src", "main.rs"]);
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

    let project =
        cx.new(|cx| Project::new(vec![root.clone()], Arc::new(LanguageRegistry::new()), cx));
    cx.run_until_parked();

    cx.read_entity(&project, |project, _| {
        let resolved_inside =
            ResolvedFilePath::from_project(&inside, project).expect("项目内文件应可解析");
        assert_eq!(resolved_inside.absolute, inside);
        assert_eq!(resolved_inside.relative, Some(PathBuf::from("src/main.rs")));

        let resolved_root =
            ResolvedFilePath::from_project(root.as_path(), project).expect("项目根应可解析");
        assert_eq!(resolved_root.absolute, root.as_path());
        assert_eq!(resolved_root.relative, None);

        let resolved_external =
            ResolvedFilePath::from_project(&external, project).expect("项目外绝对路径应可解析");
        assert_eq!(resolved_external.absolute, external);
        assert_eq!(resolved_external.relative, None);
    });

    let from_parts =
        ResolvedFilePath::from_parts(Path::new("/repo/src/lib.rs"), Path::new("src/lib.rs"))
            .expect("组合文档文件头路径应可解析");
    assert_eq!(from_parts.absolute, PathBuf::from("/repo/src/lib.rs"));
    assert_eq!(from_parts.relative, Some(PathBuf::from("src/lib.rs")));

    let external_parts =
        ResolvedFilePath::from_parts(Path::new("/tmp/a.txt"), Path::new("/tmp/a.txt"))
            .expect("外部显示路径应可解析");
    assert_eq!(external_parts.absolute, PathBuf::from("/tmp/a.txt"));
    assert_eq!(external_parts.relative, None);
}

#[gpui::test]
fn breadcrumbs_right_click_opens_context_menu_and_copies_paths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(dir.path()).expect("项目根应可规范化");
    let file = root.as_path().join("src/main.rs");

    let project =
        cx.new(|cx| Project::new(vec![root.clone()], Arc::new(LanguageRegistry::new()), cx));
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
