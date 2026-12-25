use gpui::{
    App, Context, Empty, Entity, EventEmitter, ParentElement, Render, Styled, Subscription, Window,
    div, prelude::*,
};
use zcv_find::FindBarBinding;
use zcv_theme::scale;
use zcv_workspace::{
    Item, ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView,
};

use super::DiffView;

/// 项目差异的工具栏视图。
///
/// 作为 Pane 工具项存在：活动 Item 是非空差异视图时显示文件折叠和集合搜索，无变更文件或其他 Item 时隐藏；
/// 搜索目标解析为差异视图暴露的内层编辑器。
pub(crate) struct ProjectDiffControls {
    active_view: Option<Entity<DiffView>>,
    pub(super) binding: FindBarBinding,
    subscription: Option<Subscription>,
}

impl ProjectDiffControls {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|controls, cx| controls.binding.clear(cx))
            .detach();
        Self {
            active_view: None,
            binding: FindBarBinding::default(),
            subscription: None,
        }
    }

    fn non_empty_view(&self, cx: &App) -> Option<&Entity<DiffView>> {
        self.active_view
            .as_ref()
            .filter(|view| !view.read(cx).document.file_list().files.is_empty())
    }

    fn sync_binding(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        let non_empty_view = self.non_empty_view(cx);
        let visible = non_empty_view.is_some();
        let active = non_empty_view.and_then(|view| {
            let target = view.read(cx).as_searchable(view, cx)?.downgrade();
            Some((view.read(cx).find_bar.clone(), target))
        });
        self.binding.set_active(active, window, cx);
        if visible {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }
}

impl EventEmitter<PaneToolbarItemEvent> for ProjectDiffControls {}

impl PaneToolbarItemView for ProjectDiffControls {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.active_view = item.and_then(|item| item.act_as::<DiffView>(cx));
        self.subscription = self.active_view.as_ref().map(|view| {
            cx.observe_in(view, window, |controls, _, window, cx| {
                let location = controls.sync_binding(window, cx);
                cx.emit(PaneToolbarItemEvent::ChangeLocation(location));
                cx.notify();
            })
        });
        self.sync_binding(window, cx)
    }
}

impl Render for ProjectDiffControls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.non_empty_view(cx).cloned() else {
            return Empty.into_any_element();
        };
        let (folding, find_bar) = {
            let view = view.read(cx);
            let folding =
                zcv_editor::file_folding_button("project-diff-expansion", &view.editor, cx);
            (folding, view.find_bar.clone())
        };
        div()
            .debug_selector(|| "project-diff-file-tools".into())
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .gap(scale::S4)
            .child(folding)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "collection-find-region".into())
                    .child(find_bar.update(cx, |bar, cx| bar.render(window, cx))),
            )
            .into_any_element()
    }
}
