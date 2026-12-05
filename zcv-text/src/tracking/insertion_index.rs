//! 基于单棵 `SumTree<Fragment>` 的稳定插入身份与版本化可见性索引。
//!
//! 树中所有片段严格按 `(locator, base)` 文档序排列，内部节点摘要聚合：
//! - `visible_len`：子树中当前可见字节总长（O(log F) 可见偏移定位与 Anchor 解析）；
//! - `(max_locator, max_base)`：文档序上界（O(log F) 片段定位）；
//! - `max_version`：子树中最近一次可见性变化版本号（用于 `has_edits_since`、`patch_since`、`undone` 的整子树剪枝）。
//!
//! 任一 `max_version <= since` 的子树，其全部片段在 `since` 时的可见性与当前完全一致，因此可直接跳过整棵子树并同时推进旧/新坐标 `visible_len`。

use std::{cmp::Ordering, collections::BTreeSet, mem, ops::Range};

use sum_tree::{Bias, ContextLessSummary, Dimension, Dimensions, Item, SumTree, TreeMap};

use super::{anchor::Anchor, locator::Locator};
use crate::{
    position_map::Affinity,
    text_changes::{PatchEdit, TextPatch},
    transaction::EditList,
    types::{BufferVersion, ByteOffset},
};

/// 一次插入的稳定身份；0 保留给空文档或文档边界。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(crate) struct InsertionId(u64);

impl InsertionId {
    pub(crate) const NONE: Self = Self(0);
}

/// 同一次插入被切分后的段内起点；与插入身份共同确定一个片段。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PieceKey {
    id: InsertionId,
    base: u32,
}

/// `Fragment` 在树中的严格全序键：按稳定文档序 `(locator, base)` 排序。
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct FragmentOrder {
    locator: Locator,
    base: u32,
}

/// 文本的一个不可变身份片段。
///
/// `inserted_at` 是插入版本，`deletions` 记录删除过该片段的操作版本；
/// `visible` 缓存当前撤销态下的可见性，`max_version` 记录最后一次影响该片段可见性的版本号。
#[derive(Clone, Debug)]
struct Fragment {
    id: InsertionId,
    base: u32,
    len: u32,
    locator: Locator,
    inserted_at: BufferVersion,
    deletions: Vec<BufferVersion>,
    visible: bool,
    max_version: BufferVersion,
}

impl Fragment {
    fn order(&self) -> FragmentOrder {
        FragmentOrder {
            locator: self.locator.clone(),
            base: self.base,
        }
    }

    fn visible_len(&self) -> u32 {
        if self.visible { self.len } else { 0 }
    }
}

#[derive(Clone, Debug, Default)]
struct FragmentSummary {
    visible_len: u32,
    max_locator: Locator,
    max_base: u32,
    max_version: BufferVersion,
}

impl ContextLessSummary for FragmentSummary {
    fn zero() -> Self {
        Self::default()
    }

    fn add_summary(&mut self, other: &Self) {
        self.visible_len += other.visible_len;
        if (&other.max_locator, other.max_base) > (&self.max_locator, self.max_base) {
            self.max_locator = other.max_locator.clone();
            self.max_base = other.max_base;
        }
        if other.max_version > self.max_version {
            self.max_version = other.max_version;
        }
    }
}

impl Item for Fragment {
    type Summary = FragmentSummary;

    fn summary(&self, (): ()) -> Self::Summary {
        FragmentSummary {
            visible_len: self.visible_len(),
            max_locator: self.locator.clone(),
            max_base: self.base,
            max_version: self.max_version,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct VisibleLen(u32);

impl<'a> Dimension<'a, FragmentSummary> for VisibleLen {
    fn zero((): ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &'a FragmentSummary, (): ()) {
        self.0 += summary.visible_len;
    }
}

impl<'a> Dimension<'a, FragmentSummary> for FragmentOrder {
    fn zero((): ()) -> Self {
        Self::default()
    }

    fn add_summary(&mut self, summary: &'a FragmentSummary, (): ()) {
        if (&summary.max_locator, summary.max_base) > (&self.locator, self.base) {
            self.locator = summary.max_locator.clone();
            self.base = summary.max_base;
        }
    }
}

/// 一个位置解析出的稳定身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InsertionPosition {
    pub(crate) id: InsertionId,
    pub(crate) offset: u32,
}

/// 单棵 `SumTree<Fragment>` 驱动的稳定插入身份与版本可见性索引。
#[derive(Clone, Debug, Default)]
pub(crate) struct InsertionIndex {
    fragments: SumTree<Fragment>,
    /// `(InsertionId, base) -> (len, Locator)`：用于 O(log F) 将 Anchor 映射到树内定位键。
    piece_locators: TreeMap<PieceKey, (u32, Locator)>,
    next_id: u64,
    /// 每个操作版本的撤销次数记录；奇偶决定该操作是否被撤销（对齐 UndoMap）。
    undos: TreeMap<BufferVersion, Vec<BufferVersion>>,
}

impl InsertionIndex {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 为初始全文建立一段稳定插入身份；空文本保持未绑定。
    pub(crate) fn with_text(len: usize) -> Self {
        let mut index = Self::new();
        if len > 0 {
            index.apply_edit(0, 0, len, BufferVersion::INITIAL);
        }
        index
    }

    /// 当前文本位置对应的稳定身份；空文档返回 None。
    ///
    /// - `Before`（`offset > 0`）使用 `Bias::Left` 绑定到左侧可见片段，使边界处的新插入落在其后；
    /// - `After`（`offset < total`）使用 `Bias::Right` 绑定到右侧可见片段，使边界处的新插入落在其前。
    pub(crate) fn position_at(
        &self,
        offset: usize,
        affinity: Affinity,
    ) -> Option<InsertionPosition> {
        let total = self.fragments.summary().visible_len;
        if total == 0 {
            return None;
        }
        let offset = u32::try_from(offset).ok()?;
        if offset > total {
            return None;
        }
        let bias = match affinity {
            Affinity::Before if offset > 0 => Bias::Left,
            Affinity::After if offset < total => Bias::Right,
            Affinity::Before => Bias::Right,
            Affinity::After => Bias::Left,
        };
        let mut cursor = self.fragments.cursor::<VisibleLen>(());
        cursor.seek(&VisibleLen(offset), bias);
        let frag = cursor.item()?;
        debug_assert!(frag.visible);
        let start = cursor.start().0;
        let overshoot = offset - start;
        Some(InsertionPosition {
            id: frag.id,
            offset: frag.base + overshoot,
        })
    }

    /// 稳定身份对应的 `(piece_base, Locator)`；身份不存在时返回 None。
    fn piece_locator_entry(&self, id: InsertionId, offset: u32) -> Option<(u32, &Locator)> {
        let (key, (len, locator)) = self
            .piece_locators
            .closest(&PieceKey { id, base: offset })?;
        (key.id == id && offset <= key.base + *len).then_some((key.base, locator))
    }

    /// 稳定身份对应的 Locator；身份已不存在时返回 None。
    pub(crate) fn locator_of(&self, id: InsertionId, offset: u32) -> Option<&Locator> {
        self.piece_locator_entry(id, offset).map(|(_, loc)| loc)
    }

    /// `Before` 边界恰好落在切分点时属于左侧片段，保证边界处的新插入位于其后。
    pub(crate) fn locator_for_anchor(&self, anchor: Anchor) -> Option<&Locator> {
        let offset = anchor.insertion_offset();
        let lookup = if anchor.affinity() == Affinity::Before && offset > 0 {
            offset - 1
        } else {
            offset
        };
        self.locator_of(anchor.insertion(), lookup)
    }

    /// O(log F) 将已绑定插入身份的 Anchor 直接解析为当前可见字节偏移。
    pub(crate) fn resolve_anchor(&self, anchor: Anchor) -> Option<ByteOffset> {
        if anchor.insertion() == InsertionId::NONE {
            return None;
        }
        let offset = anchor.insertion_offset();
        let lookup = if anchor.affinity() == Affinity::Before && offset > 0 {
            offset - 1
        } else {
            offset
        };
        let (piece_base, locator) = self.piece_locator_entry(anchor.insertion(), lookup)?;
        let target = FragmentOrder {
            locator: locator.clone(),
            base: piece_base,
        };
        let mut cursor = self
            .fragments
            .cursor::<Dimensions<FragmentOrder, VisibleLen>>(());
        cursor.seek(&target, Bias::Left);
        let frag = cursor.item()?;
        let before_visible = cursor.start().1.0;
        let local = if frag.visible {
            offset.saturating_sub(frag.base).min(frag.len)
        } else {
            0
        };
        Some(ByteOffset::new((before_visible + local) as usize))
    }

    /// 应用一次编辑列表，返回推进后的索引。
    ///
    /// 按旧文本坐标倒序应用，使每条 edit 的旧坐标在当前文本中仍指向同一段旧文本。
    pub(crate) fn with_edits(&self, edits: &EditList, version: BufferVersion) -> Self {
        let mut next = self.clone();
        for edit in edits.as_slice().iter().rev() {
            next.apply_edit(
                edit.range().start().get(),
                edit.range().end().get(),
                edit.replacement().len(),
                version,
            );
        }
        next
    }

    /// 切换 `(start, end]` 版本区间内操作的撤销计数，并仅原地更新受影响片段的可见性。
    ///
    /// 利用 `FragmentSummary::max_version > start` 整子树剪枝，未受影响的子树 O(log F) 直接结构共享。
    pub(crate) fn undone(
        &self,
        start: BufferVersion,
        end: BufferVersion,
        version: BufferVersion,
    ) -> Self {
        let mut next = self.clone();
        // 1. 仅扫描 max_version > start 的片段，收集 (start, end] 内需要翻转的操作版本。
        let mut toggled: BTreeSet<BufferVersion> = BTreeSet::new();
        {
            let mut cursor = next
                .fragments
                .filter::<_, FragmentOrder>((), move |summary| summary.max_version > start);
            cursor.next();
            while let Some(frag) = cursor.item() {
                if frag.inserted_at > start && frag.inserted_at <= end {
                    toggled.insert(frag.inserted_at);
                }
                for deletion in &frag.deletions {
                    if *deletion > start && *deletion <= end {
                        toggled.insert(*deletion);
                    }
                }
                cursor.next();
            }
        }
        if toggled.is_empty() {
            return next;
        }
        for edit in &toggled {
            if next
                .undos
                .update(edit, |undos| undos.push(version))
                .is_none()
            {
                next.undos.insert(*edit, vec![version]);
            }
        }

        // 2. 用 FilterCursor 只重建包含受影响片段的叶子，未受影响子树 O(log F) 直接 slice 共享。
        let old_tree = mem::take(&mut next.fragments);
        let mut new_tree = SumTree::new(());
        let mut raw_cursor = old_tree.cursor::<FragmentOrder>(());
        let mut filter_cursor =
            old_tree.filter::<_, FragmentOrder>((), move |summary| summary.max_version > start);
        filter_cursor.next();

        while let Some(frag) = filter_cursor.item() {
            let affected = toggled.contains(&frag.inserted_at)
                || frag.deletions.iter().any(|del| toggled.contains(del));
            if affected {
                let order = frag.order();
                new_tree.append(raw_cursor.slice(&order, Bias::Left), ());
                let mut updated = frag.clone();
                let new_visible = next.fragment_is_visible(&updated);
                if updated.visible != new_visible {
                    updated.visible = new_visible;
                    updated.max_version = version;
                }
                new_tree.push(updated, ());
                raw_cursor.next();
            }
            filter_cursor.next();
        }
        new_tree.append(raw_cursor.suffix(), ());
        drop(filter_cursor);
        drop(raw_cursor);
        next.fragments = new_tree;
        next
    }

    /// 当前撤销计数下该操作是否处于已撤销状态。
    fn is_undone(&self, edit: BufferVersion) -> bool {
        self.undos
            .get(&edit)
            .is_some_and(|undos| undos.len() % 2 == 1)
    }

    /// `version` 观察到该操作的撤销次数是否为奇数。
    fn was_undone(&self, edit: BufferVersion, version: BufferVersion) -> bool {
        self.undos
            .get(&edit)
            .is_some_and(|undos| undos.iter().filter(|undo| **undo <= version).count() % 2 == 1)
    }

    fn fragment_is_visible(&self, frag: &Fragment) -> bool {
        !self.is_undone(frag.inserted_at)
            && frag
                .deletions
                .iter()
                .all(|deletion| self.is_undone(*deletion))
    }

    fn fragment_was_visible(&self, frag: &Fragment, version: BufferVersion) -> bool {
        version >= frag.inserted_at
            && !self.was_undone(frag.inserted_at, version)
            && frag
                .deletions
                .iter()
                .all(|deletion| version < *deletion || self.was_undone(*deletion, version))
    }

    /// O(1) / O(k log F)：`since` 到当前之间，可见片段集合是否发生变化。
    pub(crate) fn has_edits_since(&self, since: BufferVersion) -> bool {
        if self.fragments.summary().max_version <= since {
            return false;
        }
        let mut cursor = self
            .fragments
            .filter::<_, VisibleLen>((), move |summary| summary.max_version > since);
        cursor.next();
        while let Some(frag) = cursor.item() {
            if self.fragment_was_visible(frag, since) != frag.visible {
                return true;
            }
            cursor.next();
        }
        false
    }

    /// O(1) / O(k log F)：在稳定插入顺序的锚点范围内比较历史与当前片段可见性。
    pub(crate) fn has_edits_since_in_range(
        &self,
        since: BufferVersion,
        range: Range<Anchor>,
    ) -> bool {
        if self.fragments.summary().max_version <= since {
            return false;
        }
        let position = |anchor: Anchor| {
            let locator = if anchor.insertion() == InsertionId::NONE {
                match anchor.affinity() {
                    Affinity::Before => Locator::min(),
                    Affinity::After => Locator::max(),
                }
            } else {
                self.locator_for_anchor(anchor)
                    .expect("范围锚点必须属于当前插入索引")
                    .clone()
            };
            (locator, anchor.insertion_offset())
        };
        let start = position(range.start);
        let end = position(range.end);
        if start >= end {
            return false;
        }
        let mut cursor = self
            .fragments
            .filter::<_, FragmentOrder>((), move |summary| summary.max_version > since);
        cursor.next();
        while let Some(frag) = cursor.item() {
            if (&frag.locator, frag.base) >= (&end.0, end.1) {
                break;
            }
            if (&frag.locator, frag.base + frag.len) > (&start.0, start.1)
                && self.fragment_was_visible(frag, since) != frag.visible
            {
                return true;
            }
            cursor.next();
        }
        false
    }

    /// O(k log F) 直接从单棵 Fragment 树合成 `since` 到当前版本的净坐标编辑批次。
    ///
    /// 核心性质：任意 `summary.max_version <= since` 的子树内，全部片段在 `since` 时的可见性
    /// 与当前完全一致，因此跳过该子树时 `old_offset` 与 `new_offset` 同步前进 `summary.visible_len`。
    pub(crate) fn patch_since(&self, since: BufferVersion) -> TextPatch {
        if self.fragments.summary().max_version <= since {
            return TextPatch::default();
        }
        let mut edits: Vec<PatchEdit> = Vec::new();
        let mut cursor = self
            .fragments
            .filter::<_, VisibleLen>((), move |summary| summary.max_version > since);
        cursor.next();

        // 维护已跳过的未变片段与已处理片段产生的 (old_offset - new_offset) 累计差值：
        // 因为所有被 FilterCursor 跳过的子树满足 old_len == new_len == visible_len，
        // 任意时刻到达当前片段时，old_offset = cursor.start().0 + delta_old_minus_new。
        let mut delta: isize = 0;

        while let Some(frag) = cursor.item() {
            let new_start = cursor.start().0 as usize;
            let old_start = (new_start as isize + delta) as usize;
            let was_vis = self.fragment_was_visible(frag, since);
            let now_vis = frag.visible;
            let old_len = if was_vis { frag.len as usize } else { 0 };
            let new_len = if now_vis { frag.len as usize } else { 0 };

            if was_vis != now_vis {
                let old_end = old_start + old_len;
                let new_end = new_start + new_len;
                if let Some(last) = edits.last_mut()
                    && last.old_range().end().get() == old_start
                    && last.new_range().end().get() == new_start
                {
                    *last = PatchEdit::new(
                        last.old_range().start().get()..old_end,
                        last.new_range().start().get()..new_end,
                    );
                } else {
                    edits.push(PatchEdit::new(old_start..old_end, new_start..new_end));
                }
                delta += old_len as isize - new_len as isize;
            }
            cursor.next();
        }
        TextPatch::from_edits(edits)
    }

    fn apply_edit(
        &mut self,
        start: usize,
        end: usize,
        replacement_len: usize,
        version: BufferVersion,
    ) {
        let replacement_len = u32::try_from(replacement_len).expect("替换文本长度必须适配 u32");
        let start = u32::try_from(start).expect("文本长度必须适配 u32");
        let end = u32::try_from(end).expect("文本长度必须适配 u32");
        let old_tree = mem::take(&mut self.fragments);
        let mut new_tree = SumTree::<Fragment>::new(());
        let mut cursor = old_tree.cursor::<VisibleLen>(());
        new_tree.append(cursor.slice(&VisibleLen(start), Bias::Right), ());

        // 起点落在某可见片段内部时切分：左半重新编号，右半保留原 Locator，保证后续插入落在二者之间。
        let mut split_right: Option<Fragment> = None;
        if let Some(frag) = cursor.item().cloned() {
            let frag_start = cursor.start().0;
            let frag_end = frag_start + frag.visible_len();
            if frag.visible && frag_start < start && start < frag_end {
                let left_len = start - frag_start;
                let left_locator = Locator::between(&new_tree.summary().max_locator, &frag.locator);
                let right_len = frag.len - left_len;
                let left_frag = Fragment {
                    id: frag.id,
                    base: frag.base,
                    len: left_len,
                    locator: left_locator.clone(),
                    inserted_at: frag.inserted_at,
                    deletions: frag.deletions.clone(),
                    visible: true,
                    max_version: frag.max_version,
                };
                let right_frag = Fragment {
                    id: frag.id,
                    base: frag.base + left_len,
                    len: right_len,
                    locator: frag.locator.clone(),
                    inserted_at: frag.inserted_at,
                    deletions: frag.deletions.clone(),
                    visible: true,
                    max_version: frag.max_version,
                };
                self.piece_locators.insert(
                    PieceKey {
                        id: frag.id,
                        base: frag.base,
                    },
                    (left_len, left_locator),
                );
                self.piece_locators.insert(
                    PieceKey {
                        id: frag.id,
                        base: frag.base + left_len,
                    },
                    (right_len, frag.locator),
                );
                new_tree.push(left_frag, ());
                cursor.next();
                split_right = Some(right_frag);
            }
        }

        // 1. 若有替换文本，先在 start 处插入新片段（排在左侧保留片段之后、被删旧片段之前）：
        // 这样 `end` 处的 `Before` 锚点位于新片段之后，不会把左侧替换吞入相邻的 `[end, ...)` 锚点区间。
        if replacement_len > 0 {
            let left_locator = new_tree.summary().max_locator.clone();
            let right_locator = split_right
                .as_ref()
                .or_else(|| cursor.item())
                .map_or_else(Locator::max, |frag| frag.locator.clone());
            self.next_id += 1;
            let id = InsertionId(self.next_id);
            let locator = Locator::between(&left_locator, &right_locator);
            self.piece_locators
                .insert(PieceKey { id, base: 0 }, (replacement_len, locator.clone()));
            new_tree.push(
                Fragment {
                    id,
                    base: 0,
                    len: replacement_len,
                    locator,
                    inserted_at: version,
                    deletions: Vec::new(),
                    visible: true,
                    max_version: version,
                },
                (),
            );
        }

        // 2. 消费 [start, end) 覆盖的旧片段并标记删除（不可见片段原样保留）。
        let mut consumed = start;
        if let Some(right_frag) = split_right
            && let Some(kept) = self.consume_fragment_for_delete(
                right_frag,
                &mut consumed,
                end,
                version,
                &mut new_tree,
            )
        {
            new_tree.push(kept, ());
        }

        while consumed < end {
            let Some(frag) = cursor.item().cloned() else {
                break;
            };
            cursor.next();
            if !frag.visible {
                new_tree.push(frag, ());
                continue;
            }
            if let Some(kept) =
                self.consume_fragment_for_delete(frag, &mut consumed, end, version, &mut new_tree)
            {
                new_tree.push(kept, ());
            }
        }

        new_tree.append(cursor.suffix(), ());
        drop(cursor);
        self.fragments = new_tree;
    }

    /// 消费片段中落在 `[consumed, end)` 内的部分；若片段后半截仍可见，返回给调用方在替换文本之后推入。
    fn consume_fragment_for_delete(
        &mut self,
        mut frag: Fragment,
        consumed: &mut u32,
        end: u32,
        version: BufferVersion,
        new_tree: &mut SumTree<Fragment>,
    ) -> Option<Fragment> {
        if *consumed >= end {
            return Some(frag);
        }
        let remaining_to_delete = end - *consumed;
        if frag.len <= remaining_to_delete {
            *consumed += frag.len;
            frag.deletions.push(version);
            frag.visible = false;
            frag.max_version = version;
            new_tree.push(frag, ());
            return None;
        }

        // 跨过终点：前半标记删除（新 Locator 排在后半之前，确保替换文本可插入二者之间），后半保留原 Locator。
        let deleted_len = remaining_to_delete;
        let kept_len = frag.len - deleted_len;
        *consumed = end;

        let deleted_locator = Locator::between(&new_tree.summary().max_locator, &frag.locator);
        let mut deleted_deletions = frag.deletions.clone();
        deleted_deletions.push(version);
        let deleted_frag = Fragment {
            id: frag.id,
            base: frag.base,
            len: deleted_len,
            locator: deleted_locator.clone(),
            inserted_at: frag.inserted_at,
            deletions: deleted_deletions,
            visible: false,
            max_version: version,
        };
        let kept_frag = Fragment {
            id: frag.id,
            base: frag.base + deleted_len,
            len: kept_len,
            locator: frag.locator.clone(),
            inserted_at: frag.inserted_at,
            deletions: frag.deletions,
            visible: true,
            max_version: frag.max_version,
        };
        self.piece_locators.insert(
            PieceKey {
                id: frag.id,
                base: frag.base,
            },
            (deleted_len, deleted_locator),
        );
        self.piece_locators.insert(
            PieceKey {
                id: frag.id,
                base: frag.base + deleted_len,
            },
            (kept_len, frag.locator),
        );
        new_tree.push(deleted_frag, ());
        Some(kept_frag)
    }

    /// 供 `stable_anchor_cmp` 比较两个文档内定位键的稳定性。
    pub(crate) fn compare_anchors(&self, left: &Anchor, right: &Anchor) -> Ordering {
        let left_locator = self.locator_for_anchor(*left);
        let right_locator = self.locator_for_anchor(*right);
        match (left_locator, right_locator) {
            (Some(a), Some(b)) => a
                .cmp(b)
                .then_with(|| left.insertion_offset().cmp(&right.insertion_offset()))
                .then_with(|| left.affinity().cmp(&right.affinity())),
            (None, Some(_)) => match left.affinity() {
                Affinity::Before => Ordering::Less,
                Affinity::After => Ordering::Greater,
            },
            (Some(_), None) => match right.affinity() {
                Affinity::Before => Ordering::Greater,
                Affinity::After => Ordering::Less,
            },
            (None, None) => left
                .insertion()
                .cmp(&right.insertion())
                .then_with(|| left.affinity().cmp(&right.affinity())),
        }
    }
}

#[cfg(test)]
#[path = "tests/insertion_index_tests.rs"]
mod tests;
