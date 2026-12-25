//! 编辑器光标导航与选区扩展动作。

use zcv_actions::{
    Cancel, MoveDown, MoveLeft, MovePageDown, MovePageUp, MoveRight, MoveToBeginning,
    MoveToBeginningOfLine, MoveToEnd, MoveToEndOfLine, MoveToNextWord, MoveToPreviousWord, MoveUp,
    SelectAll, SelectDown, SelectLargerSyntaxNode, SelectLeft, SelectPageDown, SelectPageUp,
    SelectRight, SelectSmallerSyntaxNode, SelectToBeginning, SelectToBeginningOfLine, SelectToEnd,
    SelectToEndOfLine, SelectToNextWord, SelectToPreviousWord, SelectUp,
};
use zcv_text::{MovementDirection, MovementUnit};

use super::*;

enum Motion {
    ByUnit(MovementUnit),
    LineStep,
    PageStep(usize),
    DocumentEdge,
}

impl From<MovementUnit> for Motion {
    fn from(unit: MovementUnit) -> Self {
        Self::ByUnit(unit)
    }
}

impl Editor {
    fn move_selections(
        &mut self,
        direction: MovementDirection,
        motion: impl Into<Motion>,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let motion = motion.into();
        let selections = self.resolved_selections(cx);
        let display_snapshot = self.display_snapshot(cx);
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let base_run = TextRun {
            len: 0,
            font: text_style.font(),
            color: text_style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let primary_index = selections.primary_index();
        let outcome = selections
            .as_slice()
            .iter()
            .copied()
            .map(|selection| {
                // 非空选区按方向键移动时折叠到选区边缘：左右落在选区两端，上下从两端出发；
                // 词移动、行首尾等仍从 head 出发。
                let base = if extend || selection.is_caret() {
                    selection.head()
                } else {
                    match motion {
                        // 左右方向键与单行上下移动：从选区两端出发。
                        Motion::ByUnit(MovementUnit::Grapheme) | Motion::LineStep => {
                            match direction {
                                MovementDirection::Previous => selection.start(),
                                MovementDirection::Next => selection.end(),
                            }
                        }
                        // 翻页从选区底端出发（move_page_up/down 都基于 end）。
                        Motion::PageStep(_) => selection.end(),
                        _ => selection.head(),
                    }
                };
                // 垂直移动本次使用的目标像素横坐标；移动后持久化到选区。
                let mut vertical_goal: Option<f64> = None;
                let mut new_bias = DisplayBias::Right;
                let new_head = match motion {
                    Motion::ByUnit(unit) => {
                        // 左右方向键（grapheme 级）移动非空选区：折叠到选区端，不移动；
                        // 折叠到右端时保留视觉分裂点的左偏置，使选区终点在第 1 行末尾时不会跳行。
                        if !extend && !selection.is_caret() && unit == MovementUnit::Grapheme {
                            let collapse_bias = match direction {
                                MovementDirection::Previous => DisplayBias::Right,
                                MovementDirection::Next => {
                                    if display_snapshot.is_visual_split_boundary(base) {
                                        DisplayBias::Left
                                    } else {
                                        DisplayBias::Right
                                    }
                                }
                            };
                            return Ok(Selection::caret(base)
                                .with_goal(None)
                                .with_bias(collapse_bias));
                        }
                        // 软换行模式下行首/行尾按当前视觉显示行边界移动，其余单位走统一水平移动协议。
                        if unit == MovementUnit::LineEdge && display_snapshot.is_wrapped() {
                            let point = display_snapshot
                                .selection_head_display_point(selection)
                                .map_err(|error| TextError::InvariantViolation {
                                    location: "Editor::move_selections",
                                    detail: error.to_string(),
                                })?;
                            return match direction {
                                MovementDirection::Previous => display_snapshot
                                    .beginning_of_row(point)
                                    .map_err(|error| TextError::InvariantViolation {
                                        location: "Editor::move_selections",
                                        detail: error.to_string(),
                                    }),
                                MovementDirection::Next => display_snapshot
                                    .end_of_row(point)
                                    .map_err(|error| TextError::InvariantViolation {
                                        location: "Editor::move_selections",
                                        detail: error.to_string(),
                                    }),
                            }
                            .map(|(new_head, row_bias)| {
                                // 行内水平移动清除垂直移动遗留的像素目标。
                                (if extend {
                                    selection.with_head(new_head)
                                } else {
                                    Selection::caret(new_head)
                                })
                                .with_goal(None)
                                .with_bias(row_bias)
                            });
                        }
                        let (offset, visual_bias) = display_snapshot.move_position(
                            base,
                            selection.bias(),
                            direction,
                            unit,
                            extend,
                        )?;
                        new_bias = visual_bias;
                        offset
                    }
                    Motion::LineStep | Motion::PageStep(_) => {
                        let row_step = match motion {
                            Motion::PageStep(row_step) => row_step,
                            _ => 1,
                        };
                        let base_bias = if extend || selection.is_caret() {
                            selection.bias()
                        } else {
                            DisplayBias::Right
                        };
                        let point = display_snapshot
                            .offset_to_display_point_with_bias(base, base_bias)
                            .map_err(|error| TextError::InvariantViolation {
                                location: "Editor::move_selections",
                                detail: error.to_string(),
                            })?;
                        // 持久目标是塑形后的像素 x，而非显示列。
                        let goal_x = match selection.goal() {
                            Some(x) => px(x as f32),
                            None => display_snapshot
                                .x_for_display_point(
                                    point,
                                    window.text_system(),
                                    font_size,
                                    &base_run,
                                    cx,
                                )
                                .ok_or_else(|| TextError::InvariantViolation {
                                    location: "Editor::move_selections",
                                    detail: "无法测量当前显示行".into(),
                                })?,
                        };
                        let goal = f64::from(f32::from(goal_x));
                        vertical_goal = Some(goal);
                        let last_row = display_snapshot.line_count().saturating_sub(1);
                        if direction == MovementDirection::Previous
                            && point.row() == DisplayRow::ZERO
                        {
                            return Ok(if extend {
                                selection
                                    .with_head(MultiBufferOffset::ZERO)
                                    .with_goal(Some(goal))
                            } else {
                                Selection::caret(MultiBufferOffset::ZERO).with_goal(Some(goal))
                            });
                        }
                        if direction == MovementDirection::Next && point.row().get() >= last_row {
                            let new_head = display_snapshot.buffer_snapshot().len_bytes();
                            return Ok(if extend {
                                selection.with_head(new_head).with_goal(Some(goal))
                            } else {
                                Selection::caret(new_head).with_goal(Some(goal))
                            });
                        }
                        let target_row = match direction {
                            MovementDirection::Previous => {
                                point.row().get().saturating_sub(row_step)
                            }
                            MovementDirection::Next => {
                                point.row().get().saturating_add(row_step).min(last_row)
                            }
                        };
                        let fold_bias = match direction {
                            MovementDirection::Previous => DisplayBias::Left,
                            MovementDirection::Next => DisplayBias::Right,
                        };
                        let target_row = DisplayRow::new(target_row);
                        let target_column = display_snapshot
                            .display_column_for_x(
                                target_row,
                                goal_x,
                                window.text_system(),
                                font_size,
                                &base_run,
                                cx,
                            )
                            .ok_or_else(|| TextError::InvariantViolation {
                                location: "Editor::move_selections",
                                detail: "无法测量目标显示行".into(),
                            })?;
                        let (offset, visual_bias) = display_snapshot
                            .resolve_display_point(
                                DisplayPoint::new(target_row, target_column),
                                fold_bias,
                            )
                            .map_err(|error| TextError::InvariantViolation {
                                location: "Editor::move_selections",
                                detail: error.to_string(),
                            })?;
                        new_bias = visual_bias;
                        offset
                    }
                    Motion::DocumentEdge => match direction {
                        MovementDirection::Previous => MultiBufferOffset::ZERO,
                        MovementDirection::Next => display_snapshot.buffer_snapshot().len_bytes(),
                    },
                };
                // 垂直移动保留目标像素 x（即使被行尾钳制）；其余移动清除 goal。
                Ok((if extend {
                    selection.with_head(new_head)
                } else {
                    Selection::caret(new_head)
                })
                .with_goal(vertical_goal)
                .with_bias(new_bias))
            })
            .collect::<TextResult<Vec<_>>>()
            .map(|selections| SelectionSet::new_with_primary(selections, primary_index));
        match outcome {
            Ok(selections) => {
                // 普通光标移动结束结构化选择扩展链，避免下次收缩跳回移动前选区。
                self.change_selections(selections, cx);
                if matches!(motion, Motion::PageStep(_)) {
                    let display_snapshot = self.display_snapshot(cx).clone();
                    self.scroll_manager
                        .scroll_page(direction == MovementDirection::Next, &display_snapshot);
                }
                self.request_autoscroll(cx);
                self.input_layout = None;
                cx.notify();
            }
            Err(error) => cx.emit(EditorEvent::Error(format!("选区移动失败：{error:#}"))),
        }
    }

    pub(crate) fn handle_move_left(
        &mut self,
        _: &MoveLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Grapheme,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_right(
        &mut self,
        _: &MoveRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Grapheme,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_up(
        &mut self,
        _: &MoveUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(
            MovementDirection::Previous,
            Motion::LineStep,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_down(
        &mut self,
        _: &MoveDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(MovementDirection::Next, Motion::LineStep, false, window, cx);
    }

    pub(crate) fn handle_move_to_previous_word(
        &mut self,
        _: &MoveToPreviousWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Word,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_to_next_word(
        &mut self,
        _: &MoveToNextWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Word,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_to_beginning_of_line(
        &mut self,
        _: &MoveToBeginningOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::LineEdge,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_to_end_of_line(
        &mut self,
        _: &MoveToEndOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::LineEdge,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_to_beginning(
        &mut self,
        _: &MoveToBeginning,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(
            MovementDirection::Previous,
            Motion::DocumentEdge,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_to_end(
        &mut self,
        _: &MoveToEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(
            MovementDirection::Next,
            Motion::DocumentEdge,
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_page_up(
        &mut self,
        _: &MovePageUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Previous,
            Motion::PageStep(row_count),
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_move_page_down(
        &mut self,
        _: &MovePageDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Next,
            Motion::PageStep(row_count),
            false,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_left(
        &mut self,
        _: &SelectLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Grapheme,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_right(
        &mut self,
        _: &SelectRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Grapheme,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_up(
        &mut self,
        _: &SelectUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            Motion::LineStep,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_down(
        &mut self,
        _: &SelectDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(MovementDirection::Next, Motion::LineStep, true, window, cx);
    }

    pub(crate) fn handle_select_to_previous_word(
        &mut self,
        _: &SelectToPreviousWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Word,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_to_next_word(
        &mut self,
        _: &SelectToNextWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Word,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_to_beginning_of_line(
        &mut self,
        _: &SelectToBeginningOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::LineEdge,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_to_end_of_line(
        &mut self,
        _: &SelectToEndOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::LineEdge,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_to_beginning(
        &mut self,
        _: &SelectToBeginning,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            Motion::DocumentEdge,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_to_end(
        &mut self,
        _: &SelectToEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            Motion::DocumentEdge,
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_page_up(
        &mut self,
        _: &SelectPageUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Previous,
            Motion::PageStep(row_count),
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_page_down(
        &mut self,
        _: &SelectPageDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Next,
            Motion::PageStep(row_count),
            true,
            window,
            cx,
        );
    }

    pub(crate) fn handle_select_all(
        &mut self,
        _: &SelectAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = self.display_snapshot(cx).buffer_snapshot().len_bytes();
        self.change_selections(
            SelectionSet::new(vec![Selection::new(MultiBufferOffset::ZERO, end)]),
            cx,
        );
    }

    pub(crate) fn handle_select_larger_syntax_node(
        &mut self,
        _: &SelectLargerSyntaxNode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.resolved_selections(cx);
        let expanded = current
            .as_slice()
            .iter()
            .map(|selection| {
                let range = selection.start().get()..selection.end().get();
                self.display_snapshot(cx)
                    .ancestor_range(range)
                    .map(|range| {
                        Selection::new(
                            MultiBufferOffset::new(range.start),
                            MultiBufferOffset::new(range.end),
                        )
                    })
                    .unwrap_or(*selection)
            })
            .collect();
        let expanded = SelectionSet::new_with_primary(expanded, current.primary_index());
        if expanded == current {
            return;
        }
        self.structured_selection_history
            .push(self.anchored_selections());
        self.apply_selection_change(expanded, cx);
    }

    pub(crate) fn handle_select_smaller_syntax_node(
        &mut self,
        _: &SelectSmallerSyntaxNode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = self.structured_selection_history.pop() else {
            return;
        };
        self.restore_anchored_selections(previous, cx);
    }

    /// 按统一优先级收口当前活跃的浮层或内联交互态（右键菜单 → 标注拖拽 → 标注草稿）。
    fn dismiss_active_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.context_menu.is_open() {
            self.context_menu.dismiss(window, cx);
            return true;
        }
        if self.annotation_drag().is_some() {
            self.cancel_annotation_drag(cx);
            return true;
        }
        if self.has_annotation_draft() {
            self.finish_annotation(false, window, cx);
            return true;
        }
        false
    }

    pub(crate) fn handle_cancel(
        &mut self,
        _: &Cancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dismiss_active_overlay(window, cx) {
            return;
        }
        let current = self.resolved_selections(cx);
        let primary = current.primary();
        if current.len() > 1 || !primary.is_caret() {
            self.change_selections(
                SelectionSet::new(vec![
                    Selection::caret(primary.head()).with_bias(primary.bias()),
                ]),
                cx,
            );
            return;
        }
        cx.propagate();
    }
}
