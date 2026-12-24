//! 差异会话内的审查进度状态机。
//!
//! `ReviewProgress` 随 `DiffView` / `DiffDocument` 会话存在，是 hunk 级「已审 / 待复审」状态的唯一数据源；
//! 文件级状态与工具栏统计始终由当前可见 hunk 实时派生，不另存影子副本。

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::Path,
};

use gpui::App;
use zcv_buffer_diff::{BufferDiff, DiffHunk, DiffHunkKind};
use zcv_multi_buffer::DiffHunkSource;
use zcv_text::{Anchor, BufferId, ByteOffset, Snapshot, TextRange};

use super::document::DiffDocument;

/// 单个变更块或派生文件的审查状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ReviewState {
    Unreviewed,
    Reviewed,
    /// 已标记为已审，但此后变更块内容指纹变化，需要重新审查。
    Stale,
}

/// 由当前可见 hunk 实时聚合的审查进度摘要。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ReviewSummary {
    pub(super) total_hunks: usize,
    pub(super) reviewed_hunks: usize,
    pub(super) stale_hunks: usize,
}

impl ReviewSummary {
    pub(super) fn unreviewed_or_stale(&self) -> usize {
        self.total_hunks.saturating_sub(self.reviewed_hunks)
    }

    pub(super) fn file_state(&self) -> ReviewState {
        if self.total_hunks == 0 {
            ReviewState::Unreviewed
        } else if self.stale_hunks > 0 {
            ReviewState::Stale
        } else if self.reviewed_hunks == self.total_hunks {
            ReviewState::Reviewed
        } else {
            ReviewState::Unreviewed
        }
    }
}

#[derive(Clone, Debug)]
struct ReviewedHunkRecord {
    /// `None` 表示新建文件的整文件变更块。
    range: Option<Range<Anchor>>,
    /// 标记为 `Reviewed` 时记录的内容摘要指纹；与当前指纹一致即为 `Reviewed`，否则为 `Stale`。
    fingerprint: u64,
}

struct VisibleHunkEntry {
    range: Option<Range<Anchor>>,
    byte_range: Option<Range<ByteOffset>>,
    fingerprint: u64,
}

#[derive(Default)]
pub(super) struct ReviewProgress {
    records: HashMap<BufferId, Vec<ReviewedHunkRecord>>,
}

impl ReviewProgress {
    pub(super) fn clear(&mut self) {
        self.records.clear();
    }

    pub(super) fn hunk_state(
        &self,
        source: &DiffHunkSource,
        document: &DiffDocument,
        cx: &App,
    ) -> ReviewState {
        let Some(records) = self.records.get(&source.buffer_id) else {
            return ReviewState::Unreviewed;
        };
        let Some(subscription) = document.diff_for_buffer(source.buffer_id, cx) else {
            return ReviewState::Unreviewed;
        };
        let diff = subscription.diff.read(cx);
        let working_text = diff.working().read(cx).text_snapshot();
        let target_bytes = source
            .range
            .as_ref()
            .and_then(|range| resolve_anchor_byte_range(range, &working_text));
        let Some(record) = find_matching_record(
            records,
            source.range.is_none(),
            &target_bytes,
            &working_text,
        ) else {
            return ReviewState::Unreviewed;
        };
        match hunk_fingerprint(diff, source.range.as_ref(), cx) {
            Some(current_fp) if current_fp == record.fingerprint => ReviewState::Reviewed,
            Some(_) => ReviewState::Stale,
            None => ReviewState::Unreviewed,
        }
    }

    pub(super) fn set_hunk_reviewed(
        &mut self,
        source: &DiffHunkSource,
        reviewed: bool,
        document: &DiffDocument,
        cx: &App,
    ) -> bool {
        let Some(subscription) = document.diff_for_buffer(source.buffer_id, cx) else {
            return false;
        };
        let diff = subscription.diff.read(cx);
        let working_text = diff.working().read(cx).text_snapshot();
        let target_bytes = source
            .range
            .as_ref()
            .and_then(|range| resolve_anchor_byte_range(range, &working_text));

        if !reviewed {
            let Some(records) = self.records.get_mut(&source.buffer_id) else {
                return false;
            };
            let before = records.len();
            records.retain(|record| {
                !record_matches(record, source.range.is_none(), &target_bytes, &working_text)
            });
            let changed = records.len() != before;
            if records.is_empty() {
                self.records.remove(&source.buffer_id);
            }
            return changed;
        }

        let Some(fingerprint) = hunk_fingerprint(diff, source.range.as_ref(), cx) else {
            return false;
        };
        let records = self.records.entry(source.buffer_id).or_default();
        records.retain(|record| {
            !record_matches(record, source.range.is_none(), &target_bytes, &working_text)
        });
        records.push(ReviewedHunkRecord {
            range: source.range.clone(),
            fingerprint,
        });
        true
    }

    pub(super) fn set_file_reviewed(
        &mut self,
        path: &Path,
        reviewed: bool,
        document: &DiffDocument,
        cx: &App,
    ) -> bool {
        let Some(subscription) = document
            .diffs()
            .find(|subscription| subscription.diff.read(cx).path() == path)
        else {
            return false;
        };
        let diff = subscription.diff.read(cx);
        let buffer_id = diff.working().read(cx).buffer_id();

        if !reviewed {
            return self.records.remove(&buffer_id).is_some();
        }

        let entries = visible_hunk_entries(diff, cx);
        if entries.is_empty() {
            return false;
        }
        let next_records = entries
            .into_iter()
            .map(|entry| ReviewedHunkRecord {
                range: entry.range,
                fingerprint: entry.fingerprint,
            })
            .collect();
        self.records.insert(buffer_id, next_records);
        true
    }

    pub(super) fn file_summary(
        &self,
        path: &Path,
        document: &DiffDocument,
        cx: &App,
    ) -> ReviewSummary {
        let Some(subscription) = document
            .diffs()
            .find(|subscription| subscription.diff.read(cx).path() == path)
        else {
            return ReviewSummary::default();
        };
        self.diff_summary(subscription.diff.read(cx), cx)
    }

    pub(super) fn overall_summary(&self, document: &DiffDocument, cx: &App) -> ReviewSummary {
        let mut total = ReviewSummary::default();
        for subscription in document.diffs() {
            let file = self.diff_summary(subscription.diff.read(cx), cx);
            total.total_hunks += file.total_hunks;
            total.reviewed_hunks += file.reviewed_hunks;
            total.stale_hunks += file.stale_hunks;
        }
        total
    }

    fn diff_summary(&self, diff: &BufferDiff, cx: &App) -> ReviewSummary {
        let entries = visible_hunk_entries(diff, cx);
        let mut summary = ReviewSummary {
            total_hunks: entries.len(),
            reviewed_hunks: 0,
            stale_hunks: 0,
        };
        let buffer_id = diff.working().read(cx).buffer_id();
        let Some(records) = self.records.get(&buffer_id) else {
            return summary;
        };
        let working_text = diff.working().read(cx).text_snapshot();
        for entry in &entries {
            if let Some(record) = find_matching_record(
                records,
                entry.range.is_none(),
                &entry.byte_range,
                &working_text,
            ) {
                if record.fingerprint == entry.fingerprint {
                    summary.reviewed_hunks += 1;
                } else {
                    summary.stale_hunks += 1;
                }
            }
        }
        summary
    }

    /// 根据最新 `BufferDiff` 快照协调审查记录，识别内容变化转为 `Stale`，改回原指纹时恢复为 `Reviewed`。
    pub(super) fn reconcile(&mut self, document: &DiffDocument, cx: &App) {
        let live_buffers: HashSet<BufferId> = document
            .diffs()
            .map(|subscription| subscription.diff.read(cx).working().read(cx).buffer_id())
            .collect();
        self.records.retain(|id, _| live_buffers.contains(id));

        for subscription in document.diffs() {
            let diff = subscription.diff.read(cx);
            if !diff.is_current_version_calculated(cx) {
                continue;
            }
            let buffer_id = diff.working().read(cx).buffer_id();
            let Some(old_records) = self.records.remove(&buffer_id) else {
                continue;
            };
            let working_text = diff.working().read(cx).text_snapshot();
            let entries = visible_hunk_entries(diff, cx);
            let mut used_entries = vec![false; entries.len()];
            let mut matched_records = vec![false; old_records.len()];
            let mut next_records = Vec::new();

            // 第一轮：优先精确匹配同范围的 hunk。
            for (r_idx, record) in old_records.iter().enumerate() {
                let record_bytes = record
                    .range
                    .as_ref()
                    .and_then(|range| resolve_anchor_byte_range(range, &working_text));
                let entry_idx = entries.iter().enumerate().position(|(e_idx, entry)| {
                    !used_entries[e_idx]
                        && match (record.range.is_none(), entry.range.is_none()) {
                            (true, true) => true,
                            (false, false) => record_bytes == entry.byte_range,
                            _ => false,
                        }
                });
                if let Some(e_idx) = entry_idx {
                    used_entries[e_idx] = true;
                    matched_records[r_idx] = true;
                    next_records.push(reconcile_pair(record, &entries[e_idx]));
                }
            }

            // 第二轮：为范围发生扩展/收缩/合并的旧记录匹配重叠 hunk。
            for (r_idx, record) in old_records.iter().enumerate() {
                if matched_records[r_idx] {
                    continue;
                }
                let record_bytes = record
                    .range
                    .as_ref()
                    .and_then(|range| resolve_anchor_byte_range(range, &working_text));
                let entry_idx = entries.iter().enumerate().position(|(e_idx, entry)| {
                    !used_entries[e_idx]
                        && byte_ranges_overlap_or_touch(&record_bytes, &entry.byte_range)
                });
                if let Some(e_idx) = entry_idx {
                    used_entries[e_idx] = true;
                    next_records.push(reconcile_pair(record, &entries[e_idx]));
                }
            }

            if !next_records.is_empty() {
                self.records.insert(buffer_id, next_records);
            }
        }
    }
}

fn reconcile_pair(record: &ReviewedHunkRecord, entry: &VisibleHunkEntry) -> ReviewedHunkRecord {
    ReviewedHunkRecord {
        range: entry.range.clone(),
        fingerprint: record.fingerprint,
    }
}

fn visible_hunk_entries(diff: &BufferDiff, cx: &App) -> Vec<VisibleHunkEntry> {
    if !diff.is_current_version_calculated(cx) {
        return Vec::new();
    }
    let working_text = diff.working().read(cx).text_snapshot();
    let hunks = diff.snapshot().visible_hunks(&working_text);
    if hunks.is_empty() {
        if diff.is_created() {
            return vec![VisibleHunkEntry {
                range: None,
                byte_range: None,
                fingerprint: full_created_fingerprint(&working_text),
            }];
        }
        return Vec::new();
    }
    hunks
        .into_iter()
        .filter_map(|hunk| {
            let byte_range = resolve_anchor_byte_range(&hunk.buffer_range, &working_text)?;
            let fingerprint = diff_hunk_fingerprint(diff, &hunk, &working_text, cx);
            Some(VisibleHunkEntry {
                range: Some(hunk.buffer_range),
                byte_range: Some(byte_range),
                fingerprint,
            })
        })
        .collect()
}

fn hunk_fingerprint(
    diff: &BufferDiff,
    hunk_range: Option<&Range<Anchor>>,
    cx: &App,
) -> Option<u64> {
    let working_text = diff.working().read(cx).text_snapshot();
    let Some(anchor_range) = hunk_range else {
        return diff
            .is_created()
            .then(|| full_created_fingerprint(&working_text));
    };
    let target = resolve_anchor_byte_range(anchor_range, &working_text)?;
    let hunk = diff
        .snapshot()
        .hunks_matching_working_range(target, &working_text)
        .next()?;
    Some(diff_hunk_fingerprint(diff, hunk, &working_text, cx))
}

fn diff_hunk_fingerprint(
    diff: &BufferDiff,
    hunk: &DiffHunk,
    working_text: &Snapshot,
    cx: &App,
) -> u64 {
    let mut hasher = Fnv1a::new();
    hasher.write_byte(match hunk.kind {
        DiffHunkKind::Added => 1,
        DiffHunkKind::Modified => 2,
        DiffHunkKind::Deleted => 3,
    });
    if let Some(base) = diff.base_source() {
        let base_snapshot = base.read(cx).text_snapshot();
        let len = base_snapshot.len_bytes().get();
        let start = hunk.diff_base_byte_range.start.min(len);
        let end = hunk.diff_base_byte_range.end.min(len).max(start);
        if start < end
            && let Ok(range) = TextRange::new(ByteOffset::new(start), ByteOffset::new(end))
            && let Ok(slice) = base_snapshot.slice_text(range)
        {
            hasher.write_bytes(slice.as_str().as_bytes());
        }
    }
    hasher.write_byte(0xff);
    if let Some(new_bytes) = resolve_anchor_byte_range(&hunk.buffer_range, working_text)
        && new_bytes.start < new_bytes.end
        && let Ok(range) = TextRange::new(new_bytes.start, new_bytes.end)
        && let Ok(slice) = working_text.slice_text(range)
    {
        hasher.write_bytes(slice.as_str().as_bytes());
    }
    hasher.finish()
}

fn full_created_fingerprint(working_text: &Snapshot) -> u64 {
    let mut hasher = Fnv1a::new();
    hasher.write_byte(1);
    hasher.write_byte(0xff);
    let end = working_text.len_bytes();
    if end.get() > 0
        && let Ok(range) = TextRange::new(ByteOffset::ZERO, end)
        && let Ok(slice) = working_text.slice_text(range)
    {
        hasher.write_bytes(slice.as_str().as_bytes());
    }
    hasher.finish()
}

fn resolve_anchor_byte_range(
    range: &Range<Anchor>,
    working_text: &Snapshot,
) -> Option<Range<ByteOffset>> {
    let start = range.start.resolve_in(working_text).ok()?;
    let end = range.end.resolve_in(working_text).ok()?;
    (start <= end).then_some(start..end)
}

fn find_matching_record<'a>(
    records: &'a [ReviewedHunkRecord],
    is_full_created: bool,
    target_bytes: &Option<Range<ByteOffset>>,
    working_text: &Snapshot,
) -> Option<&'a ReviewedHunkRecord> {
    if is_full_created {
        return records.iter().find(|record| record.range.is_none());
    }
    let mut exact = None;
    let mut overlapping = None;
    for record in records {
        let Some(anchor_range) = &record.range else {
            continue;
        };
        let record_bytes = resolve_anchor_byte_range(anchor_range, working_text);
        if record_bytes == *target_bytes {
            exact = Some(record);
            break;
        }
        if overlapping.is_none() && byte_ranges_overlap_or_touch(&record_bytes, target_bytes) {
            overlapping = Some(record);
        }
    }
    exact.or(overlapping)
}

fn record_matches(
    record: &ReviewedHunkRecord,
    is_full_created: bool,
    target_bytes: &Option<Range<ByteOffset>>,
    working_text: &Snapshot,
) -> bool {
    if is_full_created {
        return record.range.is_none();
    }
    let Some(anchor_range) = &record.range else {
        return false;
    };
    let record_bytes = resolve_anchor_byte_range(anchor_range, working_text);
    record_bytes == *target_bytes || byte_ranges_overlap_or_touch(&record_bytes, target_bytes)
}

fn byte_ranges_overlap_or_touch(
    left: &Option<Range<ByteOffset>>,
    right: &Option<Range<ByteOffset>>,
) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    if left.start == left.end && right.start == right.end {
        return left.start == right.start;
    }
    if left.start == left.end {
        return right.start <= left.start && left.start < right.end;
    }
    if right.start == right.end {
        return left.start <= right.start && right.start < left.end;
    }
    left.start < right.end && right.start < left.end
}

/// 确定性 64 位 FNV-1a 哈希器，避免引入随机种子导致同内容指纹不一致。
struct Fnv1a(u64);

impl Fnv1a {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn new() -> Self {
        Self(Self::OFFSET_BASIS)
    }

    fn write_byte(&mut self, byte: u8) {
        self.0 ^= u64::from(byte);
        self.0 = self.0.wrapping_mul(Self::PRIME);
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_byte(byte);
        }
    }

    fn finish(self) -> u64 {
        self.0
    }
}
