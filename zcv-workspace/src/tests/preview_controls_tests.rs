use super::*;
use crate::{Breadcrumbs, Item, PreviewItem, PreviewItemHandle};
use gpui::{Entity, FocusHandle, Focusable, TestAppContext};
use std::sync::Arc;
use zcv_fs_watch::FsWatcher;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};

struct ProbeItem {
    focus: FocusHandle,
    has_path: bool,
    source_item: Option<Box<dyn ItemHandle>>,
}

impl EventEmitter<()> for ProbeItem {}

impl Focusable for ProbeItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ProbeItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Item for ProbeItem {
    type Event = ();

    fn tab_content_text(&self, _cx: &App) -> gpui::SharedString {
        "预览探针".into()
    }

    fn item_path(&self, _cx: &App) -> Option<std::path::PathBuf> {
        self.has_path.then(|| "/project/image.png".into())
    }

    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        self.source_item
            .is_some()
            .then(|| Box::new(self_handle.clone()) as Box<dyn PreviewItemHandle>)
    }
}

impl PreviewItem for ProbeItem {
    fn source_item(&self, _cx: &App) -> Box<dyn ItemHandle> {
        self.source_item.clone().expect("预览探针必须持有源码")
    }
}

struct TestView;

impl Render for TestView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 文件 Item 显示面包屑但没有「返回源码」，源码派生预览显示返回按钮。
#[gpui::test]
fn preview_controls_follow_preview_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let project = cx.new(|cx| {
        Project::empty_with_watcher(
            Arc::new(zcv_language::LanguageRegistry::new()),
            Arc::new(FsWatcher::new()),
            cx,
        )
    });
    let breadcrumbs = cx.new(|cx| Breadcrumbs::new(project, cx));
    let controls = cx.new(|_| PreviewControls::default());
    cx.add_window_view(|window, cx| {
        let preview = cx.new(|cx| ProbeItem {
            focus: cx.focus_handle(),
            has_path: true,
            source_item: None,
        });
        assert_eq!(
            breadcrumbs.update(cx, |view, cx| view.set_active_pane_item(
                Some(&preview),
                window,
                cx
            )),
            PaneToolbarItemLocation::PrimaryLeft
        );
        assert_eq!(
            controls.update(cx, |controls, cx| controls.set_active_pane_item(
                Some(&preview),
                window,
                cx
            )),
            PaneToolbarItemLocation::Hidden
        );

        let source = cx.new(|cx| ProbeItem {
            focus: cx.focus_handle(),
            has_path: false,
            source_item: None,
        });
        let derived_preview = cx.new(|cx| ProbeItem {
            focus: cx.focus_handle(),
            has_path: true,
            source_item: Some(Box::new(source)),
        });
        assert_eq!(
            breadcrumbs.update(cx, |view, cx| view.set_active_pane_item(
                Some(&derived_preview),
                window,
                cx
            )),
            PaneToolbarItemLocation::PrimaryLeft
        );
        assert_eq!(
            controls.update(cx, |controls, cx| controls.set_active_pane_item(
                Some(&derived_preview),
                window,
                cx
            )),
            PaneToolbarItemLocation::PrimaryRight
        );
        assert_eq!(
            controls.read(cx).action,
            Some(PreviewAction::ReturnToSource)
        );

        let plain = cx.new(|cx| ProbeItem {
            focus: cx.focus_handle(),
            has_path: false,
            source_item: None,
        });
        assert_eq!(
            breadcrumbs.update(cx, |view, cx| view.set_active_pane_item(
                Some(&plain),
                window,
                cx
            )),
            PaneToolbarItemLocation::Hidden
        );
        assert_eq!(
            controls.update(cx, |controls, cx| controls.set_active_pane_item(
                Some(&plain),
                window,
                cx
            )),
            PaneToolbarItemLocation::Hidden
        );
        TestView
    });
}
