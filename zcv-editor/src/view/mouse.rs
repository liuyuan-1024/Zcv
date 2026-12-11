//! 编辑器鼠标点击、拖拽选择与边缘自动滚动会话。

use zcv_ui::AUTOSCROLL_INTERVAL;

use super::*;

/// 鼠标手势的选区粒度。
///
/// Word/Line 携带手势起点时的锚定范围：拖拽扩展与 Shift+点击按粒度扩展时，选区以该范围的两端为基准做整词/整行吸附。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MouseSelectMode {
    Character,
    Word(Range<MultiBufferAnchor>),
    Line(Range<MultiBufferAnchor>),
    All,
}

/// 拖拽中的选区状态：固定锚点 + 点击时的粒度。
#[derive(Debug, Clone)]
pub(super) struct PendingSelection {
    /// 本次手势当前展示的锚定选区；松开时才提交到已确定选区。
    pub(super) selection: SelectionSet<MultiBufferAnchor>,
    /// 按下点源锚点，字符粒度拖拽的固定端。
    anchor: MultiBufferAnchor,
    /// 点击时的粒度与锚定范围。
    mode: MouseSelectMode,
}

impl Editor {
    pub(crate) fn select_line(&mut self, line: Line, extend: bool, cx: &mut Context<Self>) {
        let snapshot = self.render_snapshot(cx);
        let Ok(start) = snapshot.line_start_byte(line) else {
            return;
        };
        let end = snapshot
            .line_start_byte(Line::new(line.get() + 1))
            .unwrap_or_else(|_| snapshot.len_bytes());
        let selection = if extend {
            let current = *self.resolved_selections(cx).primary();
            if end <= current.start() {
                Selection::new(current.end(), start)
            } else if start >= current.end() {
                Selection::new(current.start(), end)
            } else {
                current
            }
        } else {
            Selection::new(start, end)
        };
        self.composition = None;
        self.set_selections(SelectionSet::new(vec![selection]), cx);
        self.request_autoscroll(cx);
    }

    /// 右键点击正文区时准备选区：命中已有非空选区内部则保留，否则将光标定位到点击处。
    pub(crate) fn prepare_selection_for_context_menu(
        &mut self,
        display_point: DisplayPoint,
        cx: &mut Context<Self>,
    ) {
        let Ok(offset) = self
            .display_snapshot(cx)
            .display_point_to_offset_with_bias(display_point, DisplayBias::Left)
        else {
            return;
        };
        let inside_existing_selection = self.resolved_selections(cx).as_slice().iter().any(|s| {
            !s.is_caret() && {
                let range = s.range();
                range.start() <= offset && offset <= range.end()
            }
        });
        if !inside_existing_selection {
            self.begin_selection(display_point, 1, false, cx);
        }
    }

    /// 按锚点方向解析鼠标命中的显示点：越过锚点向右拖时折叠占位符吸附右端，向左拖时吸附左端。
    fn resolve_display_point_from_anchor(
        &self,
        display_point: DisplayPoint,
        anchor: MultiBufferOffset,
        cx: &App,
    ) -> Option<(MultiBufferOffset, DisplayBias)> {
        let display = self.display_snapshot(cx);
        let left_offset = display
            .display_point_to_offset_with_bias(display_point, DisplayBias::Left)
            .ok()?;
        let fold_bias = if left_offset >= anchor {
            DisplayBias::Right
        } else {
            DisplayBias::Left
        };
        display.resolve_display_point(display_point, fold_bias).ok()
    }

    /// 鼠标左键按下：按点击次数开始选区手势，并记录拖拽起点。
    ///
    /// 单击定位光标、双击选中词、三击选中整行、四击及以上全选；
    /// `extend`（Shift 按下）时按上次手势粒度扩展选区。
    pub(crate) fn begin_selection(
        &mut self,
        display_point: DisplayPoint,
        click_count: usize,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        self.structured_selection_history.clear();
        self.drag_autoscroll.clear();
        self.drag_autoscroll_task = None;
        self.pending_drag_hit_test = None;
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let (offset, visual_bias) = if extend {
            let anchor = self.resolved_selections(cx).primary().tail();
            let Some(resolved) = self.resolve_display_point_from_anchor(display_point, anchor, cx)
            else {
                return;
            };
            resolved
        } else {
            let Ok(resolved) = self
                .display_snapshot(cx)
                .resolve_display_point(display_point, DisplayBias::Left)
            else {
                return;
            };
            resolved
        };
        let Ok(char_offset) = snapshot.byte_to_char(offset) else {
            return;
        };
        self.active_file_block = None;
        // Shift 按下时按上次手势粒度提升点击次数：双击后 Shift+点按词扩展，三击后按行扩展。
        let click_count = if extend {
            click_count.max(match self.mouse_select_mode {
                MouseSelectMode::Character => 1,
                MouseSelectMode::Word(_) => 2,
                MouseSelectMode::Line(_) => 3,
                MouseSelectMode::All => 4,
            })
        } else {
            click_count
        };

        // 本次点击粒度对应的候选范围；锚定后跨编辑仍按当前快照解析。
        let (start, end, mode) = match click_count {
            1 => (offset, offset, MouseSelectMode::Character),
            2 => {
                let Ok((word_start, word_end)) = snapshot.surrounding_word(char_offset) else {
                    return;
                };
                let Ok(word_start) = snapshot.char_to_byte(word_start) else {
                    return;
                };
                let Ok(word_end) = snapshot.char_to_byte(word_end) else {
                    return;
                };
                (
                    word_start,
                    word_end,
                    MouseSelectMode::Word(
                        snapshot.anchor_at(word_start, Affinity::Before)
                            ..snapshot.anchor_at(word_end, Affinity::After),
                    ),
                )
            }
            3 => {
                let Ok(line) = snapshot.byte_to_line(offset) else {
                    return;
                };
                let Ok(line_start) = snapshot.line_start_byte(line) else {
                    return;
                };
                let line_end = snapshot
                    .line_start_byte(Line::new(line.get() + 1))
                    .unwrap_or(snapshot.len_bytes());
                (
                    line_start,
                    line_end,
                    MouseSelectMode::Line(
                        snapshot.anchor_at(line_start, Affinity::Before)
                            ..snapshot.anchor_at(line_end, Affinity::After),
                    ),
                )
            }
            _ => (
                MultiBufferOffset::ZERO,
                snapshot.len_bytes(),
                MouseSelectMode::All,
            ),
        };

        // 只有字符粒度单击/扩展直接落到点击的视觉位置，才保留软换行侧向。
        let selection_bias = if matches!(mode, MouseSelectMode::Character) {
            visual_bias
        } else {
            DisplayBias::Right
        };
        // Shift+点击：以上次选区锚点为固定端，按点击位置向两侧扩展；点击范围覆盖锚点时整段纳入。
        let selection = if extend {
            let tail = self.resolved_selections(cx).primary().tail();
            let mut start = start;
            let mut end = end;
            let mut reversed = false;
            if start > tail {
                start = tail;
            }
            if end < tail {
                end = tail;
                reversed = true;
            }
            Selection::new(
                if reversed { end } else { start },
                if reversed { start } else { end },
            )
            .with_bias(selection_bias)
        } else {
            self.mouse_select_mode = mode.clone();
            Selection::new(start, end).with_bias(selection_bias)
        };

        self.composition = None;
        self.pending_selection = Some(PendingSelection {
            selection: SelectionSet::new(vec![selection]).anchored(&snapshot),
            anchor: snapshot.anchor_at(offset, Affinity::After),
            mode,
        });
        self.invalidate_autoclose_regions(cx);
        self.selections_did_change(cx);
        self.request_autoscroll(cx);
        self.input_layout = None;
    }

    /// 鼠标拖动：按按下时的粒度把选区活动端更新到当前位置。
    ///
    /// 词/行粒度下按整词/整行边界吸附，避免半词截断。
    pub(crate) fn update_selection(&mut self, display_point: DisplayPoint, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_selection.clone() else {
            return;
        };
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        // 拖动手势必须停留在其原始可见源片段中；
        // 结构重建移除该片段时结束本次更新。
        let Some(pending_anchor) = snapshot
            .projected_anchor_offset(&pending.anchor)
            .ok()
            .flatten()
        else {
            return;
        };
        let resolve_original = |range: &Range<MultiBufferAnchor>| {
            Some((
                snapshot
                    .projected_anchor_offset(&range.start)
                    .ok()
                    .flatten()?,
                snapshot
                    .projected_anchor_offset(&range.end)
                    .ok()
                    .flatten()?,
            ))
        };
        let Some((offset, visual_bias)) =
            self.resolve_display_point_from_anchor(display_point, pending_anchor, cx)
        else {
            return;
        };
        let Ok(char_offset) = snapshot.byte_to_char(offset) else {
            return;
        };
        let selection_bias = if matches!(pending.mode, MouseSelectMode::Character) {
            visual_bias
        } else {
            DisplayBias::Right
        };
        let (head, tail) = match pending.mode {
            MouseSelectMode::Character => (offset, pending_anchor),
            MouseSelectMode::Word(original_range) => {
                let Some((original_start, original_end)) = resolve_original(&original_range) else {
                    // 原词锚点版本已被替换：退回按当前偏移落点。
                    return;
                };
                // 光标仍在词内（或落在原词范围内）时按整词边界吸附，head 取点击侧的词端。
                let inside = snapshot.is_inside_word(char_offset).unwrap_or(false)
                    || (original_start..original_end).contains(&offset);
                let head = if inside {
                    let Ok((word_start, word_end)) = snapshot.surrounding_word(char_offset) else {
                        return;
                    };
                    let Ok(word_start) = snapshot.char_to_byte(word_start) else {
                        return;
                    };
                    let Ok(word_end) = snapshot.char_to_byte(word_end) else {
                        return;
                    };
                    if word_start < original_start {
                        word_start
                    } else {
                        word_end
                    }
                } else {
                    offset
                };
                // 活动端在原词左侧时锚定原词右端，否则锚定左端。
                if head <= original_start {
                    (head, original_end)
                } else {
                    (head, original_start)
                }
            }
            MouseSelectMode::Line(original_range) => {
                let Some((original_start, original_end)) = resolve_original(&original_range) else {
                    // 原行锚点版本已被替换：退回按当前偏移落点。
                    return;
                };
                // 行粒度：head 所在整行纳入（含行尾换行符）。
                let Ok(line) = snapshot.byte_to_line(offset) else {
                    return;
                };
                let Ok(line_start) = snapshot.line_start_byte(line) else {
                    return;
                };
                let next_line_start = snapshot
                    .line_start_byte(Line::new(line.get() + 1))
                    .unwrap_or(snapshot.len_bytes());
                let head = if line_start < original_start {
                    line_start
                } else {
                    next_line_start
                };
                if head <= original_start {
                    (head, original_end)
                } else {
                    (head, original_start)
                }
            }
            MouseSelectMode::All => return,
        };
        self.composition = None;
        self.pending_selection
            .as_mut()
            .expect("拖拽选区必须存在进行中的手势")
            .selection =
            SelectionSet::new(vec![Selection::new(tail, head).with_bias(selection_bias)])
                .anchored(&snapshot);
        self.invalidate_autoclose_regions(cx);
        self.selections_did_change(cx);
        self.input_layout = None;
    }

    /// 鼠标松开：把临时选区提交到已确定集合。
    pub(crate) fn end_selection(&mut self) {
        self.drag_autoscroll.clear();
        self.drag_autoscroll_task = None;
        self.pending_drag_hit_test = None;
        if let Some(pending) = self.pending_selection.take() {
            self.selections = pending.selection;
        }
    }

    /// 编辑器自身是否正在拖拽选区手势（拖拽滚动的生效守卫：`dragging` 事件是窗口级的，其他面板（如终端）拖拽时编辑器不应滚动）。
    pub(crate) fn has_pending_selection(&self) -> bool {
        self.pending_selection.is_some()
    }

    /// 记录拖拽自动滚动的越界意图；实际滚动由 16ms 定时器消费，与拖动事件频率解耦。
    pub(crate) fn set_drag_autoscroll(
        &mut self,
        position: Point<Pixels>,
        text_bounds: Bounds<Pixels>,
        line_height: Pixels,
    ) {
        self.drag_autoscroll
            .update(position, text_bounds, line_height);
        if self.pending_drag_hit_test.is_some() {
            self.pending_drag_hit_test = Some(position);
        }
    }

    /// 指针是否已越出正文视口、需要继续自动滚动。
    pub(crate) fn drag_autoscroll_active(&self) -> bool {
        self.drag_autoscroll.is_active()
    }

    /// 调度下一次自动滚动 tick；已有 tick 在途时不重复调度。
    pub(crate) fn schedule_drag_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.drag_autoscroll_task.is_some() || !self.drag_autoscroll.is_active() {
            return;
        }
        self.drag_autoscroll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
            let _ = this.update(cx, |this, cx| {
                this.drag_autoscroll_task = None;
                this.drag_autoscroll_tick(cx);
            });
        }));
    }

    fn drag_autoscroll_tick(&mut self, cx: &mut Context<Self>) {
        if !self.has_pending_selection() {
            self.drag_autoscroll.clear();
            return;
        }
        let delta = self.drag_autoscroll.delta();
        if delta == point(Pixels::ZERO, Pixels::ZERO) {
            return;
        }
        if !self.scroll_by(delta, cx) {
            // 已到内容边界：停止自动滚动，避免定时器空转。
            self.drag_autoscroll.clear();
            return;
        }
        self.pending_drag_hit_test = Some(self.drag_autoscroll.position());
        self.schedule_drag_autoscroll(cx);
    }

    /// 新布局生成后解析自动滚动留下的指针位置，再更新唯一的选区状态。
    pub(crate) fn resolve_pending_drag_hit_test(
        &mut self,
        layout: &EditorInputLayout,
        cx: &mut Context<Self>,
    ) {
        let Some(position) = self.pending_drag_hit_test.take() else {
            return;
        };
        if self.has_pending_selection()
            && let Some(point) = layout.display_point_for_position(position)
        {
            self.update_selection(point, cx);
        }
    }
}
