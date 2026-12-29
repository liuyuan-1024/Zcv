use std::sync::Arc;

use gpui::{Entity, FocusHandle, Focusable, TestAppContext};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use crate::{Breadcrumbs, Item, PreviewItem, PreviewItemHandle, test_support::empty_workspace};

struct ProbeItem {
    focus: FocusHandle,
    has_path: bool,
    source_item: Option<Box<dyn ItemHandle>>,
}

impl EventEmitter<()> for ProbeItem {}
impl Focusable for ProbeItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for ProbeItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl Item for ProbeItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> gpui::SharedString {
        "预览探针".into()
    }
    fn item_path(&self, _: &App) -> Option<std::path::PathBuf> {
        self.has_path.then(|| "/project/image.png".into())
    }
    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        self.source_item
            .is_some()
            .then(|| Box::new(self_handle.clone()) as Box<dyn PreviewItemHandle>)
    }
}
impl PreviewItem for ProbeItem {
    fn source_item(&self, _: &App) -> Box<dyn ItemHandle> {
        self.source_item.clone().expect("预览探针必须持有源码")
    }
}

/// 普通文件显示面包屑，只有源码派生预览显示「源码」按钮。
#[gpui::test]
fn preview_controls_follow_preview_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.add_window_view(|window, cx| {
        let workspace = empty_workspace(Arc::new(LanguageRegistry::new()), window, cx);
        let breadcrumbs = cx.new(|cx| Breadcrumbs::new(workspace.project().clone(), cx));
        let owner = cx.weak_entity();
        let controls = cx.new(|_| PreviewControls::new(owner));
        let source = cx.new(|cx| ProbeItem {
            focus: cx.focus_handle(),
            has_path: false,
            source_item: None,
        });

        for (has_path, source_item, expected_bc, expected_ctrl) in [
            (
                true,
                None,
                PaneToolbarItemLocation::PrimaryLeft,
                PaneToolbarItemLocation::Hidden,
            ),
            (
                true,
                Some(Box::new(source) as Box<dyn ItemHandle>),
                PaneToolbarItemLocation::PrimaryLeft,
                PaneToolbarItemLocation::PrimaryRight,
            ),
            (
                false,
                None,
                PaneToolbarItemLocation::Hidden,
                PaneToolbarItemLocation::Hidden,
            ),
        ] {
            let item = cx.new(|cx| ProbeItem {
                focus: cx.focus_handle(),
                has_path,
                source_item,
            });
            assert_eq!(
                breadcrumbs.update(cx, |v, cx| v.set_active_pane_item(Some(&item), window, cx)),
                expected_bc
            );
            assert_eq!(
                controls.update(cx, |c, cx| c.set_active_pane_item(Some(&item), window, cx)),
                expected_ctrl
            );
        }
        workspace
    });
}
