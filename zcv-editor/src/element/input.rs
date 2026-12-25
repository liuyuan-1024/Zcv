//! 编辑器元素的动作注册与鼠标/滚轮事件处理。

use std::{collections::BTreeSet, rc::Rc, sync::Arc};

use gpui::{
    App, Context, DispatchPhase, FocusHandle, InteractiveElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta, ScrollEvent, Window, point, px,
};
use zcv_text::Line;

use super::{EditorElement, PrepaintState, diff::contains_hunk_region};
use crate::view::{Editor, EditorMode};

impl EditorElement {
    pub(crate) fn register_actions<E: InteractiveElement>(
        element: E,
        cx: &mut Context<Editor>,
    ) -> E {
        element
            .on_action(cx.listener(Editor::handle_move_left))
            .on_action(cx.listener(Editor::handle_move_right))
            .on_action(cx.listener(Editor::handle_move_up))
            .on_action(cx.listener(Editor::handle_move_down))
            .on_action(cx.listener(Editor::handle_move_to_previous_word))
            .on_action(cx.listener(Editor::handle_move_to_next_word))
            .on_action(cx.listener(Editor::handle_move_to_beginning_of_line))
            .on_action(cx.listener(Editor::handle_move_to_end_of_line))
            .on_action(cx.listener(Editor::handle_move_to_beginning))
            .on_action(cx.listener(Editor::handle_move_to_end))
            .on_action(cx.listener(Editor::handle_move_page_up))
            .on_action(cx.listener(Editor::handle_move_page_down))
            .on_action(cx.listener(Editor::handle_select_left))
            .on_action(cx.listener(Editor::handle_select_right))
            .on_action(cx.listener(Editor::handle_select_up))
            .on_action(cx.listener(Editor::handle_select_down))
            .on_action(cx.listener(Editor::handle_select_to_previous_word))
            .on_action(cx.listener(Editor::handle_select_to_next_word))
            .on_action(cx.listener(Editor::handle_select_to_beginning_of_line))
            .on_action(cx.listener(Editor::handle_select_to_end_of_line))
            .on_action(cx.listener(Editor::handle_select_to_beginning))
            .on_action(cx.listener(Editor::handle_select_to_end))
            .on_action(cx.listener(Editor::handle_select_page_up))
            .on_action(cx.listener(Editor::handle_select_page_down))
            .on_action(cx.listener(Editor::handle_select_all))
            .on_action(cx.listener(Editor::handle_select_larger_syntax_node))
            .on_action(cx.listener(Editor::handle_select_smaller_syntax_node))
            .on_action(cx.listener(Editor::handle_backspace))
            .on_action(cx.listener(Editor::handle_delete))
            .on_action(cx.listener(Editor::handle_delete_to_previous_word_start))
            .on_action(cx.listener(Editor::handle_delete_to_next_word_end))
            .on_action(cx.listener(Editor::handle_delete_to_beginning_of_line))
            .on_action(cx.listener(Editor::handle_delete_to_end_of_line))
            .on_action(cx.listener(Editor::handle_newline))
            .on_action(cx.listener(Editor::handle_undo))
            .on_action(cx.listener(Editor::handle_redo))
            .on_action(cx.listener(Editor::handle_cut))
            .on_action(cx.listener(Editor::handle_copy))
            .on_action(cx.listener(Editor::handle_paste))
            .on_action(cx.listener(Editor::handle_indent))
            .on_action(cx.listener(Editor::handle_outdent))
            .on_action(cx.listener(Editor::add_annotation))
            .on_action(cx.listener(Editor::toggle_annotation))
            .on_action(cx.listener(Editor::toggle_all_annotations))
            .on_action(cx.listener(Editor::next_annotation))
            .on_action(cx.listener(Editor::prev_annotation))
            .on_action(cx.listener(Editor::handle_toggle_comments))
            .on_action(cx.listener(Editor::handle_move_line_up))
            .on_action(cx.listener(Editor::handle_move_line_down))
            .on_action(cx.listener(Editor::toggle_indent_guides))
            .on_action(cx.listener(Editor::handle_unfold_all))
            .on_action(cx.listener(Editor::handle_open_excerpts))
            .on_action(cx.listener(Editor::handle_cancel))
    }

    pub(super) fn register_mouse_and_scroll_handlers(
        &self,
        prepaint: &PrepaintState,
        focus: &FocusHandle,
        can_annotate: bool,
        marked_lines: BTreeSet<Line>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = self.editor.clone();
        let event_layout = Rc::clone(&prepaint.layout);
        let hitbox = prepaint.hitbox.clone();
        let deleted_hunk_hitboxes = prepaint.deleted_hunk_hitboxes.clone();
        let placeholder_hitboxes = prepaint.placeholder_hitboxes.clone();
        let mouse_focus = focus.clone();
        let hunk_hover_editor = self.editor.clone();
        let fold_hover_layout = Rc::clone(&event_layout);
        let hunk_hover_regions = Arc::new(
            prepaint
                .diff_hunk_controls
                .iter()
                .map(|controls| {
                    (
                        controls.hunk_index,
                        controls.hover_bounds,
                        controls.control_bounds,
                    )
                })
                .collect::<Vec<_>>(),
        );
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
            if phase == DispatchPhase::Capture {
                let hovered_hunk = hunk_hover_regions.iter().find_map(
                    |(hunk_index, hover_bounds, control_bounds)| {
                        (contains_hunk_region(*hover_bounds, event.position)
                            || control_bounds
                                .is_some_and(|bounds| contains_hunk_region(bounds, event.position)))
                        .then_some(*hunk_index)
                    },
                );
                let gutter_hovered = fold_hover_layout
                    .gutter
                    .as_ref()
                    .is_some_and(|gutter| gutter.bounds.contains(&event.position));
                let gutter_hovered_line = fold_hover_layout
                    .gutter
                    .as_ref()
                    .and_then(|gutter| gutter.exact_row_line_for_position(event.position));
                hunk_hover_editor.update(cx, |editor, cx| {
                    editor.set_hovered_diff_hunk(hovered_hunk, cx);
                    editor.set_gutter_hover(gutter_hovered, gutter_hovered_line, cx);
                });
            }
        });
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                return;
            }
            if event.button == MouseButton::Right {
                if event_layout
                    .gutter
                    .as_ref()
                    .is_some_and(|gutter| gutter.bounds.contains(&event.position))
                {
                    return;
                }
                if let Some(display_point) = event_layout.display_point_for_position(event.position)
                {
                    editor.update(cx, |editor, cx| {
                        editor.prepare_selection_for_context_menu(display_point, cx);
                    });
                }
                window.focus(&mouse_focus, cx);
                editor.update(cx, |editor, cx| {
                    editor.deploy_text_context_menu(event.position, window, cx);
                });
                cx.stop_propagation();
                return;
            }
            if event.button != MouseButton::Left {
                return;
            }
            // hunk 色带点击：切换折叠/展开（先于 gutter 行号选行命中）。
            if let Some((_, index, _, _)) = deleted_hunk_hitboxes
                .iter()
                .find(|(hitbox, _, _, _)| hitbox.is_hovered(window))
            {
                editor.update(cx, |editor, cx| {
                    editor.toggle_diff_hunk_at(*index, cx);
                    cx.notify();
                });
                window.focus(&mouse_focus, cx);
                cx.stop_propagation();
                return;
            }
            // 折叠占位符点击：展开该行（交互型，直接调 Entity 方法；先于 gutter 行号选行）。
            // crease 箭头点击由 Button 组件自带的 on_click 处理。
            if let Some((_, line)) = placeholder_hitboxes
                .iter()
                .find(|(hitbox, _)| hitbox.is_hovered(window))
            {
                editor.update(cx, |editor, cx| editor.toggle_fold_at_line(*line, cx));
                window.focus(&mouse_focus, cx);
                cx.stop_propagation();
                return;
            }
            if let Some(gutter) = &event_layout.gutter {
                if can_annotate && let Some(line) = gutter.annotation_slot(event.position) {
                    let has_mark = marked_lines.contains(&line);
                    editor.update(cx, |e, cx| {
                        if has_mark {
                            e.toggle_line_annotations(line, cx);
                        } else {
                            e.begin_annotation_drag(line);
                            cx.notify();
                        }
                    });
                    window.focus(&mouse_focus, cx);
                    cx.stop_propagation();
                    return;
                }
                if let Some(line) = gutter.logical_line_for_position(event.position) {
                    editor.update(cx, |editor, cx| {
                        editor.select_line(line, event.modifiers.shift, cx);
                        cx.notify();
                    });
                    window.focus(&mouse_focus, cx);
                    cx.stop_propagation();
                    return;
                }
                if gutter.bounds.contains(&event.position) {
                    return;
                }
            }
            let Some(display_point) = event_layout.display_point_for_position(event.position)
            else {
                return;
            };
            editor.update(cx, |editor, cx| {
                editor.begin_selection(display_point, event.click_count, event.modifiers.shift, cx);
            });
            window.focus(&mouse_focus, cx);
            cx.stop_propagation();
        });

        // 拖拽扩展选区：按住左键移动时按点击粒度更新选区；
        // 鼠标拖出文本视口边缘时，由 Editor 的 16ms 自动滚动状态机持续滚动、选区随之扩展；
        // 无按键移动时兜底结束拖拽（覆盖"窗口外释放后移回"等漏网场景）。
        let drag_editor = self.editor.clone();
        let drag_layout = Rc::clone(&prepaint.layout);
        let drag_text_bounds = prepaint.layout.text_clip_bounds;
        let drag_line_height = prepaint.layout.line_height;
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if !event.dragging() {
                drag_editor.update(cx, |editor, cx| {
                    editor.end_selection();
                    editor.cancel_annotation_drag(cx);
                });
                return;
            }
            let Some(display_point) = drag_layout.display_point_for_position(event.position) else {
                return;
            };
            drag_editor.update(cx, |editor, cx| {
                // 拖拽事件是窗口级的（`dragging` 为任意面板的按下状态）：
                // 只有编辑器自身正在拖拽选区时才滚动/扩展选区，避免终端等面板拖拽时编辑器联动滚动。
                if editor.annotation_drag().is_some() {
                    cx.notify();
                    return;
                }
                if !editor.has_pending_selection() {
                    return;
                }
                editor.set_drag_autoscroll(event.position, drag_text_bounds, drag_line_height);
                editor.update_selection(display_point, cx);
                if editor.drag_autoscroll_active() {
                    editor.schedule_drag_autoscroll(cx);
                }
            });
        });

        let up_editor = self.editor.clone();
        let up_layout = prepaint.layout.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            up_editor.update(cx, |editor, cx| {
                editor.end_selection();
                if can_annotate && event.button == MouseButton::Left {
                    let line = up_layout.gutter.as_ref().and_then(|g| {
                        g.logical_line_for_position(point(
                            g.bounds.left() + px(1.),
                            event.position.y,
                        ))
                    });
                    editor.finish_annotation_drag(line, window, cx);
                }
            });
        });

        let scroll_editor = self.editor.clone();
        let scroll_hitbox = prepaint.hitbox.clone();
        let scroll_line_height = prepaint.layout.line_height;
        let scroll_em_advance = prepaint.em_advance;
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !scroll_hitbox.should_handle_scroll(window) {
                return;
            }
            let handled = scroll_editor.update(cx, |editor, cx| {
                let delta = match event.delta {
                    ScrollDelta::Pixels(mut delta) => {
                        editor.filter_scroll_delta(&mut delta, event.touch_phase);
                        delta
                    }
                    // 离散滚轮不参与手势主轴过滤，只按内容度量换算。
                    ScrollDelta::Lines(delta) => {
                        point(scroll_em_advance * delta.x, scroll_line_height * delta.y)
                    }
                };
                if delta == point(Pixels::ZERO, Pixels::ZERO) {
                    return false;
                }
                let scrolled = editor.scroll_by(delta, cx);
                let contain_vertical = matches!(editor.mode(), EditorMode::AutoHeight { .. })
                    && editor.max_scroll_top() > Pixels::ZERO
                    && delta.y != Pixels::ZERO;
                scrolled || contain_vertical
            });
            if handled {
                cx.stop_propagation();
            }
        });

        if let Some(scrollbar_layout) = &prepaint.scrollbar {
            self.register_scrollbar_handlers(scrollbar_layout, window, cx);
        }
    }
}
