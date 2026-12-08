//! 单个文件的版本化 diff 状态实体与异步重算任务。

use std::{
    mem,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};
use sum_tree::SumTree;
use zcv_language::{
    EditedLanguageBufferSnapshot, FileDiskState, FileHandle, LanguageBuffer, LanguageBufferEvent,
    LanguageRegistry,
};
use zcv_text::{
    Anchor, Buffer as TextBuffer, BufferConfig, BufferVersion, TextResult, normalize_arc_to_lf,
};

use crate::snapshot::{
    BufferDiffSnapshot, DiffHunk, PendingHunk, anchor_ranges_union, changed_hunk_range,
    classify_staging, compute_hunks, full_text, hunks_equivalent, index_reference_hunks,
    union_anchor_ranges,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BufferDiffEvent {
    /// diff 结果或 pending 状态变化；范围位于当前 working 快照，None 表示本次不做范围同步。
    DiffChanged {
        changed_range: Option<Range<Anchor>>,
    },
}

/// 单个文件的 diff 创建输入。
///
/// 只包含 diff 状态（working、base 与操作）；显示配置由注入项 `DiffFile` 提供。
#[derive(Clone)]
pub struct BufferDiffInput {
    /// 新侧源（工作区文件的语言 Buffer 实体）。
    pub working: Entity<LanguageBuffer>,
    /// 新侧源文件路径（绝对；hunk 操作与导航定位用）。
    pub path: PathBuf,
    /// 旧侧（base 修订）文本；None 表示没有旧侧（如整体新增文件）。
    pub base_text: Option<Arc<str>>,
    /// index 参照文本；hunk 的暂存语义统一相对它判定。
    ///
    /// - 未提交视图（如普通编辑器 gutter）：HEAD 为 base、工作区为 working，真实 index 用于逐 hunk 判定；
    /// - 已暂存视图：working 本身就是 index，分类自然得到全部 Staged；
    /// - 未暂存视图：base 本身就是 index，分类自然得到全部 Unstaged；
    /// - None：index 尚未加载或无暂存语境，暂按 NoStaging（实心）渲染。
    pub index_text: Option<Arc<str>>,
    /// 创建 base/index 语言缓冲所用注册表；由宿主装配层注入。
    pub language_registry: Arc<LanguageRegistry>,
    /// 调用方给出的稳定共享键（例如由 base/index 修订身份派生）；同一键复用同一 diff 实体。
    pub key: u64,
    /// 由宿主注入的 diff 操作实现；无操作能力（普通编辑器 gutter）时为 None。
    pub operations: Option<Arc<dyn DiffOperations>>,
}

/// 把当前 diff hunk 转换为具体 Git 编辑操作的端口。
///
/// 实现由宿主提供（GitStore），操作结果必须是基于当前 snapshot 已经确定的编辑；
/// 后台执行阶段不再重新执行磁盘 diff 定位变更块。
pub trait DiffOperations: Send + Sync {
    /// 是否支持暂存工作区变更块（unstaged diff）。
    fn supports_staging(&self) -> bool;
    /// 是否支持取消暂存已暂存变更块（staged diff）。
    fn supports_unstaging(&self) -> bool;
    /// 是否支持用 index 内容还原工作区变更块（unstaged diff）。
    fn supports_restore(&self) -> bool;
    /// 暂存工作区变更块（unstaged diff：base=index，working=工作区）。每个范围必须是对应 hunk 的完整源范围。
    fn stage(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App);
    /// 取消暂存已暂存变更块（staged diff：base=HEAD，working=index）。每个范围必须是对应 hunk 的完整源范围。
    fn unstage(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App);
    /// 用 index 内容还原工作区变更块（unstaged diff）。每个范围必须是对应 hunk 的完整源范围。
    fn restore(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App);
}

/// 一次 diff 计算的语言缓冲输入版本。
///
/// working 与 base 任一前进或修订文本变化都会使在途结果过期；
/// 结果安装前必须整体相等，不能只比较 working 文本版本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiffInputVersions {
    working: BufferVersion,
    base: Option<BufferVersion>,
}

/// 单个文件的 diff 状态实体。
pub struct BufferDiff {
    working: Entity<LanguageBuffer>,
    base_source: Option<Entity<LanguageBuffer>>,
    path: PathBuf,
    /// 新建 base 缓冲用的注册表，与宿主装配层共用同一份。
    language_registry: Arc<LanguageRegistry>,
    snapshot: BufferDiffSnapshot,
    operations: Option<Arc<dyn DiffOperations>>,
    /// diff 结果或 pending 的单调版本；显示层据此判断是否需要重新物化。
    revision: u64,
    /// 最近一次已发布结果的输入；同时作为未变修订语言快照的复用依据。
    calculated_inputs: Option<CalculatedDiffInputs>,
    /// 修订准备和 diff 计算共用此任务；替换即取消，实体销毁时随之取消。
    calculation_task: Option<Task<()>>,
    /// 宿主提交的不可变修订输入；语言缓冲与 hunks 都是它和 working 快照的派生结果。
    revision_texts: RevisionTexts,
    _working_subscription: Subscription,
}

#[derive(Clone, PartialEq, Eq)]
struct RevisionTexts {
    base: Option<Arc<str>>,
    index: Option<Arc<str>>,
}

impl RevisionTexts {
    fn new(base: Option<Arc<str>>, index: Option<Arc<str>>) -> Self {
        Self {
            base: base.map(normalize_arc_to_lf),
            index: index.map(normalize_arc_to_lf),
        }
    }
}

struct CalculatedDiffInputs {
    versions: DiffInputVersions,
    revisions: RevisionTexts,
}

struct RevisionPreparation {
    source: Entity<LanguageBuffer>,
    edited: Option<Task<TextResult<EditedLanguageBufferSnapshot>>>,
}

impl RevisionPreparation {
    async fn finish(self) -> PreparedRevision {
        let edited = match self.edited {
            Some(task) => Some(task.await.expect("diff 修订文本必须能派生语言快照")),
            None => None,
        };
        PreparedRevision {
            source: self.source,
            edited,
        }
    }
}

struct PreparedRevision {
    source: Entity<LanguageBuffer>,
    edited: Option<EditedLanguageBufferSnapshot>,
}

impl PreparedRevision {
    fn install(self, cx: &mut Context<BufferDiff>) -> Entity<LanguageBuffer> {
        if let Some(edited) = self.edited {
            let source_version = self.source.read(cx).text_snapshot().version();
            // 派生期间主文档已前进：丢弃过期修订，不安装、不改变当前状态。
            if edited.base_version() == source_version {
                self.source.update(cx, |source, cx| {
                    source
                        .fast_forward(edited, cx)
                        .expect("版本比对通过后派生状态必须能安装");
                });
            }
        }
        self.source
    }
}

/// 准备修订派生快照；源编辑时直接复用未变化的修订，不重新物化全文或解析语法。
fn prepare_revision(
    source: Option<Entity<LanguageBuffer>>,
    text: Option<Arc<str>>,
    unchanged: bool,
    path: &Path,
    registry: &Arc<LanguageRegistry>,
    cx: &mut Context<BufferDiff>,
) -> Option<RevisionPreparation> {
    let text = text?;
    if unchanged {
        return Some(RevisionPreparation {
            source: source.expect("已发布的存在修订必须有语言缓冲"),
            edited: None,
        });
    }
    let source = source.unwrap_or_else(|| empty_revision_buffer(path, registry, cx));
    let background = cx.background_executor().clone();
    let target = source.clone();
    let edited = cx.spawn(async move |_, cx| {
        let text = background.spawn(async move { text.to_string() }).await;
        target
            .update(cx, |source, cx| source.snapshot_with_text(text, cx))
            .await
    });
    Some(RevisionPreparation {
        source,
        edited: Some(edited),
    })
}

/// 由修订文本创建语言缓冲；None 表示该侧不存在。
fn empty_revision_buffer(
    path: &Path,
    registry: &Arc<LanguageRegistry>,
    cx: &mut Context<BufferDiff>,
) -> Entity<LanguageBuffer> {
    let buffer = TextBuffer::from_text(String::new(), BufferConfig::default())
        .expect("空修订文本必须能创建 Buffer");
    cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(path.to_path_buf(), FileDiskState::Historic)),
            Arc::clone(registry),
            cx,
        )
    })
}

impl EventEmitter<BufferDiffEvent> for BufferDiff {}

impl BufferDiff {
    /// 依据 base/index 文本与 working 实体建立 diff 状态。
    ///
    /// base 语言缓冲由本实体创建并持有，index 仅作为 hunk 暂存语义的不可变文本参照；
    /// 修订更新与源文本变化共用同一个后台任务。
    pub fn new(input: BufferDiffInput, cx: &mut Context<Self>) -> Self {
        let BufferDiffInput {
            working,
            path,
            base_text,
            index_text,
            language_registry,
            key: _,
            operations,
        } = input;
        let working_snapshot = working.read(cx).text_snapshot();
        let snapshot = BufferDiffSnapshot {
            hunks: SumTree::new(&working_snapshot),
            pending_hunks: Vec::new(),
        };
        let subscription = cx.subscribe(&working, |this, _, event, cx| {
            if *event == LanguageBufferEvent::TextChanged {
                this.recompute(cx);
            }
        });
        let mut this = Self {
            working,
            base_source: None,
            path,
            language_registry,
            snapshot,
            operations,
            revision: 0,
            calculated_inputs: None,
            calculation_task: None,
            revision_texts: RevisionTexts::new(base_text, index_text),
            _working_subscription: subscription,
        };
        this.recompute(cx);
        this
    }

    /// 一次提交完整的修订输入；同一个任务准备语言快照、计算 hunks 并整体安装。
    pub fn set_revisions(
        &mut self,
        base_text: Option<Arc<str>>,
        index_text: Option<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        let revisions = RevisionTexts::new(base_text, index_text);
        if self.revision_texts == revisions {
            return;
        }
        self.revision_texts = revisions;
        self.recompute(cx);
    }

    /// 源变化与修订变化共用唯一计算任务；投影层只消费结果，不参与任务调度。
    fn recompute(&mut self, cx: &mut Context<Self>) {
        let working = self.working.read(cx).text_snapshot();
        let before = self.input_versions(cx);
        let revisions = self.revision_texts.clone();
        let base_unchanged = self
            .calculated_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.revisions.base == revisions.base);
        let base = prepare_revision(
            self.base_source.clone(),
            revisions.base.clone(),
            base_unchanged,
            &self.path,
            &self.language_registry,
            cx,
        );
        let expected_revisions = revisions.clone();
        let background = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| {
            let base = match base {
                Some(revision) => Some(revision.finish().await),
                None => None,
            };
            let hunks = background
                .spawn(async move {
                    let working_text = full_text(&working);
                    let mut hunks =
                        compute_hunks(revisions.base.as_deref(), &working_text, &working);
                    let index_hunks = index_reference_hunks(
                        revisions.base.as_deref(),
                        revisions.index.as_deref(),
                        &working_text,
                        &working,
                        &hunks,
                    );
                    classify_staging(&mut hunks, index_hunks.as_deref());
                    hunks
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.input_versions(cx) != before || this.revision_texts != expected_revisions {
                    this.recompute(cx);
                    return;
                }
                // base 与 hunks 属于同一批输入；消费者不会看到半安装的修订结果。
                this.base_source = base.map(|revision| revision.install(cx));
                let versions = this.input_versions(cx);
                this.apply_recomputed_hunks(versions, hunks, cx);
            });
        });
        self.calculation_task = Some(task);
    }

    /// 接受仍对应当前 working/base/index 版本的后台结果。
    ///
    /// 计算任务已在安装入口校验输入版本，修订快照与本结果在同一轮更新中发布。
    /// 工作区编辑重算保留 pending；修订基准前进时，权威结果取代 pending。
    /// 行内文本修改等不改变 hunk 定位的编辑不做整体重建。
    fn apply_recomputed_hunks(
        &mut self,
        versions: DiffInputVersions,
        hunks: Vec<DiffHunk>,
        cx: &mut Context<Self>,
    ) -> bool {
        let calculation_was_pending = self
            .calculated_inputs
            .as_ref()
            .map(|inputs| inputs.versions)
            != Some(versions);
        let revisions_changed = self
            .calculated_inputs
            .as_ref()
            .is_none_or(|inputs| inputs.revisions != self.revision_texts);
        let working = self.working.read(cx).text_snapshot();
        let previous_hunks = self.snapshot.hunks.iter().cloned().collect::<Vec<_>>();
        let previous_base = self
            .calculated_inputs
            .as_ref()
            .and_then(|inputs| inputs.revisions.base.as_deref());
        let current_base = self.revision_texts.base.as_deref();
        let base_changed = self
            .calculated_inputs
            .as_ref()
            .is_none_or(|inputs| inputs.versions.base != versions.base);
        let mut changed_range = changed_hunk_range(
            &previous_hunks,
            &hunks,
            &working,
            previous_base,
            current_base,
            base_changed,
        );
        let pending_hunks = if revisions_changed {
            Vec::new()
        } else {
            self.snapshot
                .pending_hunks
                .iter()
                .filter(|pending| hunks.iter().any(|hunk| pending.matches(hunk, &working)))
                .cloned()
                .collect()
        };
        let pending_changed = self.snapshot.pending_hunks != pending_hunks;
        if pending_changed {
            let pending_range = anchor_ranges_union(
                self.snapshot
                    .pending_hunks
                    .iter()
                    .map(|pending| pending.buffer_range.clone()),
                &working,
            );
            changed_range = union_anchor_ranges(changed_range, pending_range, &working);
        }
        self.calculated_inputs = Some(CalculatedDiffInputs {
            versions,
            revisions: self.revision_texts.clone(),
        });
        if !calculation_was_pending && !pending_changed && hunks_equivalent(&previous_hunks, &hunks)
        {
            return false;
        }
        self.snapshot = BufferDiffSnapshot {
            hunks: SumTree::from_iter(hunks, &working),
            pending_hunks,
        };
        self.revision = self.revision.wrapping_add(1).max(1);
        cx.emit(BufferDiffEvent::DiffChanged { changed_range });
        true
    }

    /// 当前 working/base 版本。
    fn input_versions(&self, cx: &App) -> DiffInputVersions {
        DiffInputVersions {
            working: self.working.read(cx).text_snapshot().version(),
            base: self
                .base_source
                .as_ref()
                .map(|base| base.read(cx).text_snapshot().version()),
        }
    }

    /// diff 结果与 pending 的当前版本；变化即表示显示层需要重新物化。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 当前 working/base/index 输入的后台计算是否已经完成。
    pub fn is_current_version_calculated(&self, cx: &App) -> bool {
        self.calculated_inputs.as_ref().is_some_and(|inputs| {
            inputs.versions == self.input_versions(cx) && inputs.revisions == self.revision_texts
        })
    }

    pub fn snapshot(&self) -> &BufferDiffSnapshot {
        &self.snapshot
    }

    pub fn working(&self) -> &Entity<LanguageBuffer> {
        &self.working
    }

    pub fn base_source(&self) -> Option<&Entity<LanguageBuffer>> {
        self.base_source.as_ref()
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    /// 文件整体是否为新增：旧侧（base）缺失。
    pub fn is_created(&self) -> bool {
        self.base_source.is_none()
    }

    pub fn operations(&self) -> Option<Arc<dyn DiffOperations>> {
        self.operations.clone()
    }

    /// 把新的 optimistic pending hunks 合并进当前集合，并通知显示层重新物化。
    ///
    /// 与既有 pending 按 working 锚点顺序合并：新 hunk 重叠或相邻的旧 pending 被替换，其余保留。
    /// 这样同一文件连续多次操作时，新状态覆盖旧状态（对齐 `set_pending_hunks` 的语义）。
    pub fn set_pending_hunks(&mut self, hunks: Vec<PendingHunk>, cx: &mut Context<Self>) {
        if hunks.is_empty() {
            return;
        }
        let mut pending = mem::take(&mut self.snapshot.pending_hunks);
        let working = self.working.read(cx).text_snapshot();
        let changed_range = anchor_ranges_union(
            pending
                .iter()
                .map(|pending| pending.buffer_range.clone())
                .chain(hunks.iter().map(|hunk| hunk.buffer_range.clone())),
            &working,
        );
        for hunk in hunks {
            pending.retain(|existing| {
                working
                    .stable_anchor_cmp(&existing.buffer_range.end, &hunk.buffer_range.start)
                    .is_lt()
                    || working
                        .stable_anchor_cmp(&hunk.buffer_range.end, &existing.buffer_range.start)
                        .is_lt()
            });
            let position = pending.partition_point(|existing| {
                working
                    .stable_anchor_cmp(&existing.buffer_range.start, &hunk.buffer_range.start)
                    .is_lt()
            });
            pending.insert(position, hunk);
        }
        self.snapshot.pending_hunks = pending;
        self.revision = self.revision.wrapping_add(1).max(1);
        cx.emit(BufferDiffEvent::DiffChanged { changed_range });
    }

    /// 清除全部 pending hunks（后台操作完成或失败后由宿主调用）。
    pub fn clear_pending_hunks(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.pending_hunks.is_empty() {
            return;
        }
        let working = self.working.read(cx).text_snapshot();
        let changed_range = anchor_ranges_union(
            self.snapshot
                .pending_hunks
                .iter()
                .map(|pending| pending.buffer_range.clone()),
            &working,
        );
        self.snapshot.pending_hunks.clear();
        self.revision = self.revision.wrapping_add(1).max(1);
        cx.emit(BufferDiffEvent::DiffChanged { changed_range });
    }
}

#[cfg(test)]
#[path = "tests/buffer_diff_tests.rs"]
mod tests;
