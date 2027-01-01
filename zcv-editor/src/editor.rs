//! Editor —— 可嵌入文本编辑组件。
//! 此文件是 `zcv-editor` crate 的公共入口。

use std::sync::Arc;

use gpui::{AnyElement, App, AppContext, Entity, IntoElement, Subscription, Window};
use zcv_language::LanguageRegistry;
use zcv_ui::{EditorFactory, ErasedEditor, ErasedEditorEvent};

mod annotation_controls;
mod cursor_animation;
mod custom_blocks;
mod display_map;
mod element;
mod file_blocks;
mod file_display;
mod gutter;
mod item_provider;
mod scroll;
mod scrollbar;
mod selection;
mod status_items;
mod view;
mod workspace_item;

pub use annotation_controls::install_toolbar_items;
pub use display_map::DiffLayout;
pub use display_map::decorations::{EditorHunk, HunkControlTarget};
pub(crate) use file_blocks::FileBlockId;
pub use file_display::{FileDisplay, FileDisplayContent, FileDisplayEntry};
pub use status_items::install_status_items;
pub use view::{
    DiffHunkDelegate, Editor, EditorEvent, ExcerptGap, OutlineEntry, OutlineSource, OutlineVersion,
};

/// 应用启动时由装配层注入唯一的语言注册表，编辑器的内嵌输入控件共享同一份。
pub fn init(cx: &mut App, language_registry: Arc<LanguageRegistry>) {
    EditorFactory::register(cx, move |cx| {
        Arc::new(ErasedEditorHandle(cx.new(|cx| {
            Editor::single_line(Arc::clone(&language_registry), cx)
        })))
    });
    item_provider::init(cx);
}

#[derive(Clone)]
struct ErasedEditorHandle(Entity<Editor>);

impl ErasedEditor for ErasedEditorHandle {
    fn text(&self, cx: &App) -> String {
        self.0.read(cx).text(cx)
    }

    fn set_text(&self, text: &str, cx: &mut App) {
        self.0.update(cx, |editor, cx| editor.set_text(text, cx));
    }

    fn set_placeholder_text(&self, text: &str, cx: &mut App) {
        self.0
            .update(cx, |editor, cx| editor.set_placeholder_text(text, cx));
    }

    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.0.read(cx).focus_handle()
    }

    fn select_all(&self, window: &mut Window, cx: &mut App) {
        self.0.update(cx, |editor, cx| {
            editor.handle_select_all(&zcv_actions::SelectAll, window, cx)
        });
    }

    fn subscribe(
        &self,
        mut callback: Box<dyn FnMut(ErasedEditorEvent, &mut Window, &mut App) + 'static>,
        window: &mut Window,
        cx: &mut App,
    ) -> Subscription {
        window.subscribe(&self.0, cx, move |_, event: &EditorEvent, window, cx| {
            if matches!(event, EditorEvent::Edited { .. }) {
                callback(ErasedEditorEvent::Edited, window, cx);
            }
        })
    }

    fn render(&self) -> AnyElement {
        self.0.clone().into_any_element()
    }
}

pub use workspace_item::file_folding_button;

#[cfg(test)]
#[path = "tests/support.rs"]
mod test_support;
