//! 文档查找按钮与按需展开的搜索行共享同一份 FindBar 会话。

use std::sync::Arc;

use gpui::{
    App, Context, Entity, EventEmitter, ParentElement, Render, Subscription, Window, div,
    prelude::*,
};
use zcv_actions::{ClearFind, DeployDocumentFind, DeployDocumentReplace};
use zcv_editor::Editor;
use zcv_language::LanguageRegistry;
use zcv_ui::{Button, ButtonSize};
use zcv_workspace::{
    ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView,
};

use crate::{FindBar, FindBarConfig, FindBarPresentation};
use zcv_i18n::{key, t};

pub(crate) struct DocumentFindButton {
    find_bar: Entity<FindBar>,
}

impl DocumentFindButton {
    pub(super) fn new(language_registry: Arc<LanguageRegistry>, cx: &mut Context<Self>) -> Self {
        let find_bar = cx.new(move |cx| {
            FindBar::new(
                FindBarConfig {
                    id_prefix: "document-find",
                    key_context: "DocumentFindBar",
                    query_placeholder: key::find::QUERY_DOCUMENT,
                    replace_placeholder: key::find::REPLACE_PLACEHOLDER,
                    presentation: FindBarPresentation::OnDemand,
                },
                language_registry,
                cx,
            )
        });
        Self { find_bar }
    }

    pub(super) fn find_row(&self, cx: &mut App) -> Entity<DocumentFindRow> {
        let find_bar = self.find_bar.clone();
        cx.new(|cx| DocumentFindRow::new(find_bar, cx))
    }

    /// 活动普通文档可搜索时部署查找栏，并把焦点移到查找框。
    pub(super) fn deploy(
        &mut self,
        query_seed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find_bar.update(cx, |bar, cx| {
            if bar.has_target() {
                bar.deploy(query_seed, window, cx);
            }
        });
    }

    /// 在活动普通文档上部署替换，由查找会话读取选区并更新查询。
    pub(super) fn deploy_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_bar
            .update(cx, |bar, cx| bar.deploy_replace(window, cx));
    }

    /// 活动文档内查找栏可见时关闭并清除高亮，供编辑器无选区按 Esc 冒泡后调用。
    pub(super) fn dismiss_if_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_bar.update(cx, |bar, cx| {
            if bar.visible() {
                bar.clear(window, cx);
            }
        });
    }
}

impl EventEmitter<PaneToolbarItemEvent> for DocumentFindButton {}

impl PaneToolbarItemView for DocumentFindButton {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        // 只有直接打开的 Editor Item 使用这份 Pane 查找会话。
        // 组合 Item 即使暴露内层 Editor，也不借用这份 Pane 查找会话。
        let editor_item = item.filter(|item| {
            item.act_as::<Editor>(cx)
                .is_some_and(|editor| editor.entity_id() == item.item_id())
        });
        let target = editor_item
            .and_then(|item| item.as_searchable(cx))
            .map(|handle| handle.downgrade());
        self.find_bar
            .update(cx, |bar, cx| bar.set_target(target, window, cx));
        if self.find_bar.read(cx).has_target() {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }
}

impl Render for DocumentFindButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let find_bar = self.find_bar.clone();
        let visible = find_bar.read(cx).visible();
        let weak = find_bar.downgrade();
        let find_toggle = Button::icon(
            "toolbar-document-find",
            "icons/magnifying_glass.svg",
            ButtonSize::Compact,
        )
        .label(if visible {
            t(cx, key::find::CLOSE_DOCUMENT_FIND)
        } else {
            t(cx, key::find::OPEN_DOCUMENT_FIND)
        })
        .selected(visible);
        let on_toggle = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            if let Some(bar) = weak.upgrade() {
                bar.update(cx, |bar, cx| bar.toggle_find(window, cx));
            }
        };
        let find_toggle = if visible {
            find_toggle.on_action_click(ClearFind, on_toggle)
        } else {
            find_toggle.on_action_click(DeployDocumentFind, on_toggle)
        };
        div()
            .debug_selector(|| "toolbar-document-find".into())
            .on_action(cx.listener(Self::handle_deploy))
            .on_action(cx.listener(Self::handle_deploy_replace))
            .child(find_toggle)
    }
}

pub(super) struct DocumentFindRow {
    find_bar: Entity<FindBar>,
    _subscription: Subscription,
}

impl DocumentFindRow {
    fn new(find_bar: Entity<FindBar>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&find_bar, |_, bar, cx| {
            cx.emit(PaneToolbarItemEvent::ChangeLocation(Self::location(
                bar.read(cx),
            )));
            cx.notify();
        });
        Self {
            find_bar,
            _subscription: subscription,
        }
    }

    fn location(bar: &FindBar) -> PaneToolbarItemLocation {
        if bar.visible() && bar.has_target() {
            PaneToolbarItemLocation::Secondary
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }
}

impl EventEmitter<PaneToolbarItemEvent> for DocumentFindRow {}

impl PaneToolbarItemView for DocumentFindRow {
    fn set_active_pane_item(
        &mut self,
        _: Option<&dyn ItemHandle>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        Self::location(self.find_bar.read(cx))
    }
}

impl Render for DocumentFindRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.find_bar.update(cx, |bar, cx| bar.render(window, cx))
    }
}

impl DocumentFindButton {
    fn handle_deploy(
        &mut self,
        _: &DeployDocumentFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.deploy(None, window, cx);
    }

    fn handle_deploy_replace(
        &mut self,
        _: &DeployDocumentReplace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.deploy_replace(window, cx);
    }
}
