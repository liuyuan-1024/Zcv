//! 编辑器通用标注工具栏项：统计当前活动 Editor 可见标注并提供筛选菜单与上下跳转。

use gpui::{
    App, Context, Empty, Entity, EventEmitter, ParentElement, Render, Styled, Subscription, Window,
    div, prelude::*,
};
use zcv_actions::{NextAnnotation, PrevAnnotation};
use zcv_theme::{color, scale};
use zcv_ui::{
    Button, ButtonSize, ButtonStyle, ContextMenu, ContextMenuEntry, ContextMenuHost, OverlayAnchor,
    Surface,
};
use zcv_workspace::{
    ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView, Workspace,
};

use crate::{
    Editor,
    view::{AnnotationNavigationScope, AnnotationSummary},
};

/// 在每个新建 Pane 的工具栏注册通用标注统计与导航项。
pub fn install_toolbar_items(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    workspace.on_pane_added(
        |pane, window, cx| {
            let controls = cx.new(AnnotationControls::new);
            pane.update(cx, |pane, cx| {
                pane.toolbar().update(cx, |toolbar, cx| {
                    toolbar.add_item(controls, window, cx);
                });
            });
        },
        window,
        cx,
    );
}

fn scope_label(scope: AnnotationNavigationScope, cx: &App) -> &'static str {
    use zcv_i18n::key::editor as k;
    let key = match scope {
        AnnotationNavigationScope::All => k::ANNOTATION_SCOPE_ALL,
        AnnotationNavigationScope::Actionable => k::ANNOTATION_SCOPE_ACTIONABLE,
        AnnotationNavigationScope::Pending => k::ANNOTATION_SCOPE_PENDING,
        AnnotationNavigationScope::NeedsReview => k::ANNOTATION_SCOPE_NEEDS_REVIEW,
        AnnotationNavigationScope::Note => k::ANNOTATION_SCOPE_NOTE,
        AnnotationNavigationScope::Resolved => k::ANNOTATION_SCOPE_RESOLVED,
    };
    zcv_i18n::t(cx, key)
}

struct AnnotationControls {
    active_item: Option<Box<dyn ItemHandle>>,
    active_editor: Option<Entity<Editor>>,
    summary: AnnotationSummary,
    menu: ContextMenuHost,
    _item_subscription: Option<Subscription>,
    _editor_subscription: Option<Subscription>,
}

impl AnnotationControls {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            active_item: None,
            active_editor: None,
            summary: AnnotationSummary::default(),
            menu: ContextMenuHost::new(cx.focus_handle(), cx.entity_id()),
            _item_subscription: None,
            _editor_subscription: None,
        }
    }

    fn location(&self) -> PaneToolbarItemLocation {
        if self.summary.total > 0 {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }

    fn effective_scope(&self, cx: &App) -> AnnotationNavigationScope {
        self.active_editor
            .as_ref()
            .map(|editor| editor.read(cx).annotation_navigation_scope(cx))
            .unwrap_or(AnnotationNavigationScope::All)
    }

    #[cfg(test)]
    fn progress_text(&self, cx: &App) -> Option<String> {
        self.progress_text_for_scope(self.effective_scope(cx), cx)
    }

    fn progress_text_for_scope(
        &self,
        scope: AnnotationNavigationScope,
        cx: &App,
    ) -> Option<String> {
        let editor = self.active_editor.as_ref()?;
        let (current, total) = editor.read(cx).annotation_position_in_scope(scope, cx);
        if total == 0 {
            return None;
        }
        let current_display = current.map_or(0, |index| index + 1);
        Some(format!(
            "{} {current_display}/{total}",
            scope_label(scope, cx)
        ))
    }

    fn refresh_summary(&mut self, cx: &App) -> PaneToolbarItemLocation {
        self.summary = self
            .active_editor
            .as_ref()
            .map(|editor| editor.read(cx).annotation_summary(cx))
            .unwrap_or_default();
        self.location()
    }

    fn sync_editor(&mut self, cx: &mut Context<Self>) -> PaneToolbarItemLocation {
        let next_editor = self
            .active_item
            .as_deref()
            .and_then(|item| item.act_as::<Editor>(cx));
        let editor_changed = match (&self.active_editor, &next_editor) {
            (Some(current), Some(next)) => current.entity_id() != next.entity_id(),
            (None, None) => false,
            _ => true,
        };
        if editor_changed {
            self._editor_subscription = next_editor.as_ref().map(|editor| {
                cx.observe(editor, |this, _, cx| {
                    let location = this.refresh_summary(cx);
                    cx.emit(PaneToolbarItemEvent::ChangeLocation(location));
                    cx.notify();
                })
            });
            self.active_editor = next_editor;
        }
        self.refresh_summary(cx)
    }

    fn toggle_scope_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_open() {
            self.menu.dismiss(window, cx);
            return;
        }
        let Some(editor) = self.active_editor.clone() else {
            return;
        };
        let summary = self.summary;
        let current = self.effective_scope(cx);
        let menu = ContextMenu::build(window, cx, move |mut menu, _, cx| {
            let options = [
                AnnotationNavigationScope::All,
                AnnotationNavigationScope::Actionable,
                AnnotationNavigationScope::Pending,
                AnnotationNavigationScope::NeedsReview,
                AnnotationNavigationScope::Note,
                AnnotationNavigationScope::Resolved,
            ];
            for scope in options {
                let label = scope_label(scope, cx);
                let count = scope.count(summary);
                let visible = match scope {
                    AnnotationNavigationScope::Actionable => {
                        summary.pending > 0 && summary.needs_review > 0
                    }
                    _ => count > 0,
                };
                if !visible {
                    continue;
                }
                let target_editor = editor.downgrade();
                menu = menu.entry(
                    ContextMenuEntry::new(format!("{label} ({count})"))
                        .checked(scope == current)
                        .handler(move |_, _, cx| {
                            if let Some(editor) = target_editor.upgrade() {
                                editor.update(cx, |editor, cx| {
                                    editor.set_annotation_navigation_scope(Some(scope), cx);
                                });
                            }
                        }),
                );
            }
            menu.select_checked_or_first()
        });
        self.menu.deploy(
            menu,
            OverlayAnchor::AtTrigger,
            |this, window, cx| {
                this.menu.dismiss(window, cx);
            },
            window,
            cx,
        );
    }
}

impl EventEmitter<PaneToolbarItemEvent> for AnnotationControls {}

impl PaneToolbarItemView for AnnotationControls {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        if self.menu.is_open() {
            self.menu.dismiss(window, cx);
        }
        self.active_item = active_pane_item.map(ItemHandle::boxed_clone);
        let weak = cx.weak_entity();
        self._item_subscription = self.active_item.as_ref().map(|item| {
            item.subscribe_to_item_events(
                cx,
                Box::new(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        let location = this.sync_editor(cx);
                        cx.emit(PaneToolbarItemEvent::ChangeLocation(location));
                        cx.notify();
                    });
                }),
            )
        });
        let location = self.sync_editor(cx);
        cx.notify();
        location
    }
}

impl Render for AnnotationControls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(editor) = self.active_editor.as_ref() else {
            return Empty.into_any_element();
        };
        if self.summary.total == 0 {
            return Empty.into_any_element();
        }
        let scope = self.effective_scope(cx);
        let Some(progress_text) = self.progress_text_for_scope(scope, cx) else {
            return Empty.into_any_element();
        };
        let colors = *color::current(cx);
        use zcv_i18n::key::editor as k;
        let (text_color, prev_key, next_key) = match scope {
            AnnotationNavigationScope::Actionable => (
                colors.status_warning,
                k::PREV_ACTIONABLE_ANNOTATION,
                k::NEXT_ACTIONABLE_ANNOTATION,
            ),
            AnnotationNavigationScope::NeedsReview => (
                colors.status_warning,
                k::PREV_NEEDS_REVIEW_ANNOTATION,
                k::NEXT_NEEDS_REVIEW_ANNOTATION,
            ),
            AnnotationNavigationScope::Pending => (
                colors.icon_accent,
                k::PREV_PENDING_ANNOTATION,
                k::NEXT_PENDING_ANNOTATION,
            ),
            AnnotationNavigationScope::Note => (
                colors.status_info,
                k::PREV_NOTE_ANNOTATION,
                k::NEXT_NOTE_ANNOTATION,
            ),
            AnnotationNavigationScope::Resolved => (
                colors.status_success,
                k::PREV_RESOLVED_ANNOTATION,
                k::NEXT_RESOLVED_ANNOTATION,
            ),
            AnnotationNavigationScope::All => {
                (colors.text_muted, k::PREV_ANNOTATION, k::NEXT_ANNOTATION)
            }
        };
        let prev_tooltip = zcv_i18n::t(cx, prev_key);
        let next_tooltip = zcv_i18n::t(cx, next_key);
        let trigger = Button::text("editor-annotation-scope", progress_text, ButtonSize::Inline)
            .style(ButtonStyle::Ghost)
            .color(text_color)
            .label(zcv_i18n::t(
                cx,
                zcv_i18n::key::editor::SWITCH_ANNOTATION_SCOPE,
            ))
            .selected(self.menu.is_open())
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_scope_menu(window, cx);
            }));
        let scope_selector = div()
            .relative()
            .debug_selector(|| "editor-annotation-scope-trigger".into())
            .child(trigger)
            .children(self.menu.render_dropdown(window));
        let nav_button =
            |id: &'static str, icon: &'static str, tooltip: &'static str, forward: bool| {
                let nav_editor = editor.downgrade();
                let button = Button::icon(id, icon, ButtonSize::Inline).label(tooltip);
                let on_click = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                    if let Some(editor) = nav_editor.upgrade() {
                        editor.update(cx, |editor, cx| {
                            editor.navigate_annotation_in_scope(forward, scope, cx);
                            window.focus(&editor.focus_handle(), cx);
                        });
                    }
                };
                if forward {
                    button.on_action_click(NextAnnotation, on_click)
                } else {
                    button.on_action_click(PrevAnnotation, on_click)
                }
            };
        // 与 Stepper / SegmentedControl 一致，使用 L1 复合控件底槽将“筛选 + 上下跳转”收拢为独立视觉单元。
        Surface::inline(cx)
            .control_box()
            .debug_selector(|| "editor-annotation-controls".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(scale::S2)
            .child(scope_selector)
            .child(nav_button(
                "editor-prev-annotation",
                "icons/chevron_up.svg",
                prev_tooltip,
                false,
            ))
            .child(nav_button(
                "editor-next-annotation",
                "icons/chevron_down.svg",
                next_tooltip,
                true,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{FocusHandle, Focusable, Modifiers, SharedString, TestAppContext};
    use zcv_multi_buffer::MultiBuffer;
    use zcv_path::AbsolutePathBuf;
    use zcv_project::Project;
    use zcv_settings::{SettingsStore, UserSettings};
    use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};
    use zcv_workspace::Item;

    use super::*;
    use crate::test_support::{TestWatcher, test_registry};

    struct NonEditorItem {
        focus: FocusHandle,
    }

    impl Focusable for NonEditorItem {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.focus.clone()
        }
    }

    impl EventEmitter<()> for NonEditorItem {}

    impl Render for NonEditorItem {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }

    impl Item for NonEditorItem {
        type Event = ();

        fn tab_content_text(&self, _: &App) -> SharedString {
            "非编辑器".into()
        }
    }

    #[gpui::test]
    fn annotation_controls_track_active_editor_and_non_editor_items(cx: &mut TestAppContext) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        let dir = tempfile::tempdir().unwrap();
        let root = AbsolutePathBuf::canonicalize(dir.path())
            .unwrap()
            .into_path_buf();
        let path = root.join("main.rs");
        std::fs::write(&path, "first\nsecond\nthird").unwrap();
        let project = cx.new(|cx| {
            Project::new_with_watcher(vec![root], Arc::new(TestWatcher), test_registry(), cx)
                .unwrap()
        });
        let buffer = project.update(cx, |p, cx| p.open_buffer(&path, cx).unwrap());
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(buffer.clone(), cx));
        let editor = cx.new(|cx| {
            let mut editor = Editor::for_multi_buffer(multi_buffer, cx);
            editor.bind_annotations(project.clone(), cx);
            editor
        });
        let non_editor = cx.new(|cx| NonEditorItem {
            focus: cx.focus_handle(),
        });
        let (controls, visual) = cx.add_window_view(|_, cx| AnnotationControls::new(cx));

        // 无标注的普通编辑器：隐藏。
        visual.update(|window, cx| {
            let location = controls.update(cx, |controls, cx| {
                controls.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx)
            });
            assert_eq!(location, PaneToolbarItemLocation::Hidden);
            assert_eq!(controls.read(cx).summary, AnnotationSummary::default());
        });

        // 新增一条 Pending 标注：自动显示并统计为 pending = 1。
        let first_id = project.update(visual, |p, cx| {
            p.create_annotation(
                &path,
                TextRange::new(ByteOffset::new(0), ByteOffset::new(5)).unwrap(),
                "待处理".into(),
                cx,
            )
            .unwrap()
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, _| {
            assert_eq!(controls.location(), PaneToolbarItemLocation::PrimaryRight);
            assert_eq!(
                controls.summary,
                AnnotationSummary {
                    total: 1,
                    pending: 1,
                    needs_review: 0,
                    note: 0,
                    resolved: 0,
                }
            );
        });

        // 再新增一条标注并修改其对应源码进入 NeedsReview：pending 与 needs_review 互斥。
        let second_id = project.update(visual, |p, cx| {
            p.create_annotation(
                &path,
                TextRange::new(ByteOffset::new(6), ByteOffset::new(12)).unwrap(),
                "待验收".into(),
                cx,
            )
            .unwrap()
        });
        buffer.update(visual, |buffer, cx| {
            buffer
                .edit(
                    [Edit::insert(ByteOffset::new(7), "x").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, _| {
            assert_eq!(
                controls.summary,
                AnnotationSummary {
                    total: 2,
                    pending: 1,
                    needs_review: 1,
                    note: 0,
                    resolved: 0,
                }
            );
        });

        // 切换为无编辑器的 Item：隐藏。
        visual.update(|window, cx| {
            let location = controls.update(cx, |controls, cx| {
                controls.set_active_pane_item(Some(&non_editor as &dyn ItemHandle), window, cx)
            });
            assert_eq!(location, PaneToolbarItemLocation::Hidden);
        });

        // 切回编辑器并删除全部标注：恢复隐藏。
        visual.update(|window, cx| {
            let location = controls.update(cx, |controls, cx| {
                controls.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx)
            });
            assert_eq!(location, PaneToolbarItemLocation::PrimaryRight);
        });
        project.update(visual, |p, cx| {
            p.delete_annotation(&path, &first_id, cx);
            p.delete_annotation(&path, &second_id, cx);
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, _| {
            assert_eq!(controls.location(), PaneToolbarItemLocation::Hidden);
            assert_eq!(controls.summary, AnnotationSummary::default());
        });
    }

    #[gpui::test]
    fn scope_menu_switches_navigation_and_falls_back_when_empty(cx: &mut TestAppContext) {
        use zcv_project::AnnotationStatus;
        cx.set_global(SettingsStore::new(UserSettings::default()));
        let dir = tempfile::tempdir().unwrap();
        let root = AbsolutePathBuf::canonicalize(dir.path())
            .unwrap()
            .into_path_buf();
        let path = root.join("main.rs");
        std::fs::write(&path, "zero\none\ntwo\nthree").unwrap();
        let project = cx.new(|cx| {
            Project::new_with_watcher(vec![root], Arc::new(TestWatcher), test_registry(), cx)
                .unwrap()
        });
        let buffer = project.update(cx, |p, cx| p.open_buffer(&path, cx).unwrap());
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(buffer.clone(), cx));
        let editor = cx.new(|cx| {
            let mut editor = Editor::for_multi_buffer(multi_buffer, cx);
            editor.bind_annotations(project.clone(), cx);
            editor
        });
        let (p1, n1, r1, p2) = project.update(cx, |p, cx| {
            let p1 = p
                .create_annotation(
                    &path,
                    TextRange::new(ByteOffset::new(0), ByteOffset::new(4)).unwrap(),
                    "p1".into(),
                    cx,
                )
                .unwrap();
            let n1 = p
                .create_annotation(
                    &path,
                    TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap(),
                    "n1".into(),
                    cx,
                )
                .unwrap();
            let r1 = p
                .create_annotation(
                    &path,
                    TextRange::new(ByteOffset::new(9), ByteOffset::new(12)).unwrap(),
                    "r1".into(),
                    cx,
                )
                .unwrap();
            let p2 = p
                .create_annotation(
                    &path,
                    TextRange::new(ByteOffset::new(13), ByteOffset::new(18)).unwrap(),
                    "p2".into(),
                    cx,
                )
                .unwrap();
            p.set_annotation_status(&path, &n1, AnnotationStatus::Note, cx);
            p.set_annotation_status(&path, &r1, AnnotationStatus::Resolved, cx);
            (p1, n1, r1, p2)
        });
        let (controls, visual) = cx.add_window_view(|_, cx| AnnotationControls::new(cx));
        visual.update(|window, cx| {
            controls.update(cx, |controls, cx| {
                controls.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx)
            });
        });
        visual.run_until_parked();
        visual.refresh().unwrap();

        // 默认范围跟随 Pending。
        controls.read_with(visual, |controls, cx| {
            assert_eq!(
                controls.summary,
                AnnotationSummary {
                    total: 4,
                    pending: 2,
                    needs_review: 0,
                    note: 1,
                    resolved: 1,
                }
            );
            assert_eq!(
                controls.effective_scope(cx),
                AnnotationNavigationScope::Pending
            );
        });

        // 打开筛选菜单：顺序为 全部(0) / 待处理(1) / 备注(2) / 已解决(3)，点击 备注。
        let trigger = visual
            .debug_bounds("editor-annotation-scope-trigger")
            .unwrap()
            .center();
        visual.simulate_click(trigger, Modifiers::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        let note_item = visual
            .debug_bounds("context-menu-item-2")
            .expect("菜单应包含备注项")
            .center();
        visual.simulate_mouse_move(note_item, None, Modifiers::default());
        visual.simulate_click(note_item, Modifiers::default());
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(
                controls.effective_scope(cx),
                AnnotationNavigationScope::Note
            );
        });
        editor.update(visual, |e, cx| {
            assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::Note, cx));
            assert_eq!(e.selections(cx).primary().head().get(), 5);
            assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::Note, cx));
            assert_eq!(e.selections(cx).primary().head().get(), 5);
        });

        // 删除唯一的 Note 后，selected_scope 自动清空并回落到 Pending。
        project.update(visual, |p, cx| {
            p.delete_annotation(&path, &n1, cx);
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(
                controls.effective_scope(cx),
                AnnotationNavigationScope::Pending
            );
        });

        // 切换菜单到已解决（此刻顺序：全部(0) / 待处理(1) / 已解决(2)）。
        visual.refresh().unwrap();
        let trigger = visual
            .debug_bounds("editor-annotation-scope-trigger")
            .unwrap()
            .center();
        visual.simulate_click(trigger, Modifiers::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        let resolved_item = visual
            .debug_bounds("context-menu-item-2")
            .expect("菜单应包含已解决项")
            .center();
        visual.simulate_mouse_move(resolved_item, None, Modifiers::default());
        visual.simulate_click(resolved_item, Modifiers::default());
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(
                controls.effective_scope(cx),
                AnnotationNavigationScope::Resolved
            );
        });
        editor.update(visual, |e, cx| {
            assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::Resolved, cx));
            assert_eq!(e.selections(cx).primary().head().get(), 9);
        });

        // 切回菜单选择第 0 项「全部」，应按顺序遍历全部标注。
        visual.refresh().unwrap();
        let trigger = visual
            .debug_bounds("editor-annotation-scope-trigger")
            .unwrap()
            .center();
        visual.simulate_click(trigger, Modifiers::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        let all_item = visual
            .debug_bounds("context-menu-item-0")
            .expect("菜单应包含全部项")
            .center();
        visual.simulate_mouse_move(all_item, None, Modifiers::default());
        visual.simulate_click(all_item, Modifiers::default());
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.effective_scope(cx), AnnotationNavigationScope::All);
        });
        editor.update(visual, |e, cx| {
            let mut visited = Vec::new();
            for _ in 0..3 {
                assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::All, cx));
                visited.push(e.selections(cx).primary().head().get());
            }
            assert_eq!(visited, vec![13, 0, 9]);
        });

        // 删除全部剩余标注后，控件隐藏且自动回落。
        project.update(visual, |p, cx| {
            p.delete_annotation(&path, &p1, cx);
            p.delete_annotation(&path, &p2, cx);
            p.delete_annotation(&path, &r1, cx);
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.location(), PaneToolbarItemLocation::Hidden);
            assert_eq!(controls.effective_scope(cx), AnnotationNavigationScope::All);
        });
    }

    #[gpui::test]
    fn progress_text_tracks_navigation_cursor_and_scope(cx: &mut TestAppContext) {
        use zcv_project::AnnotationStatus;
        cx.set_global(SettingsStore::new(UserSettings::default()));
        let dir = tempfile::tempdir().unwrap();
        let root = AbsolutePathBuf::canonicalize(dir.path())
            .unwrap()
            .into_path_buf();
        let path = root.join("main.rs");
        std::fs::write(&path, "zero\none\ntwo\nthree\nfour\nfive").unwrap();
        let project = cx.new(|cx| {
            Project::new_with_watcher(vec![root], Arc::new(TestWatcher), test_registry(), cx)
                .unwrap()
        });
        let buffer = project.update(cx, |p, cx| p.open_buffer(&path, cx).unwrap());
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(buffer.clone(), cx));
        let editor = cx.new(|cx| {
            let mut editor = Editor::for_multi_buffer(multi_buffer, cx);
            editor.bind_annotations(project.clone(), cx);
            editor
        });
        // 构造：
        // - line 0 ("zero", 0..4): Pending
        // - line 1 ("one", 5..8): NeedsReview（通过编辑触发）
        // - line 2 ("two", 9..12): Pending
        // - line 3 ("three", 13..18): Note
        // - line 4 ("four", 19..23): 无标注
        project.update(cx, |p, cx| {
            p.create_annotation(
                &path,
                TextRange::new(ByteOffset::new(0), ByteOffset::new(4)).unwrap(),
                "p1".into(),
                cx,
            )
            .unwrap();
            p.create_annotation(
                &path,
                TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap(),
                "nr1".into(),
                cx,
            )
            .unwrap();
            p.create_annotation(
                &path,
                TextRange::new(ByteOffset::new(9), ByteOffset::new(12)).unwrap(),
                "p2".into(),
                cx,
            )
            .unwrap();
            let note = p
                .create_annotation(
                    &path,
                    TextRange::new(ByteOffset::new(13), ByteOffset::new(18)).unwrap(),
                    "n1".into(),
                    cx,
                )
                .unwrap();
            p.set_annotation_status(&path, &note, AnnotationStatus::Note, cx);
        });
        buffer.update(cx, |buffer, cx| {
            buffer
                .edit(
                    [Edit::insert(ByteOffset::new(6), "x").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
        });
        // 插入 1 字节后偏移：p1=0..4, nr1=5..9, p2=10..13, n1=14..19, 无标注行=20..24。
        let (controls, visual) = cx.add_window_view(|_, cx| AnnotationControls::new(cx));
        visual.update(|window, cx| {
            controls.update(cx, |controls, cx| {
                controls.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx)
            });
        });
        // 光标移到无标注行（"four"）。
        editor.update(visual, |e, cx| e.select_byte_range(20..20, cx));
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(
                controls.effective_scope(cx),
                AnnotationNavigationScope::Actionable
            );
            assert_eq!(controls.progress_text(cx).as_deref(), Some("未解决 0/3"));
        });

        // 连续下一条并回绕：1/3 -> 2/3 -> 3/3 -> 1/3。
        let mut texts = Vec::new();
        for _ in 0..4 {
            editor.update(visual, |e, cx| {
                assert!(e.navigate_annotation_in_scope(
                    true,
                    AnnotationNavigationScope::Actionable,
                    cx
                ));
            });
            visual.run_until_parked();
            texts.push(controls.read_with(visual, |c, cx| c.progress_text(cx).unwrap()));
        }
        assert_eq!(
            texts,
            vec!["未解决 1/3", "未解决 2/3", "未解决 3/3", "未解决 1/3"]
        );

        // 上一条回绕到 3/3。
        editor.update(visual, |e, cx| {
            assert!(e.navigate_annotation_in_scope(
                false,
                AnnotationNavigationScope::Actionable,
                cx
            ));
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.progress_text(cx).as_deref(), Some("未解决 3/3"));
        });

        // 手动移动光标进出标注范围，进度文本实时跟随。
        editor.update(visual, |e, cx| e.select_byte_range(6..6, cx));
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.progress_text(cx).as_deref(), Some("未解决 2/3"));
        });
        editor.update(visual, |e, cx| e.select_byte_range(20..20, cx));
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.progress_text(cx).as_deref(), Some("未解决 0/3"));
        });

        // 切换筛选范围：当前序号与总数按新范围实时重算。
        editor.update(visual, |e, cx| {
            e.select_byte_range(14..14, cx);
            e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::All), cx);
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.progress_text(cx).as_deref(), Some("全部 4/4"));
        });

        editor.update(visual, |e, cx| {
            e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::Note), cx);
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.progress_text(cx).as_deref(), Some("备注 1/1"));
        });

        editor.update(visual, |e, cx| {
            e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::NeedsReview), cx);
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.progress_text(cx).as_deref(), Some("待验收 0/1"));
        });

        editor.update(visual, |e, cx| {
            e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::Pending), cx);
            e.select_byte_range(10..10, cx);
        });
        visual.run_until_parked();
        controls.read_with(visual, |controls, cx| {
            assert_eq!(controls.progress_text(cx).as_deref(), Some("待处理 2/2"));
        });
    }
}
