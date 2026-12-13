use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, MouseUpEvent, Pixels, Point, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use zcv_path::DisplayPath;
use zcv_project::{Project, ProjectEvent};
use zcv_theme::{color, scale};
use zcv_ui::{Clickable, ContextMenu, ContextMenuHost};

use crate::{
    ItemEvent, ItemHandle, ResolvedFilePath, ToolbarItemEvent, ToolbarItemLocation,
    ToolbarItemView, append_path_menu_entries, typography_for_window,
};

const MAX_SEGMENTS: usize = 12;

/// 文档视图顶部的路径导航。
///
/// Breadcrumbs 是根段的唯一所有者：
/// 活动 Item 只提供根内相对路径，根标签的消歧、更新与多根显示均由本组件根据 Project 状态统一处理。
pub struct Breadcrumbs {
    project: Entity<Project>,
    item: Option<Box<dyn ItemHandle>>,
    context_menu: ContextMenuHost,
    _project_subscription: Subscription,
    _item_subscription: Option<Subscription>,
}

impl Breadcrumbs {
    pub fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let _project_subscription = cx.subscribe(&project, |_, _, event, cx| {
            if matches!(
                event,
                ProjectEvent::WorktreeAdded { .. }
                    | ProjectEvent::WorktreeRemoved { .. }
                    | ProjectEvent::WorktreeRootChanged { .. }
            ) {
                cx.notify();
            }
        });
        Self {
            project,
            item: None,
            context_menu: ContextMenuHost::new(cx.focus_handle()),
            _project_subscription,
            _item_subscription: None,
        }
    }

    pub fn set_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        self._item_subscription = None;
        self.item = item.map(ItemHandle::boxed_clone);
        if let Some(item) = self.item.as_deref() {
            let this = cx.entity().downgrade();
            self._item_subscription = Some(item.subscribe_to_item_events(
                cx,
                Box::new(move |event, cx| {
                    if matches!(
                        event,
                        ItemEvent::PathChanged
                            | ItemEvent::UpdateTab
                            | ItemEvent::UpdateBreadcrumbs
                    ) {
                        this.update(cx, |_, cx| cx.notify()).ok();
                    }
                }),
            ));
        }
        cx.notify();
    }

    fn deploy_context_menu(
        &mut self,
        target: ResolvedFilePath,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = ContextMenu::build(window, cx, move |menu, _, cx| {
            append_path_menu_entries(menu, target, cx)
        });
        self.context_menu
            .deploy(menu, position, Self::dismiss_context_menu, window, cx);
    }

    fn dismiss_context_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu.dismiss(window, cx);
    }
}

impl EventEmitter<ToolbarItemEvent> for Breadcrumbs {}

impl ToolbarItemView for Breadcrumbs {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        self.dismiss_context_menu(window, cx);
        let source = item
            .and_then(|item| item.as_preview_item(cx))
            .map(|preview| preview.source_item(cx));
        let item = source
            .as_deref()
            .or_else(|| item.filter(|item| item.item_path(cx).is_some()));
        self.set_item(item, cx);
        if item.is_some() {
            ToolbarItemLocation::PrimaryLeft
        } else {
            ToolbarItemLocation::Hidden
        }
    }
}

impl Render for Breadcrumbs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *color::current(cx);
        let typography = typography_for_window(window, cx);
        let active_path = self.item.as_ref().and_then(|item| item.active_path(cx));
        let (display_path, show_root, resolved_path) = {
            let project = self.project.read(cx);
            let display_path = active_path
                .as_deref()
                .and_then(|path| project.display_path_for_path(path));
            let resolved_path = active_path
                .as_deref()
                .and_then(|path| ResolvedFilePath::from_project(path, project));
            (display_path, project.has_multiple_roots(), resolved_path)
        };
        // Item 只负责根内相对路径；根段由 Breadcrumbs 统一添加。
        let item_path = display_path
            .as_ref()
            .map(|path| path.relative().as_path())
            .or(active_path.as_deref());
        let segments = self
            .item
            .as_ref()
            .and_then(|item| item.breadcrumbs(item_path, cx));
        let mut children: Vec<AnyElement> = Vec::new();

        if let Some((segments, _font)) = segments {
            let segments = breadcrumb_segments(segments, display_path.as_ref(), show_root);
            let last_index = segments.len().saturating_sub(1);
            for (index, segment) in segments.iter().enumerate() {
                if index > 0 {
                    children.push(
                        div()
                            .text_color(colors.text_disabled)
                            .child("›")
                            .into_any_element(),
                    );
                }
                let is_last = index == last_index;
                children.push(
                    div()
                        .text_color(if is_last {
                            colors.text
                        } else {
                            colors.text_muted
                        })
                        .when(is_last, |el| el.font_weight(FontWeight::MEDIUM))
                        .child(segment.replace('\n', " "))
                        .into_any_element(),
                );
            }
        }

        let content = Clickable::new("breadcrumbs-content")
            .when_some(resolved_path, |element, target| {
                element.on_right_click(cx.listener(
                    move |this, event: &MouseUpEvent, window, cx| {
                        this.deploy_context_menu(target.clone(), event.position, window, cx);
                    },
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale::S4)
                    .text_size(typography.ui_sm())
                    .line_height(typography.ui_sm_line())
                    .children(children),
            );

        div()
            .id("breadcrumbs-viewport")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .child(
                div()
                    .debug_selector(|| "breadcrumbs-button".into())
                    .child(content),
            )
            .children(
                self.context_menu
                    .render_overlay(Self::dismiss_context_menu, window, cx),
            )
    }
}

fn collapse_middle_segments(mut segments: Vec<SharedString>) -> Vec<SharedString> {
    let prefix_end = segments.len().min(MAX_SEGMENTS / 2);
    let suffix_start = prefix_end.max(segments.len().saturating_sub(MAX_SEGMENTS / 2));
    if suffix_start > prefix_end {
        segments.splice(prefix_end..suffix_start, ["⋯".into()]);
    }
    segments
}

fn breadcrumb_segments(
    segments: Vec<SharedString>,
    display_path: Option<&DisplayPath>,
    show_root: bool,
) -> Vec<SharedString> {
    let mut segments = collapse_middle_segments(segments);
    if show_root && let Some(display_path) = display_path {
        segments.insert(
            0,
            SharedString::from(display_path.root().label().to_string()),
        );
    }
    segments
}

#[cfg(test)]
#[path = "tests/breadcrumbs_tests.rs"]
mod tests;
