//! JSX/TSX 标签自动闭合输入与异步解析等待生命周期。
//!
//! 输入 `>` 后先通过统一编辑管线提交该字符并结束当前事务，
//! 再按提交后的同版本语法树决定：
//! - 解析已落地：立即以 `MergeWithPrevious` 插入闭合标签，保持一次撤销；
//! - 解析尚未落地：登记 `PendingJsxTagAutoclose`，在 `MultiBufferEvent::Reparsed`
//!   到达且版本、拓扑、事务与锚定选区全部校验通过后，以同一合并事务策略插入闭合标签。

use std::sync::Arc;

use gpui::Context;
use zcv_language::JsxTagCloseQuery;
use zcv_multi_buffer::{MultiBufferAnchor, MultiBufferOffset};
use zcv_text::{BufferVersion, Edit, TransactionId};

use super::{Editor, input::input_metadata};
use crate::selection::{Selection, SelectionSet, apply_edits};

#[derive(Clone, Debug)]
pub(super) struct PendingJsxTagAutoclose {
    transaction_id: TransactionId,
    buffer_version: BufferVersion,
    topology_version: u64,
    anchored_selections: SelectionSet<MultiBufferAnchor>,
}

impl Editor {
    /// 输入 `>` 时提交字符，并在语法解析就绪后（同步或异步）以同一撤销步骤补全闭合标签。
    ///
    /// 只在当前语法层声明了 JSX 标签结构时接管 `>`；其他语言的 `>` 继续走普通输入路径。
    pub(super) fn try_jsx_tag_autoclose(
        &mut self,
        text: &str,
        before: &SelectionSet,
        cx: &mut Context<Self>,
    ) -> bool {
        if text != ">" {
            return false;
        }
        let has_jsx_structure = {
            let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
            before.as_slice().iter().any(|selection| {
                snapshot
                    .input_scope_at(selection.head())
                    .is_some_and(|scope| scope.jsx_tag_auto_close().is_some())
            })
        };
        if !has_jsx_structure {
            return false;
        }

        self.pending_jsx_autoclose = None;
        let targets: Vec<(Selection, Arc<str>)> = before
            .as_slice()
            .iter()
            .map(|selection| (*selection, Arc::<str>::from(text)))
            .collect();
        if self
            .change_with_after(
                before.clone(),
                input_metadata("输入文本", false),
                cx,
                |plan| {
                    let outcome = apply_edits(plan, &targets)?;
                    let position_map = outcome.position_map().cloned().unwrap_or_default();
                    let carets = before
                        .as_slice()
                        .iter()
                        .map(|selection| {
                            let start = position_map
                                .map_old_position(selection.start().into())
                                .value();
                            Selection::caret(if selection.is_caret() {
                                start.into()
                            } else {
                                MultiBufferOffset::new(start.get() + text.len())
                            })
                        })
                        .collect();
                    Ok((
                        outcome,
                        SelectionSet::new_with_primary(carets, before.primary_index()),
                    ))
                },
            )
            .is_err()
        {
            return true;
        }
        self.break_undo_group();

        let Some(transaction_id) = self.multi_buffer.read(cx).current_history_transaction(cx)
        else {
            return true;
        };
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        self.pending_jsx_autoclose = Some(PendingJsxTagAutoclose {
            transaction_id,
            buffer_version: snapshot.version(),
            topology_version: snapshot.topology_version(),
            anchored_selections: self.anchored_selections(),
        });
        self.try_complete_pending_jsx_autoclose(cx);
        true
    }

    /// 收到语法重解析通知后尝试完成待处理的 JSX/TSX 标签自动闭合。
    pub(super) fn poll_pending_jsx_autoclose(&mut self, cx: &mut Context<Self>) {
        if self.pending_jsx_autoclose.is_some() {
            self.advance_snapshots(cx);
            self.try_complete_pending_jsx_autoclose(cx);
        }
    }

    fn try_complete_pending_jsx_autoclose(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_jsx_autoclose.take() else {
            return;
        };
        if self.is_read_only(cx) || self.composition.is_some() {
            return;
        }
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        if snapshot.version() != pending.buffer_version
            || snapshot.topology_version() != pending.topology_version
        {
            return;
        }
        if self.multi_buffer.read(cx).current_history_transaction(cx)
            != Some(pending.transaction_id)
        {
            return;
        }
        if self.anchored_selections() != pending.anchored_selections {
            return;
        }

        let current_selections = self.resolved_selections(cx);
        let mut edits = Vec::new();
        for selection in current_selections.as_slice() {
            match snapshot.jsx_tag_close_at(selection.head()) {
                JsxTagCloseQuery::PendingParse => {
                    self.pending_jsx_autoclose = Some(pending);
                    return;
                }
                JsxTagCloseQuery::NotNeeded => {}
                JsxTagCloseQuery::Close(close_text) => {
                    edits.push(
                        Edit::insert(selection.head().into(), close_text)
                            .expect("零宽插入位置必然满足范围约束"),
                    );
                }
            }
        }
        if edits.is_empty() {
            return;
        }
        edits.sort_unstable_by_key(|edit| edit.range().start());

        let before_selections = current_selections.clone();
        let _ = self.change_with_after(
            before_selections,
            input_metadata("输入文本", true),
            cx,
            |plan| {
                let outcome = plan.edit(edits)?;
                Ok((outcome, current_selections))
            },
        );
        self.break_undo_group();
    }
}
