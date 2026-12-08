//! 共享 `BufferDiff` 管理、未提交差异打开与 hunk 级乐观编辑。

use std::{ops::Range, path::Path, sync::Arc};

use gpui::{App, AppContext as _, Context, Entity, EntityId, Task, WeakEntity};
use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkStaging, DiffOperations, PendingHunk};
use zcv_git::{
    GitHunkOperation, GitRevision, HunkEdit, WorkingCopySnapshot, apply_hunk_edits_to_text,
};
use zcv_language::LanguageBuffer;
use zcv_path::{AbsolutePathBuf, normalize_for_comparison};
use zcv_text::{Anchor, ByteOffset, Snapshot, TextRange};

use super::{
    GitStore, UNCOMMITTED_DIFF_KEY,
    jobs::GitJob,
    revisions::{RevisionLoadResult, RevisionLoading},
};

/// 共享 diff 缓存的键：路径、working 实体、调用方给出的差异视图身份。
pub(super) type SharedDiffKey = (AbsolutePathBuf, EntityId, u64);

/// 一个共享 diff 实体及其 base 修订；index 参照固定来自 Git index。
///
/// 修订文本变化时，GitStore 按这里记录的角色把新文本经 set_revisions 整体提交进同一个 BufferDiff，不丢弃实体；
/// 弱引用保证没有视图持有时缓存随之释放。
pub(super) struct SharedDiff {
    pub(super) entity: WeakEntity<BufferDiff>,
    pub(super) base_revision: GitRevision,
}

/// 一个路径尚未被权威 index 文本确认的乐观编辑批次。
///
/// `base` 是批次内全部编辑共同参照的 index 文本（权威 index 修订文档的当前文本）；
/// 权威文本刷新前它保持不变，因此同路径的后续 hunk 操作可以直接合并，不需要在途互斥。
pub(super) struct PendingIndex {
    pub(super) base: Arc<str>,
    pub(super) edits: Vec<HunkEdit>,
}

impl PendingIndex {
    /// 派生批次目标文本：基准文本 + 全部不重叠编辑。
    pub(super) fn target_text(&self) -> Arc<str> {
        Arc::from(apply_hunk_edits_to_text(&self.base, &self.edits))
    }
}

impl GitStore {
    /// 构造变更块操作实现（宿主注入 `BufferDiff` 时使用）。
    ///
    /// `base` 决定该 diff 支持的操作方向：index 为基（未暂存差异）可暂存/还原，HEAD 为基（已暂存差异）可取消暂存。
    pub fn diff_operations(&self, base: GitRevision) -> Arc<dyn DiffOperations> {
        Arc::new(GitDiffOperations {
            store: self.self_handle.clone(),
            base,
        })
    }

    /// 为项目文件的工作区文档打开完整 HEAD 差异。
    ///
    /// HEAD 和 index 都必须完成读取。确认缺失可以参与差异计算；
    /// 不支持文本或不属于差异范围时返回 None，读取失败则保留错误。
    pub fn open_uncommitted_diff(
        &mut self,
        working: Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<Option<Entity<BufferDiff>>>> {
        let Some(path) = working.read(cx).file_path() else {
            return Task::ready(Ok(None));
        };
        if !self.has_diff_context_for_path(&path) {
            return Task::ready(Ok(None));
        }
        let head = self.load_diff_revision(GitRevision::Head, &path, cx);
        let index = self.load_diff_revision(GitRevision::Index, &path, cx);
        cx.spawn(async move |this, cx| {
            let (head, index) = futures::join!(head, index);
            head.map_err(|error| anyhow::anyhow!("{error:#}"))?;
            index.map_err(|error| anyhow::anyhow!("{error:#}"))?;
            this.update(cx, |store, cx| {
                if working.read(cx).file_path().as_deref() != Some(path.as_path())
                    || !store.has_diff_context_for_path(&path)
                    || [GitRevision::Head, GitRevision::Index]
                        .into_iter()
                        .any(|revision| {
                            store.revision_unsupported_reason(revision, &path).is_some()
                        })
                {
                    return None;
                }
                let canonical_path = normalize_for_comparison(&path).ok()?;
                if let Some(diff) = store.uncommitted_diff_for(&canonical_path, working.entity_id())
                {
                    return Some(diff);
                }
                let input = BufferDiffInput {
                    working,
                    base_text: store
                        .revision_text(GitRevision::Head, &path, cx)
                        .map(Arc::from),
                    index_text: store.index_reference_text(&path, cx),
                    path,
                    language_registry: Arc::clone(&store.language_registry),
                    key: UNCOMMITTED_DIFF_KEY,
                    operations: None,
                };
                Some(store.file_diff(&input, GitRevision::Head, cx))
            })
        })
    }

    fn load_diff_revision(
        &mut self,
        revision: GitRevision,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Task<RevisionLoadResult> {
        let path_key = normalize_for_comparison(path).expect("已确认 Git 仓库归属的路径应可规范化");
        if let Some(state) = self.revision_documents.get(&(revision, path_key)) {
            if let Some(load) = state.loading.active() {
                return cx.spawn(async move |_, _| load.await);
            }
            if matches!(state.loading, RevisionLoading::Idle) && state.document.is_some() {
                return Task::ready(Ok(None));
            }
        }
        self.load_revision_document(revision, path, cx)
    }

    /// 按 (路径, working 实体, 调用方键) 共享单个文件的 diff 实体。
    ///
    /// 同一份 diff 跨编辑器与面板视图复用；
    /// base/index 文本变化由 GitStore 经 set_revisions 整体提交，缓存按弱引用在无视图持有时释放。
    pub fn file_diff(
        &mut self,
        input: &BufferDiffInput,
        base_revision: GitRevision,
        cx: &mut Context<Self>,
    ) -> Entity<BufferDiff> {
        let path = normalize_for_comparison(&input.path).expect("diff 输入路径必须可归一化");
        let key = (path, input.working.entity_id(), input.key);
        if let Some(diff) = self.shared_diffs.get(&key)
            && let Some(entity) = diff.entity.upgrade()
        {
            return entity;
        }
        let entity = cx.new(|cx| BufferDiff::new(input.clone(), cx));
        self.shared_diffs.insert(
            key,
            SharedDiff {
                entity: entity.downgrade(),
                base_revision,
            },
        );
        entity
    }

    /// 把某个修订的新文本增量安装到引用它的共享 diff。
    ///
    /// 读取同一批已安装修订并提交完整 base/index 输入；文本未变时 BufferDiff 保持当前任务与结果。
    pub(super) fn push_revision_text_to_diffs(
        &mut self,
        revision: GitRevision,
        path: &AbsolutePathBuf,
        text: Option<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        let keys: Vec<SharedDiffKey> = self
            .shared_diffs
            .iter()
            .filter(|(key, diff)| {
                &key.0 == path && (diff.base_revision == revision || revision == GitRevision::Index)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            let Some(diff) = self.shared_diffs.get(&key) else {
                continue;
            };
            let Some(entity) = diff.entity.upgrade() else {
                self.shared_diffs.remove(&key);
                continue;
            };
            let base_text = if diff.base_revision == revision {
                text.clone()
            } else {
                self.revision_text(diff.base_revision, path.as_path(), cx)
                    .map(Arc::from)
            };
            let index_text = self.index_reference_text(path.as_path(), cx);
            entity.update(cx, |diff, cx| diff.set_revisions(base_text, index_text, cx));
        }
    }

    /// 查找同一工作区文档的完整 HEAD→working diff，用于跨视图发布暂存中的状态。
    fn uncommitted_diff_for(
        &self,
        path: &AbsolutePathBuf,
        working_id: EntityId,
    ) -> Option<Entity<BufferDiff>> {
        self.shared_diffs
            .get(&(path.clone(), working_id, UNCOMMITTED_DIFF_KEY))
            .and_then(|diff| diff.entity.upgrade())
    }

    /// 按当前 diff 快照中精确匹配的 hunk 源范围生成确定编辑并交后台执行。
    ///
    /// 操作范围是 `Anchor`：落后于最新工作区版本的锚点在当前快照上重新定位，不因版本不相等而丢弃。
    /// 操作视图立即抑制目标 hunk；Stage 另向已打开的完整差异发布暂存中状态。
    /// Stage/Unstage 编辑合并进该路径的乐观 index 批次，再派生完整 index 文本写盘；Restore 把编辑应用到捕获的工作区文本。
    /// 这里没有"基准分叉就报错让用户刷新"的路径：对当前快照已无匹配 hunk 时是静默空操作，由权威刷新收敛投影。
    fn apply_hunk_edits(
        &mut self,
        operation: GitHunkOperation,
        diff: Entity<BufferDiff>,
        ranges: Vec<Range<Anchor>>,
        cx: &mut Context<Self>,
    ) {
        let (path, index_base, edits, pending, working_snapshot, working_id, affected_ranges) = {
            let diff_ref = diff.read(cx);
            let working = diff_ref.working().clone();
            let working_text = working.read(cx).text_snapshot();
            let base_text = diff_ref
                .base_source()
                .map(|base| Arc::<str>::from(snapshot_text(&base.read(cx).text_snapshot())));
            // 按完整源范围精确匹配 hunk，避免闭区间相交把终点上的删除块一并操作；
            // 使用未过滤 pending 的原始 hunk，重复暂存同一块仍能找到它。
            let mut hunks = Vec::new();
            for range in &ranges {
                let (Ok(start), Ok(end)) = (
                    range.start.resolve_in(&working_text),
                    range.end.resolve_in(&working_text),
                ) else {
                    continue;
                };
                for hunk in diff_ref
                    .snapshot()
                    .hunks_matching_working_range(start..end, &working_text)
                {
                    hunks.push(hunk.clone());
                }
            }
            hunks.sort_by_key(|hunk| {
                (
                    hunk.buffer_range.start.offset(),
                    hunk.buffer_range.end.offset(),
                    hunk.diff_base_byte_range.start,
                    hunk.diff_base_byte_range.end,
                )
            });
            hunks.dedup_by(|a, b| {
                a.buffer_range.start.offset() == b.buffer_range.start.offset()
                    && a.buffer_range.end.offset() == b.buffer_range.end.offset()
                    && a.diff_base_byte_range == b.diff_base_byte_range
            });

            let mut edits = Vec::new();
            let mut pending = Vec::new();
            let mut affected_ranges = Vec::with_capacity(hunks.len());
            for hunk in &hunks {
                let start = hunk
                    .buffer_range
                    .start
                    .resolve_in(&working_text)
                    .expect("hunk 起点必须能在当前快照解析");
                let end = hunk
                    .buffer_range
                    .end
                    .resolve_in(&working_text)
                    .expect("hunk 终点必须能在当前快照解析");
                let working_range = start.get()..end.get();
                let working_slice = working_text
                    .slice_text(TextRange::new(start, end).expect("hunk 新侧范围必须有序"))
                    .expect("hunk 新侧范围必须有效")
                    .as_str()
                    .to_owned();
                let base_slice = base_text
                    .as_deref()
                    .and_then(|base| base.get(hunk.diff_base_byte_range.clone()))
                    .unwrap_or_default()
                    .to_owned();
                let (range, replacement) = match operation {
                    GitHunkOperation::Stage => (hunk.diff_base_byte_range.clone(), working_slice),
                    GitHunkOperation::Unstage | GitHunkOperation::Restore => {
                        (working_range, base_slice)
                    }
                };
                edits.push(HunkEdit::new(range, Arc::from(replacement)));
                pending.push(PendingHunk::suppress(hunk, working_text.version()));
                affected_ranges.push(hunk.buffer_range.clone());
            }
            let index_base = match operation {
                GitHunkOperation::Stage => Some(base_text.clone().unwrap_or_else(|| Arc::from(""))),
                GitHunkOperation::Unstage => Some(Arc::from(snapshot_text(&working_text).as_str())),
                GitHunkOperation::Restore => None,
            };
            // 只有还原需要捕获工作区全文；Stage/Unstage 写的是派生 index 文本。
            let working_snapshot = match operation {
                GitHunkOperation::Restore => Some(
                    working_text
                        .slice_text(
                            TextRange::new(ByteOffset::ZERO, working_text.len_bytes())
                                .expect("工作区全文范围必须有序"),
                        )
                        .expect("工作区全文范围必须有效")
                        .as_str()
                        .to_owned()
                        .into_bytes(),
                ),
                GitHunkOperation::Stage | GitHunkOperation::Unstage => None,
            };
            let path = normalize_for_comparison(diff_ref.path()).expect("diff 路径必须可归一化");
            (
                path,
                index_base,
                edits,
                pending,
                working_snapshot,
                diff_ref.working().entity_id(),
                affected_ranges,
            )
        };
        if edits.is_empty() {
            return;
        }
        let next_index_text = match index_base {
            Some(base) => {
                self.merge_pending_index(&path, base, &edits);
                Some(
                    self.pending_index
                        .get(&path)
                        .expect("刚合并的乐观批次必须存在")
                        .target_text(),
                )
            }
            None => None,
        };
        let working_snapshot = working_snapshot.map(WorkingCopySnapshot::from_editor_text);
        if operation == GitHunkOperation::Stage
            && let Some(uncommitted_diff) = self.uncommitted_diff_for(&path, working_id)
        {
            let pending_staging = {
                let uncommitted = uncommitted_diff.read(cx);
                let working = uncommitted.working().read(cx).text_snapshot();
                let mut hunks = Vec::new();
                for range in &affected_ranges {
                    let start = range
                        .start
                        .resolve_in(&working)
                        .expect("暂存范围必须能映射到完整差异的工作区快照");
                    let end = range
                        .end
                        .resolve_in(&working)
                        .expect("暂存范围必须能映射到完整差异的工作区快照");
                    hunks.extend(
                        uncommitted
                            .snapshot()
                            .hunks_overlapping_working_range(start..end, &working)
                            .filter(|hunk| hunk.staging != DiffHunkStaging::Staged)
                            .cloned(),
                    );
                }
                hunks.sort_by_key(|hunk| {
                    (
                        hunk.buffer_range.start.offset(),
                        hunk.buffer_range.end.offset(),
                        hunk.diff_base_byte_range.start,
                        hunk.diff_base_byte_range.end,
                    )
                });
                hunks.dedup_by(|left, right| {
                    left.buffer_range.start.offset() == right.buffer_range.start.offset()
                        && left.buffer_range.end.offset() == right.buffer_range.end.offset()
                        && left.diff_base_byte_range == right.diff_base_byte_range
                });
                hunks
                    .iter()
                    .map(|hunk| PendingHunk::set_staging(hunk, working.version(), true))
                    .collect::<Vec<_>>()
            };
            uncommitted_diff.update(cx, |diff, cx| diff.set_pending_hunks(pending_staging, cx));
        }
        diff.update(cx, |diff, cx| diff.set_pending_hunks(pending, cx));
        self.schedule_job(
            GitJob::ApplyHunkEdits {
                operation,
                path,
                edits,
                next_index_text,
                working_snapshot,
                diff,
            },
            cx,
        );
    }

    /// 把一次操作的 index 编辑合并进该路径的乐观批次。
    ///
    /// 同批次共享同一基准文本；新编辑按范围驱逐与之重叠的旧编辑，保证批次内编辑始终不重叠。
    /// 基准变化（权威 index 文本已前进）时以新基准重建批次，旧批次已被权威文本取代。
    fn merge_pending_index(&mut self, path: &AbsolutePathBuf, base: Arc<str>, edits: &[HunkEdit]) {
        let batch = self
            .pending_index
            .entry(path.clone())
            .or_insert_with(|| PendingIndex {
                base: Arc::clone(&base),
                edits: Vec::new(),
            });
        if batch.base != base {
            batch.base = base;
            batch.edits.clear();
        }
        for edit in edits {
            batch.edits.retain(|existing| {
                existing.range.end <= edit.range.start || edit.range.end <= existing.range.start
            });
            let position = batch
                .edits
                .partition_point(|existing| existing.range.start < edit.range.start);
            batch.edits.insert(position, edit.clone());
        }
    }
}

/// GitStore 提供的变更块操作实现：把界面线程确定的编辑交给后台执行。
struct GitDiffOperations {
    store: WeakEntity<GitStore>,
    base: GitRevision,
}

impl DiffOperations for GitDiffOperations {
    fn supports_staging(&self) -> bool {
        self.base == GitRevision::Index
    }

    fn supports_unstaging(&self) -> bool {
        self.base == GitRevision::Head
    }

    fn supports_restore(&self) -> bool {
        self.base == GitRevision::Index
    }

    fn stage(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        store.update(cx, |store, cx| {
            store.apply_hunk_edits(GitHunkOperation::Stage, diff, ranges, cx);
        });
    }

    fn unstage(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        store.update(cx, |store, cx| {
            store.apply_hunk_edits(GitHunkOperation::Unstage, diff, ranges, cx);
        });
    }

    fn restore(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        store.update(cx, |store, cx| {
            store.apply_hunk_edits(GitHunkOperation::Restore, diff, ranges, cx);
        });
    }
}

/// 读取快照全文；修订文档派生文本的唯一转换点。
pub(super) fn snapshot_text(snapshot: &Snapshot) -> String {
    snapshot
        .slice_text(
            TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("全文范围必须有序"),
        )
        .expect("全文范围必须有效")
        .as_str()
        .to_owned()
}
