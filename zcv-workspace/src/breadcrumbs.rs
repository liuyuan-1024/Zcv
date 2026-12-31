use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, MouseDownEvent, Pixels, Point, Render,
    ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*,
};
use zcv_path::DisplayPath;
use zcv_project::{Project, ProjectEvent};
use zcv_theme::{color, scale};
use zcv_ui::{
    Clickable, ContextMenu, ContextMenuEntry, ContextMenuHost, Divider, MouseInteraction,
};

use crate::{
    ItemEvent, ItemHandle, OpenOptions, PaneToolbarItemEvent, PaneToolbarItemLocation,
    PaneToolbarItemView, ResolvedFilePath, Workspace, append_path_menu_entries,
    typography_for_window,
};
use zcv_i18n::{key, t};

const MAX_SEGMENTS: usize = 12;

struct PathSegment {
    label: SharedString,
    directory: Option<PathBuf>,
}

/// 文档视图顶部的路径导航。
///
/// Breadcrumbs 是根段的唯一所有者：
/// 活动 Item 只提供根内相对路径，根标签的消歧、更新与多根显示均由本组件根据 Project 状态统一处理。
pub struct Breadcrumbs {
    project: Entity<Project>,
    item: Option<Box<dyn ItemHandle>>,
    scroll_handle: ScrollHandle,
    context_menu: ContextMenuHost,
    directory_task: Option<Task<()>>,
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
            scroll_handle: ScrollHandle::new(),
            context_menu: ContextMenuHost::new(cx.focus_handle(), cx.entity_id()),
            directory_task: None,
            _project_subscription,
            _item_subscription: None,
        }
    }

    fn set_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        self._item_subscription = None;
        self.directory_task = None;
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
        self.directory_task = None;
        let menu = ContextMenu::build(window, cx, move |menu, _, cx| {
            append_path_menu_entries(menu, target, cx)
        });
        self.context_menu.deploy_at_position(
            menu,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
    }

    fn deploy_directory_menu(
        &mut self,
        directory: PathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loading = ContextMenu::build(window, cx, |menu, _, cx| {
            menu.entry(
                ContextMenuEntry::new(t(cx, key::workspace::LOADING_DIRECTORY)).disabled(true),
            )
        });
        self.context_menu.deploy_at_position(
            loading,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
        let entries = self
            .project
            .update(cx, |project, cx| project.directory_entries(directory, cx));
        self.directory_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = entries.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Esc、外部点击或切换文档后，不重新打开已经关闭的菜单。
                if !this.context_menu.is_open() {
                    return;
                }
                let entries = match result {
                    Ok(entries) => entries,
                    Err(error) => {
                        this.context_menu.dismiss(window, cx);
                        Workspace::show_error_toast_in_window(
                            zcv_i18n::fmt::workspace::open_breadcrumb_directory_failed(
                                cx,
                                format_args!("{error:#}"),
                            ),
                            window,
                            cx,
                        );
                        return;
                    }
                };
                let weak = cx.entity().downgrade();
                let active_path = this.item.as_ref().and_then(|item| item.active_path(cx));
                let menu = ContextMenu::build(window, cx, move |mut menu, _, cx| {
                    if entries.is_empty() {
                        return menu.entry(
                            ContextMenuEntry::new(t(cx, key::workspace::EMPTY_DIRECTORY))
                                .disabled(true),
                        );
                    }
                    for entry in entries {
                        let path = entry.path.into_path_buf();
                        let weak = weak.clone();
                        let label = if entry.is_dir {
                            format!("{} ›", entry.name)
                        } else {
                            entry.name
                        };
                        menu = menu.entry(
                            ContextMenuEntry::new(label)
                                .checked(active_path.as_ref() == Some(&path))
                                .handler(move |_, window, cx| {
                                    if entry.is_dir {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.deploy_directory_menu(
                                                path.clone(),
                                                position,
                                                window,
                                                cx,
                                            );
                                        });
                                    } else if let Some(workspace) =
                                        window.root::<Workspace>().flatten()
                                    {
                                        workspace.update(cx, |workspace, cx| {
                                            workspace.open_path(
                                                path.clone(),
                                                OpenOptions {
                                                    focus: true,
                                                    transient: false,
                                                },
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                }),
                        );
                    }
                    menu.select_checked_or_first()
                });
                this.context_menu.deploy_at_position(
                    menu,
                    position,
                    |view| &mut view.context_menu,
                    window,
                    cx,
                );
            });
        }));
    }
}

impl EventEmitter<PaneToolbarItemEvent> for Breadcrumbs {}

impl PaneToolbarItemView for Breadcrumbs {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.context_menu.dismiss(window, cx);
        let source = item
            .and_then(|item| item.as_preview_item(cx))
            .map(|preview| preview.source_item(cx));
        let item = source
            .as_deref()
            .or_else(|| item.filter(|item| item.item_path(cx).is_some()));
        self.set_item(item, cx);
        if item.is_some() {
            PaneToolbarItemLocation::PrimaryLeft
        } else {
            PaneToolbarItemLocation::Hidden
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
        let relative_native = display_path
            .as_ref()
            .map(|path| path.relative().to_native_path_buf());
        let item_path = relative_native.as_deref().or(active_path.as_deref());
        let segments = self
            .item
            .as_ref()
            .and_then(|item| item.breadcrumbs(item_path, cx));
        let mut children: Vec<AnyElement> = Vec::new();

        if let Some((segments, _font)) = segments {
            let segments = breadcrumb_segments(
                segments,
                active_path.as_deref(),
                display_path.as_ref(),
                show_root,
            );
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
                    Clickable::new(("breadcrumb-path", index))
                        .when_some(segment.directory.clone(), |element, directory| {
                            element.on_click(cx.listener(
                                move |this, event: &gpui::ClickEvent, window, cx| {
                                    this.deploy_directory_menu(
                                        directory.clone(),
                                        event.position(),
                                        window,
                                        cx,
                                    );
                                },
                            ))
                        })
                        .child(
                            div()
                                .debug_selector(move || format!("breadcrumb-path-{index}"))
                                .whitespace_nowrap()
                                .text_color(if is_last {
                                    colors.text
                                } else {
                                    colors.text_muted
                                })
                                .when(is_last, |el| el.font_weight(FontWeight::MEDIUM))
                                .child(segment.label.replace('\n', " ")),
                        )
                        .into_any_element(),
                );
            }
        }

        if let Some(item) = self.item.as_ref() {
            for (index, symbol) in item.breadcrumb_symbols(cx).into_iter().enumerate() {
                children.push(
                    div()
                        .text_color(colors.text_disabled)
                        .child("›")
                        .into_any_element(),
                );
                let item = item.boxed_clone();
                children.push(
                    Clickable::new(("breadcrumb-symbol", index))
                        .on_click(move |_, window, cx| {
                            if item.navigate_to_anchor_range(symbol.range.clone(), cx) {
                                window.focus(&item.item_focus_handle(cx), cx);
                            }
                        })
                        .child(
                            div()
                                .debug_selector(move || format!("breadcrumb-symbol-{index}"))
                                .whitespace_nowrap()
                                .text_color(colors.text)
                                .child(symbol.name.replace('\n', " ")),
                        )
                        .into_any_element(),
                );
            }
        }

        let content = div()
            .id("breadcrumbs-content")
            .flex()
            .items_center()
            .gap(scale::S4)
            .text_size(typography.ui_sm())
            .line_height(typography.ui_line())
            .when_some(resolved_path, |element, target| {
                element.on_context_press(cx.listener(
                    move |this, event: &MouseDownEvent, window, cx| {
                        this.deploy_context_menu(target.clone(), event.position, window, cx);
                    },
                ))
            })
            .children(children);

        div()
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .child(
                div()
                    .id("breadcrumbs-viewport")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll_handle)
                    .child(
                        div()
                            .debug_selector(|| "breadcrumbs-button".into())
                            .child(content),
                    ),
            )
            .child(Divider::horizontal_scroll_fade_overlay(
                self.scroll_handle.clone(),
                colors.canvas,
            ))
            .children(self.context_menu.render_right_click(window))
    }
}

fn breadcrumb_segments(
    labels: Vec<SharedString>,
    active_path: Option<&Path>,
    display_path: Option<&DisplayPath>,
    show_root: bool,
) -> Vec<PathSegment> {
    let mut segments = labels
        .into_iter()
        .map(|label| PathSegment {
            label,
            directory: None,
        })
        .collect::<Vec<_>>();
    if let Some(path) = active_path {
        let skip = path.components().count().saturating_sub(segments.len());
        let mut prefix = PathBuf::new();
        let mut targets = segments.iter_mut();
        for (index, component) in path.components().enumerate() {
            prefix.push(component);
            if index >= skip
                && let Some(segment) = targets.next()
            {
                segment.directory = prefix.is_absolute().then(|| prefix.clone());
            }
        }
        if let Some(last) = segments.last_mut() {
            last.directory = path.parent().map(Path::to_path_buf);
        }
    }
    let prefix_end = segments.len().min(MAX_SEGMENTS / 2);
    let suffix_start = prefix_end.max(segments.len().saturating_sub(MAX_SEGMENTS / 2));
    if suffix_start > prefix_end {
        segments.splice(
            prefix_end..suffix_start,
            [PathSegment {
                label: "⋯".into(),
                directory: None,
            }],
        );
    }
    if show_root && let Some(display_path) = display_path {
        segments.insert(
            0,
            PathSegment {
                label: display_path.root().label().to_string().into(),
                directory: Some(display_path.root().full_path.as_path().to_path_buf()),
            },
        );
    }
    segments
}

#[cfg(test)]
#[path = "tests/breadcrumbs_tests.rs"]
mod tests;
