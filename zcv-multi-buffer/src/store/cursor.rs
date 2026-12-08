//! 组合文档只读游标：按偏移／坐标／行号遍历摘要与切片文本。

use sum_tree::Cursor;

use super::*;

/// 同时维护输入 excerpts 与输出 diff transforms 的双坐标游标。
///
/// 输出游标负责组合文档坐标；
/// 输入游标始终跟随当前 transform 指向其权威源 excerpt。
/// 连续输出定位同时向前推进两棵树，不逐点重新定位源 excerpt。
#[derive(Clone)]
pub(super) struct MultiBufferCursor<'a> {
    pub(super) excerpts_tree: &'a SumTree<Excerpt>,
    pub(super) excerpts: Cursor<'a, 'static, Excerpt, ExcerptSummary>,
    pub(super) diff_transforms: Cursor<'a, 'static, DiffTransform, MappingPosition>,
    /// 组合偏移落在片段内部时，区间摘要必须回到源快照读取；
    /// 游标持有源视图，而不是从两个前缀摘要相减推导最长行等不可减维度。
    pub(super) sources: Sources<'a>,
}

impl<'a> MultiBufferCursor<'a> {
    pub(super) fn new(
        excerpts: &'a SumTree<Excerpt>,
        diff_transforms: &'a SumTree<DiffTransform>,
        sources: Sources<'a>,
    ) -> Self {
        Self {
            excerpts_tree: excerpts,
            excerpts: excerpts.cursor::<ExcerptSummary>(()),
            diff_transforms: diff_transforms.cursor::<MappingPosition>(()),
            sources,
        }
    }

    pub(super) fn sync_excerpts_at_input(&mut self, input: ExcerptOffset, bias: Bias) {
        self.excerpts.seek(&input, bias);
        if self.excerpts.item().is_none() {
            self.excerpts.prev();
        }
    }

    pub(super) fn input_offset_at_output(&self, offset: ByteOffset) -> ExcerptOffset {
        let Some(transform) = self.diff_transforms.item() else {
            return self.diff_transforms.start().input_offset;
        };
        let at = self.diff_transforms.start();
        let input = at.input_offset.get()
            + match transform {
                DiffTransform::BufferContent { summary, .. } => {
                    offset.get().saturating_sub(at.bytes).min(summary.input.len)
                }
                DiffTransform::DeletedHunk { .. } => 0,
            };
        ExcerptOffset::new(input)
    }

    pub(super) fn seek(&mut self, offset: ByteOffset, bias: Bias) {
        self.diff_transforms
            .seek(&MultiBufferOffset(offset.get()), bias);
        self.sync_excerpts_at_input(self.input_offset_at_output(offset), bias);
    }

    pub(super) fn seek_forward(&mut self, offset: ByteOffset, bias: Bias) {
        self.diff_transforms
            .seek_forward(&MultiBufferOffset(offset.get()), bias);
        let input = self.input_offset_at_output(offset);
        self.excerpts.seek_forward(&input, bias);
        if self.excerpts.item().is_none() {
            self.excerpts.prev();
        }
    }

    pub(super) fn sync_output_position(&mut self, position: Position, bias: Bias) {
        let Some(transform) = self.diff_transforms.item() else {
            return;
        };
        let at = self.diff_transforms.start();
        if matches!(transform, DiffTransform::DeletedHunk { .. }) {
            self.sync_excerpts_at_input(at.input_offset, Bias::Right);
        } else {
            let rows = position.line().get().saturating_sub(at.lines);
            let column = if rows == 0 {
                at.input_text.last_line_chars
                    + position.column().get().saturating_sub(at.column_chars)
            } else {
                position.column().get()
            };
            let input = Position::new(
                Line::new(at.input_text.lines + rows),
                LogicalColumn::new(column),
            );
            self.excerpts.seek(&input, bias);
            if self.excerpts.item().is_none() {
                self.excerpts.prev();
            }
        }
    }

    pub(super) fn seek_output_line(&mut self, line: usize, bias: Bias) {
        self.seek_output_position(Position::new(Line::new(line), LogicalColumn::ZERO), bias);
    }

    pub(super) fn seek_output_position(&mut self, position: Position, bias: Bias) {
        self.diff_transforms.seek(&position, bias);
        self.sync_output_position(position, bias);
    }

    pub(super) fn seek_output_char(&mut self, offset: CharOffset, bias: Bias) {
        self.diff_transforms
            .seek(&MultiBufferCharOffset(offset.get()), bias);
        if let Some(transform) = self.diff_transforms.item() {
            let at = self.diff_transforms.start();
            let input = if matches!(transform, DiffTransform::BufferContent { .. }) {
                at.input_text.chars + offset.get().saturating_sub(at.chars)
            } else {
                at.input_text.chars
            };
            self.excerpts.seek(&MultiBufferCharOffset(input), bias);
            if self.excerpts.item().is_none() {
                self.excerpts.prev();
            }
        }
    }

    pub(super) fn seek_output_utf16(&mut self, offset: Utf16Offset, bias: Bias) {
        self.diff_transforms
            .seek(&MultiBufferOffsetUtf16(offset.get()), bias);
        if let Some(transform) = self.diff_transforms.item() {
            let at = self.diff_transforms.start();
            let input = if matches!(transform, DiffTransform::BufferContent { .. }) {
                at.input_text.len_utf16 + offset.get().saturating_sub(at.utf16)
            } else {
                at.input_text.len_utf16
            };
            self.excerpts.seek(&MultiBufferOffsetUtf16(input), bias);
            if self.excerpts.item().is_none() {
                self.excerpts.prev();
            }
        }
    }

    pub(super) fn seek_path(&mut self, path: &PathKey, bias: Bias) {
        self.excerpts.seek(path, bias);
        let input = ExcerptOffset::new(self.excerpts.start().text.len);
        self.diff_transforms.seek(&input, bias);
        if bias == Bias::Left {
            while let Some(transform) = self.diff_transforms.item() {
                let len = transform.transform_summary().input.len;
                if len == 0 || self.diff_transforms.start().input_offset.get() + len > input.get() {
                    break;
                }
                self.diff_transforms.next();
            }
        }
        self.sync_excerpts_at_input(input, Bias::Right);
    }

    pub(super) fn seek_transform_index(&mut self, index: usize) {
        self.diff_transforms
            .seek(&TransformIndex(index), Bias::Right);
        if self.diff_transforms.item().is_some() {
            self.sync_excerpts_at_input(self.diff_transforms.start().input_offset, Bias::Right);
        }
    }

    pub(super) fn next(&mut self) {
        if let (Some(logical), Some(DiffTransform::BufferContent { summary, .. })) =
            (self.excerpts.item(), self.diff_transforms.item())
        {
            let logical_end = self.excerpts.start().text.len + logical.output_text_summary().len;
            let transform_end = self.diff_transforms.start().input_offset.get() + summary.input.len;
            if logical_end < transform_end {
                self.excerpts.next();
                return;
            }
        }
        self.diff_transforms.next();
        if self.diff_transforms.item().is_some() {
            self.sync_excerpts_at_input(self.diff_transforms.start().input_offset, Bias::Right);
        }
    }

    pub(super) fn prev(&mut self) {
        if matches!(
            self.diff_transforms.item(),
            Some(DiffTransform::BufferContent { .. })
        ) && self.excerpts.start().text.len > self.diff_transforms.start().input_offset.get()
        {
            self.excerpts.prev();
            return;
        }
        self.diff_transforms.prev();
        if let Some(transform) = self.diff_transforms.item() {
            let start = self.diff_transforms.start().input_offset.get();
            let end = start + transform.transform_summary().input.len;
            let at_input_end = matches!(transform, DiffTransform::BufferContent { .. })
                && end == self.excerpts_tree.summary().text.len;
            let input = if end > start && !at_input_end {
                end - 1
            } else {
                end
            };
            self.sync_excerpts_at_input(ExcerptOffset::new(input), Bias::Right);
        }
    }

    pub(super) fn item_counts(&self) -> Option<(OutputRegion, &DiffTransform)> {
        let transform = self.diff_transforms.item()?;
        let region = match transform {
            DiffTransform::DeletedHunk {
                region: deleted, ..
            } => {
                let logical = self.excerpts.item()?;
                let mut region = logical.output_region();
                region.source_index = deleted.source_index;
                region.source_id = Some(deleted.source_id);
                region.source_range = deleted.source_range.clone();
                region.source_start_line = deleted.source_start_line;
                region.text_summary = deleted.text_summary;
                region.adds_newline = deleted.adds_newline;
                region.match_ranges = Arc::from([]);
                region.editable = false;
                region.diff_kind = Some(ExcerptDiffKind::Deleted);
                region
            }
            DiffTransform::BufferContent { summary, hunks } => {
                let logical = self.excerpts.item()?;
                let at = self.diff_transforms.start();
                let logical_start = self.excerpts.start().text;
                let mut logical_end = logical_start;
                logical_end += logical.output_text_summary();
                let mut transform_end = at.input_text;
                transform_end += summary.input;
                let start_summary = if logical_start.len > at.input_text.len {
                    logical_start
                } else {
                    at.input_text
                };
                let end_summary = if logical_end.len < transform_end.len {
                    logical_end
                } else {
                    transform_end
                };
                let relative = start_summary.len - logical_start.len;
                let adds_newline = logical.adds_newline && end_summary.len == logical_end.len;
                let content_end = if adds_newline {
                    let mut content_end = logical_start;
                    content_end += logical.text_summary;
                    content_end
                } else {
                    end_summary
                };
                // 计数层只做可减长度维度的前缀相减；最长行等 max 维度在区域摘要层补齐。
                let content = counts_between(start_summary, content_end);
                let start = ByteOffset::new(logical.source_range.start().get() + relative);
                let end = ByteOffset::new(start.get() + content.len);
                let mut region = logical.output_region();
                region.source_range = logical
                    .source_range
                    .slice(TextRange::new(start, end).expect("内容变换必须位于逻辑 excerpt 内"));
                region.source_start_line =
                    logical.source_start_line + start_summary.lines - logical_start.lines;
                region.text_summary = content;
                region.adds_newline = adds_newline;
                if hunks
                    .iter()
                    .any(|hunk| hunk.side == DiffTransformHunkSide::Content)
                {
                    region.diff_kind = Some(ExcerptDiffKind::Added);
                }
                region
            }
        };
        Some((region, transform))
    }

    /// 当前输出区域；行宽维度由区域源范围补齐。
    ///
    /// 可减长度维度来自计数层；最长行等 max 维度不可减，必须回到源摘要读取。
    pub(super) fn item(&self) -> Option<(OutputRegion, &DiffTransform)> {
        let (mut region, transform) = self.item_counts()?;
        if matches!(transform, DiffTransform::BufferContent { .. }) {
            region.text_summary = self.region_summary(&region);
        }
        Some((region, transform))
    }

    /// 区域源范围的完整摘要；整片段直接取已存摘要，局部区间回到源快照。
    pub(super) fn region_summary(&self, region: &OutputRegion) -> MBTextSummary {
        if let Some(logical) = self.excerpts.item()
            && region.source_range.start() == logical.source_range.start()
            && region.source_range.end() == logical.source_range.end()
        {
            return logical.text_summary;
        }
        let source = self
            .sources
            .source_text(region.source_index)
            .expect("区域必须引用当前源快照");
        snapshot_range_summary(source, region.source_range.range())
            .expect("区域源范围必须属于源快照")
            .0
    }

    pub(super) fn start(&self) -> MappingPosition {
        let mut at = self.diff_transforms.start().clone();
        at.input_item_index = self.excerpts.start().count;
        if matches!(
            self.diff_transforms.item(),
            Some(DiffTransform::BufferContent { .. })
        ) && self.excerpts.start().text.len > at.input_text.len
        {
            let prefix = input_range_summary(
                self.excerpts_tree,
                &self.sources,
                at.input_offset,
                ExcerptOffset::new(self.excerpts.start().text.len),
            );
            at.bytes += prefix.len;
            at.chars += prefix.chars;
            at.utf16 += prefix.len_utf16;
            if prefix.lines > 0 {
                at.column_bytes = prefix.last_line_len;
                at.column_chars = prefix.last_line_chars;
            } else {
                at.column_bytes += prefix.last_line_len;
                at.column_chars += prefix.last_line_chars;
            }
            at.lines += prefix.lines;
            at.input_text += prefix;
            at.input_offset = ExcerptOffset::new(at.input_text.len);
            at.input_lines = at.input_text.lines;
        }
        at
    }

    pub(super) fn mapping(&self) -> Option<ExcerptMapping> {
        let (excerpt, _) = self.item()?;
        Some(excerpt.to_mapping(self.start()))
    }

    pub(super) fn seek_output_line_forward(&mut self, line: usize, bias: Bias) {
        let position = Position::new(Line::new(line), LogicalColumn::ZERO);
        self.diff_transforms.seek_forward(&position, bias);
        let Some(transform) = self.diff_transforms.item() else {
            return;
        };
        let at = self.diff_transforms.start();
        if matches!(transform, DiffTransform::DeletedHunk { .. }) {
            self.excerpts.seek_forward(&at.input_offset, Bias::Right);
        } else {
            let rows = position.line().get().saturating_sub(at.lines);
            let column = if rows == 0 {
                at.input_text.last_line_chars
                    + position.column().get().saturating_sub(at.column_chars)
            } else {
                position.column().get()
            };
            let input = Position::new(
                Line::new(at.input_text.lines + rows),
                LogicalColumn::new(column),
            );
            self.excerpts.seek_forward(&input, bias);
        }
        if self.excerpts.item().is_none() {
            self.excerpts.prev();
        }
    }
}

/// 按非递减组合字节偏移读取逻辑位置与源锚点，并复用 excerpt 与 diff 变换树游标。
pub struct MultiBufferCoordinateCursor<'a> {
    pub(super) snapshot: &'a MultiBufferSnapshot,
    pub(super) cursor: MultiBufferCursor<'a>,
    pub(super) last_offset: Option<MultiBufferOffset>,
}

impl<'a> MultiBufferCoordinateCursor<'a> {
    pub fn new(snapshot: &'a MultiBufferSnapshot) -> Self {
        Self {
            snapshot,
            cursor: MultiBufferCursor::new(
                &snapshot.excerpts,
                &snapshot.diff_transforms,
                Sources::Snapshot(&snapshot.excerpt_sources),
            ),
            last_offset: None,
        }
    }

    pub fn reset(&mut self) {
        self.cursor = MultiBufferCursor::new(
            &self.snapshot.excerpts,
            &self.snapshot.diff_transforms,
            Sources::Snapshot(&self.snapshot.excerpt_sources),
        );
        self.last_offset = None;
    }

    pub fn byte_to_position(&mut self, offset: MultiBufferOffset) -> TextResult<Position> {
        if self.last_offset.is_some_and(|last| offset <= last) {
            self.reset();
        }
        if self.last_offset.is_some() {
            self.cursor.seek_forward(offset.into(), Bias::Right);
        } else {
            self.cursor.seek(offset.into(), Bias::Right);
        }
        self.last_offset = Some(offset);
        self.snapshot
            .byte_to_position_with_cursor(&mut self.cursor, offset)
    }

    pub fn anchor_at(
        &mut self,
        offset: MultiBufferOffset,
        affinity: Affinity,
    ) -> MultiBufferAnchor {
        if self.last_offset.is_some_and(|last| offset <= last) {
            self.reset();
        }
        if self.last_offset.is_some() {
            self.cursor.seek_forward(offset.into(), Bias::Right);
        } else {
            self.cursor.seek(offset.into(), Bias::Right);
        }
        self.last_offset = Some(offset);
        anchor_at_cursor(
            &self.snapshot.excerpts,
            &self.snapshot.diff_transforms,
            Sources::Snapshot(&self.snapshot.excerpt_sources),
            &mut self.cursor,
            offset.into(),
            affinity,
        )
        .unwrap_or_else(|| MultiBufferAnchor::boundary(offset))
    }
}

/// 按逻辑行顺序推进的组合行游标。
///
/// 显示层逐可见行读取组合行内容时，如果每行都走无状态的
/// line_start_byte/line_content_byte_range，就会对映射树做一次整树 seek；
/// 该 seek 的成本随目标在树中的名次增长，于是滚动越深帧越慢。
/// 本游标一次定位后只向前推进，行内容范围由当前片段与源行直接换算，不再逐行重建映射。
pub struct MultiBufferLineCursor<'a> {
    pub(super) snapshot: &'a MultiBufferSnapshot,
    pub(super) cursor: MultiBufferCursor<'a>,
    pub(super) line: Line,
    pub(super) at_bytes: usize,
    pub(super) at_lines: usize,
    pub(super) output_line_span: usize,
    pub(super) source_range_start: usize,
    pub(super) source_range_end: usize,
    pub(super) source_start_line: usize,
    pub(super) source: Option<&'a ExcerptSourceSnapshot>,
}

impl<'a> MultiBufferLineCursor<'a> {
    /// 定位到 start 行；之后用 [Self::seek] 向前推进。
    pub fn new(snapshot: &'a MultiBufferSnapshot, start: Line) -> Option<Self> {
        if start.get() >= snapshot.line_count() {
            return None;
        }
        let mut cursor = MultiBufferCursor::new(
            &snapshot.excerpts,
            &snapshot.diff_transforms,
            Sources::Snapshot(&snapshot.excerpt_sources),
        );
        cursor.seek_output_line(start.get(), Bias::Right);
        if cursor.item().is_none() {
            cursor.prev();
        }
        let mut this = Self {
            snapshot,
            cursor,
            line: start,
            at_bytes: 0,
            at_lines: 0,
            output_line_span: 0,
            source_range_start: 0,
            source_range_end: 0,
            source_start_line: 0,
            source: None,
        };
        if !this.refresh() {
            return None;
        }
        Some(this)
    }

    /// 定位到指定行；只支持向前，向后会重建游标。
    pub fn seek(&mut self, target: Line) -> bool {
        if target.get() >= self.snapshot.line_count() {
            return false;
        }
        if target == self.line {
            return true;
        }
        if target.get() < self.line.get() || target.get() < self.at_lines {
            return Self::new(self.snapshot, target).is_some_and(|next| {
                *self = next;
                true
            });
        }
        if target.get() - self.at_lines < self.output_line_span {
            self.line = target;
            return true;
        }
        self.cursor
            .seek_output_line_forward(target.get(), Bias::Right);
        if self.cursor.item().is_none() {
            self.cursor.prev();
        }
        if !self.refresh() {
            return false;
        }
        self.line = target;
        true
    }

    /// 当前行的内容范围：(组合行内容起点, 内容字节长度)，不含行尾换行符。
    ///
    /// 一行可以跨越多个输出变换；变换边界不截断渲染读取范围。
    pub fn line_content_range(&self) -> Option<(usize, usize)> {
        // 没有 excerpt 的组合文档仍有一行；它没有源映射，内容范围为空。
        let Some(source) = self.source else {
            return Some((0, 0));
        };
        let offset = self.line.get().checked_sub(self.at_lines)?;
        let source_line = Line::new(self.source_start_line + offset);
        let content = source.text.line_content(source_line, None).ok()?;
        let text_range = content.text_range();
        let start = text_range.start().get().max(self.source_range_start);
        let end = text_range.end().get().min(self.source_range_end);
        let start = start.min(end);
        let output_start = self.at_bytes + start - self.source_range_start;
        let mut output_end = self.at_bytes + end - self.source_range_start;
        let (region, _) = self.cursor.item()?;
        if end == self.source_range_end && !region.adds_newline {
            let mut cursor = self.cursor.clone();
            cursor.next();
            while let Some((region, _)) = cursor.item() {
                let at = cursor.start();
                if at.lines > self.line.get() {
                    break;
                }
                let source = self.snapshot.source_snapshot(region.source_index)?;
                let source_line = Line::new(region.source_start_line + self.line.get() - at.lines);
                let content = source
                    .text
                    .line_content(source_line, None)
                    .ok()?
                    .text_range();
                let end = content.end().min(region.source_range.end());
                output_end = at.bytes + end.get() - region.source_range.start().get();
                if end < region.source_range.end() || region.adds_newline {
                    break;
                }
                cursor.next();
            }
        }
        Some((output_start, output_end - output_start))
    }

    /// 当前组合行所属的 excerpt；显示层按行消费时复用同一个映射游标。
    pub fn excerpt_snapshot(&self) -> Option<ExcerptSnapshot> {
        let (excerpt, _) = self.cursor.item()?;
        Some(excerpt.to_snapshot(self.cursor.start().clone()))
    }

    /// 当前行的差异状态与文本从同一个组合变换节点读取。
    pub fn diff_row_status(&self) -> Option<DiffRowStatus> {
        let (region, transform) = self.cursor.item()?;
        let at = self.cursor.start();
        let info = transform.hunks().iter().find(|info| {
            matches!(
                info.side,
                DiffTransformHunkSide::Content | DiffTransformHunkSide::Old
            )
        })?;
        let (line_start, _) = self.line_content_range()?;
        if line_start >= at.bytes + region.output_text_summary().len {
            return None;
        }
        let kind = match info.side {
            DiffTransformHunkSide::Old => DiffHunkKind::Deleted,
            DiffTransformHunkSide::Content
                if info.kind == DiffHunkKind::Modified && info.expanded =>
            {
                DiffHunkKind::Added
            }
            DiffTransformHunkSide::Content => info.kind,
            DiffTransformHunkSide::BoundaryStart => return None,
        };
        Some(DiffRowStatus {
            kind,
            staging: info.staging,
            expanded: info.expanded,
        })
    }

    /// 当前行内容起点的源映射；复用行游标的位置，不重新定位组合树。
    pub fn source(&self) -> Option<MultiBufferSource<'a>> {
        let (output_start, _) = self.line_content_range()?;
        let mapping = self.cursor.mapping()?;
        MultiBufferSource::for_content_offset(
            self.snapshot,
            mapping,
            MultiBufferOffset::new(output_start),
        )
    }

    /// 当前组合行在所属源片段中的行首缩进；只读取行首到首个非空白字节。
    pub(super) fn line_indent(&self) -> Option<LineIndent> {
        let (output_start, output_len) = self.line_content_range()?;
        let mapping = self.cursor.mapping()?;
        let source = MultiBufferSource::for_content_offset(
            self.snapshot,
            mapping,
            MultiBufferOffset::new(output_start),
        )?;
        let range = source.source_range_with_len(output_len);
        Some(
            source
                .text()
                .line_indent_in_range(range.start(), range.end())
                .expect("MultiBufferSource 裁剪后的源范围必须有效"),
        )
    }

    pub(super) fn refresh(&mut self) -> bool {
        let (source_index, at_bytes, at_lines, span, range_start, range_end, source_start_line) = {
            let Some((excerpt, _)) = self.cursor.item() else {
                return self.snapshot.len_bytes() == MultiBufferOffset::ZERO;
            };
            let at = self.cursor.start();
            let range = excerpt.source_range.range();
            (
                excerpt.source_index,
                at.bytes,
                at.lines,
                excerpt.text_summary.lines + usize::from(excerpt.adds_newline),
                range.start().get(),
                range.end().get(),
                excerpt.source_start_line,
            )
        };
        let Some(source) = self.snapshot.source_snapshot(source_index) else {
            return false;
        };
        self.at_bytes = at_bytes;
        self.at_lines = at_lines;
        self.output_line_span = span;
        self.source_range_start = range_start;
        self.source_range_end = range_end;
        self.source_start_line = source_start_line;
        self.source = Some(source);
        true
    }
}

/// 遍历本次输出编辑覆盖的源区域；节点拆分与合并不改变编辑语义。
pub(super) fn mappings_in_output_range(
    excerpts: &SumTree<Excerpt>,
    tree: &SumTree<DiffTransform>,
    sources: Sources<'_>,
    start: ExcerptMapping,
    end: ByteOffset,
) -> Vec<ExcerptMapping> {
    let mut cursor = MultiBufferCursor::new(excerpts, tree, sources);
    cursor.seek(
        ByteOffset::new(start.output_range.start().get()),
        Bias::Right,
    );
    let mut mappings = Vec::new();
    while cursor.item().is_some() {
        let mapping = cursor.mapping().expect("输出区域必须有对应源映射");
        if !mappings.is_empty() && mapping.output_range.start().get() >= end.get() {
            break;
        }
        let done = mapping.output_range.end().get() >= end.get();
        mappings.push(mapping);
        if done {
            break;
        }
        cursor.next();
    }
    if mappings.is_empty() {
        mappings.push(start);
    }
    mappings
}

/// 用 `entries` 替换输入 excerpts 树上 `path` 区间的全部 item；其余路径的子树原样保留。
///
/// item 不存储绝对输出坐标，因此 splice 不需要触碰下游 item。
/// 读取一个源范围的长度和换行摘要，不构造组合字符串。
pub(super) fn snapshot_range_is_valid(text: &Snapshot, range: TextRange) -> bool {
    let len = text.len_bytes();
    range.start() <= range.end()
        && range.end() <= len
        && (range.start() == len || text.chunk_at_byte(range.start()).is_ok())
        && (range.end() == len || text.chunk_at_byte(range.end()).is_ok())
}

pub(super) fn snapshot_range_summary(
    text: &Snapshot,
    range: TextRange,
) -> Option<(MBTextSummary, bool)> {
    if !snapshot_range_is_valid(text, range) {
        return None;
    }
    if range.start() == range.end() {
        return Some((MBTextSummary::default(), false));
    }
    // 宽字段与计数字段统一由源快照的行宽摘要索引给出（O(log n)，只重测首尾不完整行）；
    // 不再分别差分字符、UTF-16 与行数，保证同一范围只有一份语义来源。
    let summary = text.text_summary_for_range(range).ok()?;
    let ends_with_newline = text
        .slice_byte_range(
            ByteOffset::new(range.end().get().saturating_sub(1)),
            range.end(),
        )
        .is_ok_and(|text| text.as_str() == "\n");
    Some((
        MBTextSummary {
            len: summary.len,
            chars: summary.chars,
            len_utf16: summary.len_utf16,
            lines: summary.lines,
            first_line_chars: summary.first_line_chars,
            // 字节列不在行宽摘要索引中；单行范围的长度就是最后一行的字节列。
            last_line_len: if summary.lines == 0 {
                range.len()
            } else {
                text.byte_to_point(range.end()).ok()?.1
            },
            last_line_chars: summary.last_line_chars,
            longest_row: summary.longest_row,
            longest_row_chars: summary.longest_row_chars,
        },
        ends_with_newline,
    ))
}

/// 两个同坐标空间摘要前缀之间的可减计数。
///
/// 只计算字节、Unicode scalar、UTF-16 与行相关维度；
/// 最长行等 max 维度不可减，调用方必须从区域源范围摘要取得，因此这里不填充这些字段。
pub(super) fn counts_between(start: MBTextSummary, end: MBTextSummary) -> MBTextSummary {
    MBTextSummary {
        len: end.len - start.len,
        chars: end.chars - start.chars,
        len_utf16: end.len_utf16 - start.len_utf16,
        lines: end.lines - start.lines,
        last_line_len: if end.lines == start.lines {
            end.last_line_len - start.last_line_len
        } else {
            end.last_line_len
        },
        last_line_chars: if end.lines == start.lines {
            end.last_line_chars - start.last_line_chars
        } else {
            end.last_line_chars
        },
        ..MBTextSummary::default()
    }
}

/// 输入 excerpts 拼接文本中左闭右开区间的完整摘要。
///
/// 每个 excerpt 的内容区间只测量与查询区间相交的部分，结构分隔换行按边界补入；
/// 端点落在片段内部时回到源快照聚合，因此最长行等 max 维度不会丢失。
pub(super) fn input_range_summary<S: SourceTexts + ?Sized>(
    excerpts: &SumTree<Excerpt>,
    sources: &S,
    start: ExcerptOffset,
    end: ExcerptOffset,
) -> MBTextSummary {
    let mut summary = MBTextSummary::default();
    if start.get() >= end.get() {
        return summary;
    }
    let mut cursor = excerpts.cursor::<ExcerptSummary>(());
    cursor.seek(&start, Bias::Right);
    if let Some(excerpt) = cursor.item() {
        let excerpt_start = cursor.start().text.len;
        if start.get() > excerpt_start {
            let excerpt_end = excerpt_start + excerpt.output_text_summary().len;
            summary += partial_excerpt_summary(
                excerpt,
                excerpt_start,
                start.get(),
                end.get().min(excerpt_end),
                sources,
            );
            if end.get() <= excerpt_end {
                return summary;
            }
            cursor.next();
        }
    }
    if end.get() == excerpts.summary().text.len {
        summary += cursor.suffix().summary().text;
        return summary;
    }
    let mut end_cursor = excerpts.cursor::<ExcerptSummary>(());
    end_cursor.seek(&end, Bias::Right);
    let end_index = end_cursor.start().count;
    if cursor.start().count < end_index {
        summary += cursor
            .slice(&ExcerptIndex(end_index), Bias::Right)
            .summary()
            .text;
    }
    if let Some(excerpt) = end_cursor.item() {
        let excerpt_start = end_cursor.start().text.len;
        if end.get() > excerpt_start {
            summary +=
                partial_excerpt_summary(excerpt, excerpt_start, excerpt_start, end.get(), sources);
        }
    }
    summary
}

pub(super) fn partial_excerpt_summary<S: SourceTexts + ?Sized>(
    excerpt: &Excerpt,
    excerpt_start: usize,
    from: usize,
    to: usize,
    sources: &S,
) -> MBTextSummary {
    let mut summary = MBTextSummary::default();
    let content_end = excerpt_start + excerpt.text_summary.len;
    let content_to = to.min(content_end);
    if from < content_to {
        let source = sources
            .source_text(excerpt.source_index)
            .expect("输入范围必须属于源快照");
        let byte_start = excerpt.source_range.start().get() + (from - excerpt_start);
        let byte_end = excerpt.source_range.start().get() + (content_to - excerpt_start);
        summary += snapshot_range_summary(
            source,
            TextRange::new(ByteOffset::new(byte_start), ByteOffset::new(byte_end))
                .expect("输入子范围必须正序"),
        )
        .expect("输入子范围必须属于源快照")
        .0;
    }
    if to > content_end {
        summary += MBTextSummary::newline();
    }
    summary
}

/// 按源重建 capture 映射（源局部 capture index → 组合全局 index）。
pub(super) fn rebuild_capture_table(sources: &mut [ExcerptSource]) -> Arc<[Arc<str>]> {
    let mut capture_names = Vec::<Arc<str>>::new();
    let mut capture_indices = HashMap::<Arc<str>, u32>::new();
    for source in sources {
        source.capture_map = source
            .syntax
            .capture_names()
            .iter()
            .map(|name| {
                if let Some(index) = capture_indices.get(name) {
                    *index
                } else {
                    let index = capture_names.len() as u32;
                    capture_names.push(Arc::clone(name));
                    capture_indices.insert(Arc::clone(name), index);
                    index
                }
            })
            .collect();
    }
    Arc::from(capture_names)
}

/// 仅为新增源扩展组合 capture 表，保留已有源的 capture 索引。
pub(super) fn extend_capture_table(
    sources: &mut [ExcerptSource],
    first_new_source: usize,
    capture_names: &mut Vec<Arc<str>>,
) {
    let mut capture_indices = capture_names
        .iter()
        .enumerate()
        .map(|(index, name)| (Arc::clone(name), index as u32))
        .collect::<HashMap<_, _>>();
    for source in &mut sources[first_new_source..] {
        source.capture_map = source
            .syntax
            .capture_names()
            .iter()
            .map(|name| {
                if let Some(index) = capture_indices.get(name) {
                    *index
                } else {
                    let index = capture_names.len() as u32;
                    capture_names.push(Arc::clone(name));
                    capture_indices.insert(Arc::clone(name), index);
                    index
                }
            })
            .collect();
    }
}
