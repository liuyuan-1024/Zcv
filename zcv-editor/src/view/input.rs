//! 文本输入：IME 组合会话、输入事务与 utf16 坐标换算。
//!
//! 输入法组合的 marked text 从第一次 preedit 起就走普通文本事务（与键盘输入同管线），组合区域只在语法样式之上叠加下划线；
//! 这里只维护组合会话身份与候选框定位数据。

use std::{ops::Range, sync::Arc};

use gpui::{
    App, Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, px, size,
};
use zcv_language::InputScope;
use zcv_multi_buffer::{
    MultiBufferAnchor, MultiBufferOffset, MultiBufferRange, MultiBufferSnapshot,
};
use zcv_text::{Affinity, TransactionId, Utf16Offset};

use super::*;
use crate::{
    element::EditorInputLayout,
    selection::{Selection, SelectionSet, apply_edits, replace_selections},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditorComposition {
    /// 标记范围以组合锚点保存：外部源编辑后按当前快照重新解析，不长期持有裸偏移。
    pub(super) ranges: Arc<[Range<MultiBufferAnchor>]>,
    pub(super) primary_index: usize,
    pub(super) history_transaction_id: Option<TransactionId>,
}

/// 自动补全的闭合符标记。
///
/// 零宽 `Range<MultiBufferAnchor>` 锚在自动插入的闭合符起点：
/// 向配对内输入文本时末端锚跟随闭合符右移，输入闭合符且光标紧贴末端时跳过，退格时光标贴着起点时删除整对。
#[derive(Debug, Clone)]
pub(crate) struct AutocloseRegion {
    pub(crate) range: Range<MultiBufferAnchor>,
    pub(crate) pair: AutoClosePair,
}

/// 输入行为编辑后落点的计算方式（以编辑前坐标为基准，编辑后在闭包内经 PositionMap 换算）。
enum AfterAction {
    /// 普通插入：光标落在插入文本末尾（替换非空选区时在替换文本末尾）。
    Insert { was_caret: bool },
    /// 自动补全：光标落在 open 之后、自动补全的 close 之前
    /// （map_old_position 在同点插入处返回插入文本之后，需回退 close 长度）。
    BetweenPair { close_len: usize },
    /// 跳过闭合符：不产生编辑，光标越过闭合符（落点 = 区域末端 + 闭合符长度）。
    SkipPast {
        end: MultiBufferOffset,
        close_len: usize,
    },
    /// 包裹选区：编辑后选区覆盖包裹后的文本（端点映射后回退 close 长度，不吸收闭合符）。
    Mapped { close_len: usize },
}

impl Editor {
    /// 保存本帧输入布局，供输入法命中测试和编辑器内嵌输入使用。
    pub(crate) fn set_input_layout(&mut self, layout: EditorInputLayout) {
        self.input_layout = Some(layout);
    }

    fn selection_for_utf16_range(&self, range: Range<usize>, cx: &App) -> Option<SelectionSet> {
        let display_snapshot = self.display_snapshot(cx);
        let snapshot = display_snapshot.buffer_snapshot();
        let start = snapshot
            .utf16_cu_to_byte(Utf16Offset::new(range.start))
            .ok()?;
        let end = snapshot
            .utf16_cu_to_byte(Utf16Offset::new(range.end))
            .ok()?;
        Some(SelectionSet::new(vec![Selection::new(start, end)]))
    }

    pub(super) fn replace_text(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        self.replace_text_with_grouping(range_utf16, text, true, cx);
    }

    pub(super) fn replace_pasted_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.break_undo_group();
        self.replace_text_with_grouping(None, text, false, cx);
        self.break_undo_group();
    }

    fn replace_text_with_grouping(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        allow_grouping: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only(cx) {
            return;
        }
        self.pending_jsx_autoclose = None;
        let before_selections = self.resolved_selections(cx);
        let composition = self.composition.take();
        let group_attempt = (allow_grouping
            && range_utf16.is_none()
            && composition.is_none()
            && !text.is_empty()
            && text.chars().all(|character| !character.is_control()))
        .then(|| self.begin_undo_group(UndoGroupKind::TextInput, cx));
        if group_attempt.is_none() {
            self.break_undo_group();
        }
        let merge_with_previous = group_attempt.is_some_and(|attempt| attempt.merge_with_previous);
        // 自动闭合行为只作用于普通输入（IME 组合会话与指定替换范围不进入），并支持配置中的多字符起始配对。
        if range_utf16.is_none()
            && composition.is_none()
            && self.try_auto_pair_input(text, &before_selections, cx)
        {
            self.break_undo_group();
            return;
        }
        // JSX/TSX 标签自动闭合是独立的语法结构输入，不进入通用括号配对规则。
        if range_utf16.is_none()
            && composition.is_none()
            && self.try_jsx_tag_autoclose(text, &before_selections, cx)
        {
            self.break_undo_group();
            return;
        }
        let Some((targets, text, metadata)) = self.commit_input_edit(
            composition.clone(),
            range_utf16,
            text,
            "输入文本",
            merge_with_previous,
            cx,
        ) else {
            self.break_undo_group();
            return;
        };
        // 编辑统一入口负责提交与选区落位；失败时恢复组合会话（选区已由入口恢复）。
        let outcome = self.change_with_after(before_selections, metadata.clone(), cx, |buffer| {
            replace_selections(buffer, &targets, &text)
        });
        if outcome.is_ok() {
            if let Some(attempt) = group_attempt {
                self.finish_undo_group(attempt, cx);
            }
        } else {
            self.composition = composition;
            self.break_undo_group();
        }
    }

    /// 输入编辑目标与元数据计算（普通输入与输入法组合共用）：替换目标、单行换行清洗与合并策略。
    ///
    /// `composition` 已在调用方 take；替换目标计算失败时原样恢复组合会话并返回 None。
    /// 文本编辑本身由调用方经 `Editor::change_with_after` 提交。
    fn commit_input_edit(
        &mut self,
        composition: Option<EditorComposition>,
        range_utf16: Option<Range<usize>>,
        text: &str,
        description: &'static str,
        merge_with_previous: bool,
        cx: &mut Context<Self>,
    ) -> Option<(SelectionSet, String, TransactionMetadata)> {
        let targets = match self.replacement_targets(composition.as_ref(), range_utf16, cx) {
            Some(targets) => targets,
            None => {
                self.composition = composition;
                return None;
            }
        };
        let text = if self.mode == EditorMode::SingleLine {
            text.replace(['\r', '\n'], "")
        } else {
            text.to_owned()
        };
        let merge_with_composition = composition
            .as_ref()
            .and_then(|composition| composition.history_transaction_id)
            .is_some_and(|transaction_id| self.is_current_history_transaction(transaction_id, cx));
        Some((
            targets,
            text,
            input_metadata(description, merge_with_composition || merge_with_previous),
        ))
    }

    fn replacement_targets(
        &self,
        composition: Option<&EditorComposition>,
        range_utf16: Option<Range<usize>>,
        cx: &App,
    ) -> Option<SelectionSet> {
        if let Some(composition) = composition {
            let display_snapshot = self.display_snapshot(cx);
            let snapshot = display_snapshot.buffer_snapshot();
            let ranges = composition
                .ranges
                .iter()
                .map(|range| {
                    let start = snapshot.projected_anchor_offset(&range.start).ok()??;
                    let end = snapshot.projected_anchor_offset(&range.end).ok()??;
                    let range = MultiBufferRange::new(start, end).ok()?;
                    range_utf16.clone().map_or(Some(range), |relative_range| {
                        self.relative_utf16_range(range, relative_range, cx)
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            return Some(SelectionSet::new_with_primary(
                ranges
                    .into_iter()
                    .map(|range| Selection::new(range.start(), range.end()))
                    .collect(),
                composition.primary_index,
            ));
        }
        if let Some(range) = range_utf16 {
            return self.selection_for_utf16_range(range, cx);
        }
        Some(self.resolved_selections(cx))
    }

    fn relative_utf16_range(
        &self,
        containing_range: MultiBufferRange,
        relative_range: Range<usize>,
        cx: &App,
    ) -> Option<MultiBufferRange> {
        let display_snapshot = self.display_snapshot(cx);
        let snapshot = display_snapshot.buffer_snapshot();
        let text = snapshot.text_for_range(containing_range).ok()?;
        let utf16_len = utf16_len(&text);
        let start = byte_for_utf16_offset(&text, relative_range.start.min(utf16_len))?;
        let end = byte_for_utf16_offset(&text, relative_range.end.min(utf16_len))?;
        MultiBufferRange::new(
            MultiBufferOffset::new(containing_range.start().get() + start),
            MultiBufferOffset::new(containing_range.start().get() + end),
        )
        .ok()
    }

    fn is_current_history_transaction(&self, transaction_id: TransactionId, cx: &App) -> bool {
        self.multi_buffer.read(cx).current_history_transaction(cx) == Some(transaction_id)
    }

    /// 自动闭合行为枢纽。
    ///
    /// 逐选区决策：非空选区用配对包裹、光标贴着自动补全闭合符时跳过、键入 open 自动补 close；
    /// 任一选区命中行为时统一提交编辑并返回 true，否则返回 false 走普通插入路径。
    fn try_auto_pair_input(
        &mut self,
        text: &str,
        before: &SelectionSet,
        cx: &mut Context<Self>,
    ) -> bool {
        if text.is_empty() {
            return false;
        }
        let before = before.normalized();
        let settings = SettingsStore::get(cx);
        let auto_close_enabled = settings.use_autoclose;
        let auto_surround_enabled = settings.use_auto_surround;
        if !auto_close_enabled && !auto_surround_enabled {
            return false;
        }

        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();

        // 逐选区决策，产出目标编辑、编辑后落点与新区域（以编辑前坐标为基准）。
        let mut targets: Vec<(Selection, Arc<str>)> = Vec::new();
        let mut after_actions: Vec<AfterAction> = Vec::new();
        let mut new_regions: Vec<MultiBufferRange> = Vec::new();
        let mut new_region_pairs: Vec<AutoClosePair> = Vec::new();
        let mut consumed = false;
        for selection in before.as_slice() {
            if !selection.is_caret() {
                let scope = snapshot.input_scope_at(selection.start());
                if auto_surround_enabled
                    && let Some(pair) = scope.iter().flat_map(|scope| scope.pairs()).find(|pair| {
                        pair.surround && pair.start == text && pair.start.chars().count() == 1
                    })
                {
                    targets.push((Selection::caret(selection.start()), Arc::from(pair.start)));
                    targets.push((Selection::caret(selection.end()), Arc::from(pair.end)));
                    after_actions.push(AfterAction::Mapped {
                        close_len: pair.end.len(),
                    });
                    consumed = true;
                } else {
                    targets.push((*selection, Arc::from(text)));
                    after_actions.push(AfterAction::Insert { was_caret: false });
                }
                continue;
            }
            let scope = snapshot.input_scope_at(selection.end());
            if auto_close_enabled
                && let Some((region, close_start)) =
                    self.autoclose_region_at(selection.end(), text, &snapshot)
                && scope.is_some_and(|scope| {
                    scope.pairs().any(|pair| pair.close && *pair == region.pair)
                })
            {
                after_actions.push(AfterAction::SkipPast {
                    end: close_start,
                    close_len: region.pair.end.len(),
                });
                consumed = true;
                continue;
            }
            if auto_close_enabled
                && let Some(pair) = scope.iter().flat_map(|scope| scope.pairs()).find(|pair| {
                    pair.close
                        && pair.start.ends_with(text)
                        && preceding_pair_prefix_matches(&snapshot, selection.end(), pair, text)
                })
                && following_text_allows_autoclose(
                    &snapshot,
                    selection.end(),
                    scope.as_ref().expect("已匹配配对的作用域存在"),
                )
                && preceding_text_allows_autoclose(
                    &snapshot,
                    selection.end(),
                    pair,
                    scope.as_ref().expect("已匹配配对的作用域存在"),
                )
                && !is_closing_quote(&snapshot, selection.end(), pair)
            {
                targets.push((*selection, Arc::from(format!("{text}{}", pair.end))));
                after_actions.push(AfterAction::BetweenPair {
                    close_len: pair.end.len(),
                });
                new_regions.push(
                    MultiBufferRange::new(selection.end(), selection.end())
                        .expect("零宽区间必然合法"),
                );
                new_region_pairs.push(*pair);
                consumed = true;
                continue;
            }
            targets.push((*selection, Arc::from(text)));
            after_actions.push(AfterAction::Insert { was_caret: true });
        }
        if !consumed {
            return false;
        }

        // 统一提交：跳过场景不产生编辑，其余按目标文本插入；
        // 新区域在闭包内经 PositionMap 换算到编辑后坐标。
        let mut new_regions_after: Vec<(MultiBufferRange, AutoClosePair)> = Vec::new();
        let metadata = input_metadata("输入文本", false);
        let result = self.change_with_after(before.clone(), metadata.clone(), cx, |buffer| {
            let outcome = apply_edits(buffer, &targets)?;
            let position_map = outcome.position_map().cloned().unwrap_or_default();
            for (index, range) in new_regions.iter().enumerate() {
                // 区域锚在闭合符起点：光标经映射吸收到配对之后，回退 close 长度即闭合符起点。
                // （不能用零宽区间经 Expand 映射——同点插入会把整个配对吸进区间。）
                let mapped = position_map.map_old_position(range.start().into()).value();
                let close_start =
                    MultiBufferOffset::new(mapped.get() - new_region_pairs[index].end.len());
                new_regions_after.push((
                    MultiBufferRange::new(close_start, close_start).expect("零宽区间必然合法"),
                    new_region_pairs[index],
                ));
            }
            let after = SelectionSet::new_with_primary(
                before
                    .as_slice()
                    .iter()
                    .zip(after_actions.iter())
                    .map(|(selection, action)| match action {
                        AfterAction::Insert { was_caret } => {
                            let start = position_map
                                .map_old_position(selection.start().into())
                                .value();
                            Selection::caret(if *was_caret {
                                start.into()
                            } else {
                                MultiBufferOffset::new(start.get() + text.len())
                            })
                        }
                        AfterAction::BetweenPair { close_len } => {
                            let start = position_map
                                .map_old_position(selection.start().into())
                                .value();
                            Selection::caret(MultiBufferOffset::new(start.get() - close_len))
                        }
                        AfterAction::SkipPast { end, close_len } => {
                            let end = position_map.map_old_position((*end).into()).value();
                            Selection::caret(MultiBufferOffset::new(end.get() + close_len))
                        }
                        AfterAction::Mapped { close_len } => {
                            let start = position_map
                                .map_old_position(selection.start().into())
                                .value();
                            let end = position_map
                                .map_old_position(selection.end().into())
                                .value();
                            let end = MultiBufferOffset::new(end.get() - close_len);
                            if selection.reversed() {
                                Selection::new(end, start.into())
                            } else {
                                Selection::new(start.into(), end)
                            }
                        }
                    })
                    .collect(),
                before.primary_index(),
            );
            Ok((outcome, after))
        });
        if result.is_ok() {
            self.record_autoclose_regions(new_regions_after, cx);
        }
        true
    }

    /// 注册新产生的自动闭合区域：先清理失效区域，再按编辑后快照锚定新区。
    ///
    /// 这是自动闭合区域唯一的变更入口；纯追加会让失效区域无界累积，
    /// 每次输入都要对整段历史做线性扫描。
    fn record_autoclose_regions(
        &mut self,
        new_regions: impl IntoIterator<Item = (MultiBufferRange, AutoClosePair)>,
        cx: &App,
    ) {
        self.invalidate_autoclose_regions(cx);
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        self.autoclose_regions
            .extend(
                new_regions
                    .into_iter()
                    .map(|(range, pair)| AutocloseRegion {
                        // 区域锚在闭合符起点：起点贴插入之前、终点贴插入之后，内部新输入继续纳入范围。
                        range: snapshot.anchor_at(range.start(), Affinity::Before)
                            ..snapshot.anchor_at(range.end(), Affinity::After),
                        pair,
                    }),
            );
    }

    /// 光标处的待跳过自动闭合区域：区域末端锚与光标重合、该处文本确为配对闭合符。
    /// 嵌套配对取最内层（区域起点最大者）；区域版本滞后于当前快照（未跟踪的外部编辑）视为失效。
    fn autoclose_region_at(
        &self,
        end: MultiBufferOffset,
        typed: &str,
        snapshot: &MultiBufferSnapshot,
    ) -> Option<(AutocloseRegion, MultiBufferOffset)> {
        self.autoclose_regions
            .iter()
            .filter_map(|region| {
                let start = snapshot
                    .projected_anchor_offset(&region.range.start)
                    .ok()
                    .flatten()?;
                let end_offset = snapshot
                    .projected_anchor_offset(&region.range.end)
                    .ok()
                    .flatten()?;
                (end_offset == end
                    && region.pair.end == typed
                    && text_at(snapshot, end, region.pair.end))
                .then_some((region.clone(), start, end_offset))
            })
            .max_by_key(|(_, start, _)| *start)
            .map(|(region, _, end_offset)| (region, end_offset))
    }

    /// 自动闭合区域的失效清理：只保留锚点可解析、闭合符仍在、且仍与当前选择相交的区域。
    ///
    /// 对齐 `invalidate_autoclose_regions`：区域是随选择存在的编辑辅助状态，
    /// 存在性判据集中在这里，选择/编辑落地统一调用，避免只增不减的无界累积。
    pub(super) fn invalidate_autoclose_regions(&mut self, cx: &App) {
        if self.autoclose_regions.is_empty() {
            return;
        }
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let selections = self.resolved_selections(cx);
        self.autoclose_regions.retain(|region| {
            let (Some(start), Some(end)) = (
                snapshot
                    .projected_anchor_offset(&region.range.start)
                    .ok()
                    .flatten(),
                snapshot
                    .projected_anchor_offset(&region.range.end)
                    .ok()
                    .flatten(),
            ) else {
                return false;
            };
            // 已闭合或被删除的配对不再保留其关闭文本；不再与任何选择相交的区域同理失效。
            text_at(&snapshot, end, region.pair.end)
                && selections
                    .as_slice()
                    .iter()
                    .any(|selection| selection.start() <= end && start <= selection.end())
        });
    }

    /// 光标贴着自动补全闭合符起点时扩展选区覆盖整对，使退格一次删除整对；非空选区或未命中区域时选区不变。
    pub(super) fn select_autoclose_pair(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let before = self.resolved_selections(cx);
        let mut changed = false;
        let selections: Vec<Selection> = before
            .as_slice()
            .iter()
            .map(|selection| {
                if !selection.is_caret() {
                    return *selection;
                }
                let Some((region, open_start)) = self
                    .autoclose_regions
                    .iter()
                    .filter_map(|region| {
                        let start = snapshot
                            .projected_anchor_offset(&region.range.start)
                            .ok()
                            .flatten()?;
                        (start == selection.end()).then_some((region, start))
                    })
                    .max_by_key(|(_, start)| *start)
                else {
                    return *selection;
                };
                let Some(start) = open_start.get().checked_sub(region.pair.start.len()) else {
                    return *selection;
                };
                let start = MultiBufferOffset::new(start);
                let Some(close_start) = snapshot
                    .projected_anchor_offset(&region.range.end)
                    .ok()
                    .flatten()
                else {
                    return *selection;
                };
                let Some(end) = close_start.get().checked_add(region.pair.end.len()) else {
                    return *selection;
                };
                let end = MultiBufferOffset::new(end);
                // 校验开合文本确实位于区域两端，再扩展选区覆盖整对。
                if text_at(&snapshot, start, region.pair.start)
                    && text_at(&snapshot, close_start, region.pair.end)
                {
                    changed = true;
                    Selection::new(start, end)
                } else {
                    *selection
                }
            })
            .collect();
        if changed {
            // 自动闭合配对扩展属于普通选区变更，结束结构化选择扩展链。
            self.set_selections(
                SelectionSet::new_with_primary(selections, before.primary_index()),
                cx,
            );
        }
    }
}

fn following_text_allows_autoclose(
    snapshot: &MultiBufferSnapshot,
    offset: MultiBufferOffset,
    scope: &InputScope<'_>,
) -> bool {
    let Ok((chunk, chunk_start)) = snapshot.chunk_at_byte(offset) else {
        return true;
    };
    let Some(next) = chunk[offset.get() - chunk_start.get()..].chars().next() else {
        return true;
    };
    scope.should_autoclose_before(next)
}

fn preceding_pair_prefix_matches(
    snapshot: &MultiBufferSnapshot,
    offset: MultiBufferOffset,
    pair: &AutoClosePair,
    text: &str,
) -> bool {
    let prefix_len = pair.start.len() - text.len();
    prefix_len == 0
        || offset.get().checked_sub(prefix_len).is_some_and(|start| {
            text_at(
                snapshot,
                MultiBufferOffset::new(start),
                &pair.start[..prefix_len],
            )
        })
}

fn is_closing_quote(
    snapshot: &MultiBufferSnapshot,
    offset: MultiBufferOffset,
    pair: &AutoClosePair,
) -> bool {
    if pair.start != pair.end || pair.start.chars().count() != 1 {
        return false;
    }
    let quote = pair.start.chars().next().expect("单字符引号应存在");
    let Ok((line, _)) = snapshot.byte_to_point(offset) else {
        return false;
    };
    let Ok(start) = snapshot.line_start_byte(line) else {
        return false;
    };
    let Ok(prefix) =
        snapshot.text_for_range(MultiBufferRange::new(start, offset).expect("行前缀范围必须合法"))
    else {
        return false;
    };
    let count = prefix
        .char_indices()
        .filter(|(_, c)| *c == quote)
        .filter(|(index, _)| {
            let at = MultiBufferOffset::new(start.get() + index);
            let before_enabled = snapshot
                .input_scope_at(at)
                .is_none_or(|scope| scope.pairs().any(|candidate| candidate.start == pair.start));
            let after_disabled = snapshot
                .input_scope_at(MultiBufferOffset::new(at.get() + quote.len_utf8()))
                .is_some_and(|scope| !scope.pairs().any(|candidate| candidate.start == pair.start));
            before_enabled && !after_disabled
        })
        .count();
    count % 2 == 1
}

/// 自动闭合的前置检查：引号类配对（start == end）前是词字符时不自动闭合，避免在单词末尾输入引号时被当成新的开启引号。
fn preceding_text_allows_autoclose(
    snapshot: &MultiBufferSnapshot,
    offset: MultiBufferOffset,
    pair: &AutoClosePair,
    scope: &InputScope<'_>,
) -> bool {
    if pair.start != pair.end {
        return true;
    }
    let Ok((line, column)) = snapshot.byte_to_point(offset) else {
        return true;
    };
    if column == 0 {
        return true;
    }
    let Ok(line_start) = snapshot.line_start_byte(line) else {
        return true;
    };
    let line_end = match if line.get() + 1 < snapshot.line_count() {
        snapshot.line_start_byte(zcv_text::Line::new(line.get() + 1))
    } else {
        Ok(snapshot.len_bytes())
    } {
        Ok(end) => end,
        Err(_) => return true,
    };
    let Ok(line_text) = snapshot
        .text_for_range(MultiBufferRange::new(line_start, line_end).expect("行范围必须合法"))
    else {
        return true;
    };
    let prefix = &line_text[..column.min(line_text.len())];
    !prefix
        .chars()
        .next_back()
        .is_some_and(|character| scope.is_word_character(character))
}

/// `offset` 处是否为指定文本（越界或文本不符返回 false）。
fn text_at(snapshot: &MultiBufferSnapshot, offset: MultiBufferOffset, text: &str) -> bool {
    offset.checked_add(text.len()).is_some_and(|end| {
        snapshot
            .text_for_range(MultiBufferRange::new(offset, end).expect("文本范围必须合法"))
            .is_ok_and(|slice| slice == text)
    })
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let presentation = self.presentation(cx);
        actual_range.replace(range_utf16.clone());
        presentation.text_for_utf16_range(range_utf16)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let display_snapshot = self.display_snapshot(cx);
        let snapshot = display_snapshot.buffer_snapshot();
        let selection = *self.resolved_selections(cx).primary();
        Some(UTF16Selection {
            range: snapshot.byte_to_utf16_cu(selection.start()).ok()?.get()
                ..snapshot.byte_to_utf16_cu(selection.end()).ok()?.get(),
            reversed: selection.reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.presentation(cx).marked_utf16_range()
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // 组合过程本身已经通过真实事务发布编辑事件，这里只清组合会话，不另造事件出口。
        self.composition = None;
        self.break_undo_group();
        self.input_layout = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_text(range_utf16, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.break_undo_group();
        let previous_composition = self.composition.take();
        let before_selections = self.resolved_selections(cx);
        let Some((targets, text, metadata)) = self.commit_input_edit(
            previous_composition.clone(),
            range_utf16,
            new_text,
            "输入法组合",
            false,
            cx,
        ) else {
            return;
        };
        let previous_history_transaction = previous_composition
            .as_ref()
            .and_then(|composition| composition.history_transaction_id);
        let outcome =
            self.change_with_after(before_selections.clone(), metadata.clone(), cx, |buffer| {
                replace_selections(buffer, &targets, &text)
            });
        // 会话提交后组合历史的当前条目即本次编辑的归属节点（合并进前节点时指向前节点），用它作为组合会话的事务身份：连续候选更新据此合并进同一撤销步。
        // 不能用编辑 outcome 的 history_transaction_id——会话 id 在合并进前节点后不指向任何历史节点，后续合并判断会失败。
        let history_transaction_id = self
            .multi_buffer
            .read(cx)
            .current_history_transaction(cx)
            .or(previous_history_transaction);
        if outcome.is_err() {
            self.composition = previous_composition;
            return;
        }
        if text.is_empty() {
            self.composition = None;
            return;
        }

        let inserted_selections = self.resolved_selections(cx);
        let marked_offsets = inserted_selections
            .as_slice()
            .iter()
            .map(|selection| {
                let end = selection.head();
                let start = MultiBufferOffset::new(end.get().saturating_sub(text.len()));
                MultiBufferRange::new(start, end)
                    .expect("替换后的选区必须能够还原出 marked text 范围")
            })
            .collect::<Vec<_>>();
        // 组合范围保存源锚点：起点吸附 Before、终点吸附 After 以吸收后续候选文本。
        let marked_ranges = {
            let display_snapshot = self.display_snapshot(cx);
            let snapshot = display_snapshot.buffer_snapshot();
            marked_offsets
                .iter()
                .map(|range| {
                    snapshot.anchor_at(range.start(), Affinity::Before)
                        ..snapshot.anchor_at(range.end(), Affinity::After)
                })
                .collect::<Vec<_>>()
        };
        let text_utf16_len = utf16_len(&text);
        let selected_range_utf16 =
            new_selected_range_utf16.unwrap_or(text_utf16_len..text_utf16_len);
        let selected_start =
            byte_for_utf16_offset(&text, selected_range_utf16.start.min(text_utf16_len))
                .unwrap_or(text.len());
        let selected_end =
            byte_for_utf16_offset(&text, selected_range_utf16.end.min(text_utf16_len))
                .unwrap_or(text.len());
        self.apply_selection_change(
            SelectionSet::new_with_primary(
                marked_offsets
                    .iter()
                    .map(|marked_range| {
                        Selection::new(
                            MultiBufferOffset::new(marked_range.start().get() + selected_start),
                            MultiBufferOffset::new(marked_range.start().get() + selected_end),
                        )
                    })
                    .collect(),
                inserted_selections.primary_index(),
            ),
            cx,
        );
        let redo_selections = self.anchored_selections();
        let resolved = self.resolved_selections(cx);
        let snapshot = self.text_snapshot(cx);
        if let Some(transaction_id) = history_transaction_id
            && let Some(transaction) = self.selection_history.transaction_mut(transaction_id)
        {
            // IME 组合期间同一事务的 redo 选区随候选更新推进（源锚点）。
            transaction.set_redo(redo_selections);
            transaction.set_redo_source_points(&resolved, &snapshot);
        }
        self.composition = Some(EditorComposition {
            ranges: marked_ranges.into(),
            primary_index: inserted_selections.primary_index(),
            history_transaction_id,
        });
        self.request_autoscroll(cx);
        self.input_layout = None;
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.pixel_position_of_newest_cursor?;
        let bounds = self.last_bounds?;
        Some(Bounds::new(
            point(bounds.origin.x + cursor.x, bounds.origin.y + cursor.y),
            size(px(2.), self.last_line_height?),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.input_layout.as_ref()?.utf16_index_for_point(point)
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn byte_for_utf16_offset(text: &str, target: usize) -> Option<usize> {
    let mut utf16_offset = 0;
    for (byte_offset, character) in text.char_indices() {
        if utf16_offset == target {
            return Some(byte_offset);
        }
        utf16_offset += character.len_utf16();
        if utf16_offset > target {
            return None;
        }
    }
    (utf16_offset == target).then_some(text.len())
}

/// 输入文本的合并元数据。
pub(super) fn input_metadata(
    description: &'static str,
    merge_with_previous: bool,
) -> TransactionMetadata {
    let metadata =
        TransactionMetadata::new(TransactionSource::Programmatic).with_description(description);
    if merge_with_previous {
        metadata.with_merge_policy(TransactionMergePolicy::MergeWithPrevious)
    } else {
        metadata
    }
}
