//! `MultiBufferSnapshot` 将外部 `Anchor` 解析为组合偏移。
//!
//! 本文件的类型与字段仍定义在 crate 根模块 `multi_buffer.rs`。

use super::*;

impl MultiBufferSnapshot {
    /// 从工作区源构造组合锚点。通过逻辑窗口身份定位，避免把展开的删除侧当成工作区源。
    pub fn project_source_anchors(
        &self,
        buffer: BufferId,
        owner: EntityId,
        anchors: &Range<Anchor>,
    ) -> Option<Range<MultiBufferOffset>> {
        let file = self.file_sources.get(&buffer)?;
        if self.source_indices.get(&owner) != Some(&file.source_index) {
            return None;
        }
        let mut cursor = self.excerpts.cursor::<ExcerptSummary>(());
        cursor.seek(&file.path, Bias::Left);
        let path = cursor.item()?.path_index;
        let project = |anchor| {
            self.projected_anchor_offset(&MultiBufferAnchor::excerpt(path, Some(owner), anchor))
                .ok()
                .flatten()
        };
        let start = project(anchors.start)?;
        let end = project(anchors.end)?;
        (start <= end).then_some(start..end)
    }

    /// 只返回单个工作区源中的连续文本，排除合成分隔符和差异基线。
    pub fn working_text_range(&self, output: Range<MultiBufferOffset>) -> Option<TextRange> {
        let source = self.source_at(output.start)?;
        if source.mapping.diff_kind == Some(ExcerptDiffKind::Deleted) {
            return None;
        }
        let start = source.source_offset();
        let end = start.checked_add(output.end.get().checked_sub(output.start.get())?)?;
        if !output.is_empty() && source.project_range(start..end)? != output {
            return None;
        }
        TextRange::new(start, end).ok()
    }

    /// 把快照内的组合偏移锚定到底层源坐标（Editor 源锚点选区：投影→源）。
    pub fn anchor_at(
        &self,
        offset: impl Into<MultiBufferOffset>,
        affinity: Affinity,
    ) -> MultiBufferAnchor {
        let offset: MultiBufferOffset = offset.into();
        anchor_in_mappings(
            &self.excerpts,
            &self.diff_transforms,
            Sources::Snapshot(&self.excerpt_sources),
            offset.into(),
            affinity,
        )
        .unwrap_or_else(|| MultiBufferAnchor::boundary(offset))
    }

    /// 锚点所属源的路径身份，独立于该源是否仍在可见片段中。
    /// 文档边界锚点不属于某个源；显示层用此身份在文本与默认页面之间迁移交互状态。
    pub fn source_path_for_anchor(&self, anchor: &MultiBufferAnchor) -> Option<&Path> {
        let MultiBufferAnchor::Excerpt(anchor) = anchor else {
            return None;
        };
        anchor_source_path(
            &self.path_keys,
            Sources::Snapshot(&self.excerpt_sources),
            &self.source_indices,
            anchor,
        )
        .map(PathKey::as_path)
    }

    /// 把稳定锚点定位到当前组合坐标。
    ///
    /// 这是位置状态（选择、滚动）的总解析：
    /// 源或 excerpt 退出当前投影时，按路径顺序定位到重建后结构中的相邻边界；空投影则落在文首。
    /// 源 Anchor 版本无法推进到当前源快照仍是版本链错误，必须显式处理。
    pub fn anchor_offset(&self, anchor: &MultiBufferAnchor) -> TextResult<MultiBufferOffset> {
        resolve_anchor_in_mappings(
            &self.excerpts,
            &self.diff_transforms,
            &self.path_keys,
            Sources::Snapshot(&self.excerpt_sources),
            &self.source_indices,
            anchor,
        )
        .map(|resolution| resolution.offset().into())
    }

    /// 只在锚点仍属于当前可见源片段时返回组合坐标。
    ///
    /// 折叠、搜索命中和自动闭合等附属状态不能在源退出投影后迁移到相邻文件，因此与位置状态使用不同的解析语义。
    pub fn projected_anchor_offset(
        &self,
        anchor: &MultiBufferAnchor,
    ) -> TextResult<Option<MultiBufferOffset>> {
        resolve_anchor_in_mappings(
            &self.excerpts,
            &self.diff_transforms,
            &self.path_keys,
            Sources::Snapshot(&self.excerpt_sources),
            &self.source_indices,
            anchor,
        )
        .map(|resolution| resolution.projected_offset().map(Into::into))
    }
}
