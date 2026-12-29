//! `MultiBuffer` 的 excerpt 增删、路径装配与结构同步。

use super::{
    diff_transform_sync::{DiffChangeKind, InputEdit, OutputEdit},
    *,
};

impl SourceRegistration {
    fn into_source(self, cx: &App) -> ExcerptSource {
        let buffer = self.entity.read(cx);
        let snapshot = buffer.snapshot();
        ExcerptSource {
            file_path: buffer.file_path().unwrap_or_default(),
            buffer_id: buffer.buffer_id(),
            entity: self.entity,
            path: self.path,
            project_scoped: self.project_path.is_some(),
            project_path: self.project_path,
            settings: snapshot_settings(&snapshot),
            text: snapshot.text,
            syntax: snapshot.syntax,
            highlight_cache: snapshot.highlight_cache,
            capture_map: Arc::from([]),
            is_dirty: snapshot.is_dirty,
        }
    }
}

impl MultiBuffer {
    /// 整篇重建组合文档的内部入口；只供 diff 投影重建与 clear 使用。
    ///
    /// 顺序权威归 MultiBuffer：内部按 PathKey 稳定排序后建树，调用方传入顺序不进入文档语义。
    pub(super) fn replace_all_excerpts(
        &mut self,
        excerpts: Vec<ExcerptRange>,
        cx: &mut Context<Self>,
    ) {
        self.assert_no_active_transaction("MultiBuffer::replace_all_excerpts");
        self.mark_source_topology_changed();
        self.state.topology_version = self.state.topology_version.wrapping_add(1);
        let mut registrations = Vec::new();
        let mut indices = HashMap::new();
        let mut prepared = Vec::with_capacity(excerpts.len());
        for excerpt in excerpts {
            let path = excerpt.path_key(&self.path_order, cx);
            if let Entry::Vacant(entry) = indices.entry(excerpt.source.entity_id()) {
                entry.insert(registrations.len());
                registrations.push(SourceRegistration {
                    entity: excerpt.source.clone(),
                    path: path.clone(),
                    project_path: excerpt.project_path.clone(),
                });
            }
            prepared.push((path, excerpt));
        }
        // 仅用作删除侧基线的源共享语法元数据，文本增量由 BufferDiff 推进。
        let text_source_count = registrations.len();
        for file in &self.diffs {
            if let Some(base) = file.diff.read(cx).base_source()
                && let Entry::Vacant(entry) = indices.entry(base.entity_id())
            {
                entry.insert(registrations.len());
                registrations.push(SourceRegistration {
                    entity: base.clone(),
                    path: path_key_for_source(base.read(cx), &self.path_order),
                    project_path: None,
                });
            }
        }
        // 结构重建只替换拓扑：仍存活的源复用已有连接，不为一次重排重建全部订阅。
        let mut previous_subscriptions = self
            .state
            .source_subscriptions
            .drain(..)
            .map(|subscription| (subscription.source.entity_id(), subscription))
            .collect::<HashMap<_, _>>();
        let mut sources = Vec::with_capacity(registrations.len());
        self.state.source_subscriptions.reserve(registrations.len());
        for (index, registration) in registrations.into_iter().enumerate() {
            let source_id = registration.entity.entity_id();
            let track_text = index < text_source_count;
            let subscription = if let Some(subscription) = previous_subscriptions.remove(&source_id)
                && subscription.text.is_some() == track_text
            {
                // 新 excerpts 已采用当前源快照；
                // 丢弃复用订阅里已被快照吸收的待消费编辑，否则下一帧会按旧版本重放同一批编辑。
                if let Some(text) = &subscription.text {
                    text.consume();
                }
                subscription
            } else {
                Self::subscribe_source(registration.entity.clone(), track_text, cx)
            };
            self.state.source_subscriptions.push(subscription);
            sources.push(registration.into_source(cx));
        }
        self.state.capture_names = rebuild_capture_table(&mut sources);
        self.state.sources = sources;
        self.state.source_indices = indices;
        prepared.sort_by(|a, b| Ord::cmp(&a.0, &b.0));
        let entries = self.build_entries_for_excerpts(prepared, false);
        self.state.excerpts = SumTree::from_iter(entries, ());
        let output = self.rebuild_all_diff_transforms(cx);
        self.publish_projection_edits(output);
        self.emit_projection_changed(cx);
    }

    /// 只在有效片段之间插入结构换行，源文本自带的换行原样保留。
    fn build_entries_for_excerpts(
        &mut self,
        excerpts: impl IntoIterator<Item = (PathKey, ExcerptRange)>,
        has_suffix: bool,
    ) -> Vec<Excerpt> {
        self.build_entries_for_excerpts_inner(&mut excerpts.into_iter(), has_suffix)
    }

    fn build_entries_for_excerpts_inner(
        &mut self,
        excerpts: &mut dyn Iterator<Item = (PathKey, ExcerptRange)>,
        has_suffix: bool,
    ) -> Vec<Excerpt> {
        let mut entries = Vec::with_capacity(excerpts.size_hint().0);
        for (path, excerpt) in excerpts {
            let source_id = excerpt.source.entity_id();
            let source_index = self.state.source_indices[&source_id];
            let source = &self.state.sources[source_index];
            let Ok(text_summary) = source.text.text_summary_for_range(excerpt.source_range) else {
                continue;
            };
            let path_index = intern_path(
                &mut self.state.path_keys,
                &mut self.state.path_key_indices,
                &path,
            );
            entries.push(Excerpt {
                display_path: excerpt.display_path.unwrap_or_else(|| path.clone()),
                path,
                path_index,
                file_path: source.file_path.clone(),
                buffer_id: source.buffer_id,
                source_range: ExcerptContext::new(&source.text, excerpt.source_range, false),
                source_start_line: source
                    .text
                    .byte_to_line(excerpt.source_range.start())
                    .expect("已测量的片段起点必须有效")
                    .get(),
                text_summary,
                adds_newline: true,
                match_ranges: Arc::from(excerpt.match_ranges),
                source_index,
                source_id: Some(source_id),
                editable: excerpt.editable,
            });
        }
        if let Some(last) = entries.last_mut() {
            last.adds_newline = has_suffix;
        }
        entries
    }

    /// 源编辑只推进逻辑 excerpt 的 Anchor、内容摘要与匹配范围。
    /// 分隔换行的生命周期由 excerpt 插入、移除维护。
    pub(super) fn splice_source_path(
        &mut self,
        source_id: EntityId,
        source_position_map: &PositionMap,
        expanded_excerpts: Option<&HashSet<usize>>,
        _cx: &App,
    ) -> SourceEditRecords {
        let source_index = self.state.source_indices[&source_id];
        let source = &self.state.sources[source_index];
        let path = source.path.clone();
        let mut cursor = self.state.excerpts.cursor::<ExcerptSummary>(());
        let mut next = cursor.slice(&path, Bias::Left);
        let start_index = cursor.start().count;
        let mut old_input = cursor.start().text.len;
        let mut new_input = old_input;
        let removed = cursor.slice(&path, Bias::Right);
        let suffix = cursor.suffix();
        drop(cursor);
        let source_count = removed
            .iter()
            .filter(|entry| entry.source_id == Some(source_id))
            .count();
        let mut source_position = 0;
        let mut records = SourceEditRecords::default();
        let entries = removed
            .iter()
            .enumerate()
            .map(|(local, original)| {
                let mut entry = original.clone();
                if entry.source_id == Some(source_id) {
                    records.old.push(SourceExcerptRecord {
                        input_offset: ExcerptOffset::new(old_input),
                        source_range: entry.source_range.range(),
                    });
                    source_position += 1;
                    let (start_affinity, end_affinity) = match expanded_excerpts {
                        None => (
                            Affinity::Before,
                            if entry.source_range.is_empty() || source_position == source_count {
                                Affinity::After
                            } else {
                                Affinity::Before
                            },
                        ),
                        Some(expanded) if expanded.contains(&(start_index + local)) => {
                            (Affinity::Before, Affinity::After)
                        }
                        Some(_) => (Affinity::After, Affinity::Before),
                    };
                    entry.source_range = entry
                        .source_range
                        .mapped(&source.text, start_affinity, end_affinity)
                        .expect("源编辑必须属于 excerpt 的版本链");
                    entry.match_ranges = entry
                        .match_ranges
                        .iter()
                        .map(|range| {
                            source_position_map
                                .map_old_range_with_stickiness(*range, Stickiness::Never)
                                .value()
                        })
                        .collect::<Vec<_>>()
                        .into();
                    entry.text_summary = source
                        .text
                        .text_summary_for_range(entry.source_range.range())
                        .expect("推进后的 excerpt 范围必须有效");
                    entry.source_start_line = source
                        .text
                        .byte_to_line(entry.source_range.start())
                        .expect("excerpt 起点必须属于源快照")
                        .get();
                    records.new.push(SourceExcerptRecord {
                        input_offset: ExcerptOffset::new(new_input),
                        source_range: entry.source_range.range(),
                    });
                }
                old_input += original.output_text_summary().len;
                new_input += entry.output_text_summary().len;
                entry
            })
            .collect::<Vec<_>>();
        next.extend(entries, ());
        next.append(suffix, ());
        self.state.excerpts = next;
        records
    }

    /// 显式替换一个路径的逻辑 excerpts，并把结构编辑交给统一变换同步器。
    fn splice_excerpt_entries(
        &mut self,
        path: &PathKey,
        entries: Vec<Excerpt>,
        cx: &App,
    ) -> Vec<OutputEdit> {
        let before = self.state.excerpts.clone();
        let mut cursor = before.cursor::<ExcerptSummary>(());
        let mut next = cursor.slice(path, Bias::Left);
        let old_start = cursor.start().text.len;
        cursor.seek(path, Bias::Right);
        let old_end = cursor.start().text.len;
        let suffix = cursor.suffix();
        drop(cursor);
        next.extend(entries, ());
        next.append(suffix, ());
        let mut separator_edits = Vec::new();
        let old_tail = before.last();
        // 追加路径时，原文档尾获得一个结构分隔符。
        if let Some(old_tail) = old_tail
            && old_tail.path < *path
            && next.summary().count > before.summary().count
        {
            let mut cursor = next.cursor::<ExcerptSummary>(());
            let mut prefix = cursor.slice(&old_tail.path, Bias::Left);
            let mut previous_path = cursor.slice(&old_tail.path, Bias::Right);
            let input_start = prefix.summary().text.len;
            let footer_start = input_start + previous_path.summary().text.len;
            let suffix = cursor.suffix();
            drop(cursor);
            previous_path.update_last(|entry| entry.adds_newline = true, ());
            prefix.append(previous_path, ());
            prefix.append(suffix, ());
            next = prefix;
            separator_edits.push(InputEdit::new(
                footer_start..footer_start,
                footer_start..footer_start + 1,
            ));
        }
        // 移除尾路径时，新的文档尾释放原有分隔符。
        if next.last().is_some_and(|entry| entry.adds_newline) {
            let old_footer = before.summary().text.len - (old_end - old_start) - 1;
            let new_footer = next.summary().text.len - 1;
            next.update_last(|entry| entry.adds_newline = false, ());
            separator_edits.push(InputEdit::new(
                old_footer..old_footer + 1,
                new_footer..new_footer,
            ));
        }
        self.state.excerpts = next;
        let mut cursor = self.state.excerpts.cursor::<ExcerptSummary>(());
        cursor.seek(path, Bias::Left);
        let new_start = cursor.start().text.len;
        cursor.seek(path, Bias::Right);
        let new_end = cursor.start().text.len;
        drop(cursor);
        separator_edits.push(InputEdit::new(old_start..old_end, new_start..new_end));
        self.sync_diff_transforms(
            separator_edits,
            DiffChangeKind::ExcerptsChanged(&before),
            cx,
        )
    }

    fn match_ranges_for_path(&self, path: &PathKey) -> Vec<TextRange> {
        self.project_match_ranges(Some(path))
            .into_iter()
            .map(|range| {
                TextRange::new(range.start().into(), range.end().into()).expect("匹配范围必须正序")
            })
            .collect()
    }

    pub(super) fn project_match_ranges(&self, path: Option<&PathKey>) -> Vec<MultiBufferRange> {
        let mut ranges = Vec::new();
        let mut cursor = MultiBufferCursor::new(
            &self.state.excerpts,
            &self.state.diff_transforms,
            Sources::Workspace(self.state.sources.as_slice()),
        );
        if let Some(path) = path {
            cursor.seek_path(path, Bias::Left);
        } else {
            cursor.seek(ByteOffset::ZERO, Bias::Right);
        }
        while let Some((excerpt, _)) = cursor.item() {
            if path.is_some_and(|path| excerpt.path != *path) {
                break;
            }
            let mapping = excerpt.to_mapping(cursor.start());
            let output_start = mapping.output_range.start().get();
            let source_start = mapping.source_range.start().get();
            for matched in mapping.match_ranges.iter() {
                if matched.start() < mapping.source_range.start()
                    || matched.end() > mapping.source_range.end()
                {
                    continue;
                }
                let start = output_start + matched.start().get() - source_start;
                let end = output_start + matched.end().get() - source_start;
                if let Ok(range) = MultiBufferRange::new(
                    MultiBufferOffset::new(start),
                    MultiBufferOffset::new(end),
                ) {
                    ranges.push(range);
                }
            }
            cursor.next();
        }
        ranges
    }

    /// 移除指定源路径的全部 excerpts；其余片段的组合坐标自动顺延。
    ///
    /// 只重算映射与匹配范围，不重建源订阅；路径不存在时返回 false。
    pub fn remove_excerpts_for_path(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let path_key = PathKey::with_order(path.to_path_buf(), &self.path_order);
        let removed = {
            let mut cursor = MultiBufferCursor::new(
                &self.state.excerpts,
                &self.state.diff_transforms,
                Sources::Workspace(self.state.sources.as_slice()),
            );
            cursor.seek_path(&path_key, Bias::Left);
            cursor
                .item()
                .is_some_and(|(entry, _)| entry.path == path_key)
        };
        if !removed {
            return false;
        }
        self.state.topology_version = self.state.topology_version.wrapping_add(1);
        let output = self.splice_excerpt_entries(&path_key, Vec::new(), cx);
        self.publish_projection_edits(output);
        self.emit_projection_changed(cx);
        true
    }

    /// 注册尚未跟踪的源：文本/语法快照、变更订阅与捕获表；返回新增源的起始索引。
    pub(super) fn register_sources(
        &mut self,
        new_sources: Vec<SourceRegistration>,
        subscribe_ids: &HashSet<EntityId>,
        cx: &mut Context<Self>,
    ) -> usize {
        let first_new_source = self.state.sources.len();
        if new_sources.is_empty() {
            return first_new_source;
        }
        self.mark_source_topology_changed();
        for registration in new_sources {
            let id = registration.entity.entity_id();
            let subscription = Self::subscribe_source(
                registration.entity.clone(),
                subscribe_ids.contains(&id),
                cx,
            );
            self.state.source_subscriptions.push(subscription);
            self.state
                .source_indices
                .insert(id, self.state.sources.len());
            self.state.sources.push(registration.into_source(cx));
        }
        let mut capture_names = self.state.capture_names.iter().cloned().collect::<Vec<_>>();
        extend_capture_table(
            &mut self.state.sources,
            first_new_source,
            &mut capture_names,
        );
        self.state.capture_names = Arc::from(capture_names);
        first_new_source
    }

    /// 用给定 excerpts 替换其源路径现有的全部 excerpts（按路径有序插入）。
    ///
    /// 路径由片段的 ProjectPath 身份或源 file_path 确定；同一调用内的片段必须属于同一路径。
    /// 新增源自动注册，其余路径的片段与其组合坐标保持不变。
    ///
    /// 返回该路径新片段在输出坐标中的匹配范围；调用方据此更新搜索高亮。
    pub fn set_excerpts_for_path(
        &mut self,
        excerpts: Vec<ExcerptRange>,
        cx: &mut Context<Self>,
    ) -> Vec<TextRange> {
        self.assert_no_active_transaction("MultiBuffer::set_excerpts_for_path");
        self.sync_pending_sources(cx);
        if excerpts.is_empty() {
            return Vec::new();
        }
        let mut new_sources = Vec::new();
        let mut subscribe_ids = HashSet::new();
        let path = excerpts[0].path_key(&self.path_order, cx);
        for excerpt in &excerpts {
            debug_assert_eq!(
                excerpt.path_key(&self.path_order, cx),
                path,
                "set_excerpts_for_path 的片段必须属于同一路径"
            );
            let source_id = excerpt.source.entity_id();
            if subscribe_ids.insert(source_id)
                && !self.state.source_indices.contains_key(&source_id)
            {
                new_sources.push(SourceRegistration {
                    entity: excerpt.source.clone(),
                    path: path.clone(),
                    project_path: excerpt.project_path.clone(),
                });
            }
        }
        self.register_sources(new_sources, &subscribe_ids, cx);
        self.apply_excerpts_for_path(path, excerpts, cx)
    }

    /// 按路径顺序把多个新文件追加到组合文档，并以一次结构增量发布。
    /// 调用方必须保证新路径严格位于现有路径之后；返回范围可直接追加到搜索装饰。
    pub fn append_excerpts_for_paths(
        &mut self,
        paths: Vec<Vec<ExcerptRange>>,
        cx: &mut Context<Self>,
    ) -> AppendedExcerpts {
        self.assert_no_active_transaction("MultiBuffer::append_excerpts_for_paths");
        self.sync_pending_sources(cx);
        let before = self.state.excerpts.clone();
        let base_version = self.state.projection_version;
        let mut previous_path = self.state.excerpts.last().map(|entry| entry.path.clone());
        let mut new_sources = Vec::new();
        let mut subscribe_ids = HashSet::new();
        let mut flattened = Vec::new();
        let mut paths_to_project = Vec::with_capacity(paths.len());
        for group in paths {
            let first = group.first().expect("追加的文件必须包含片段");
            let path = first.path_key(&self.path_order, cx);
            assert!(
                previous_path
                    .as_ref()
                    .is_none_or(|previous| previous < &path),
                "追加路径必须按组合文档路径顺序严格递增"
            );
            assert!(
                group
                    .iter()
                    .all(|excerpt| excerpt.path_key(&self.path_order, cx) == path),
                "同一组片段必须属于同一路径"
            );
            previous_path = Some(path.clone());
            for excerpt in group {
                let source_id = excerpt.source.entity_id();
                if subscribe_ids.insert(source_id)
                    && !self.state.source_indices.contains_key(&source_id)
                {
                    new_sources.push(SourceRegistration {
                        entity: excerpt.source.clone(),
                        path: path.clone(),
                        project_path: excerpt.project_path.clone(),
                    });
                }
                flattened.push((path.clone(), excerpt));
            }
            paths_to_project.push(path);
        }
        self.register_sources(new_sources, &subscribe_ids, cx);
        let entries = self.build_entries_for_excerpts(flattened, false);
        if entries.is_empty() {
            return AppendedExcerpts {
                base_version,
                version: base_version,
                match_ranges: Vec::new(),
            };
        }
        self.state.topology_version = self.state.topology_version.wrapping_add(1);
        let old_len = before.summary().text.len;
        let mut next = before.clone();
        if next.last().is_some() {
            next.update_last(|entry| entry.adds_newline = true, ());
        }
        next.extend(entries, ());
        let new_len = next.summary().text.len;
        self.state.excerpts = next;
        let output = self.sync_diff_transforms(
            vec![InputEdit::new(old_len..old_len, old_len..new_len)],
            DiffChangeKind::ExcerptsChanged(&before),
            cx,
        );
        self.publish_projection_edits(output);
        if self.projection_sync.is_none() {
            cx.emit(MultiBufferEvent::ProjectionAppended);
            cx.notify();
        }
        let match_ranges = paths_to_project
            .iter()
            .flat_map(|path| self.project_match_ranges(Some(path)))
            .collect::<Vec<_>>();
        AppendedExcerpts {
            base_version,
            version: self.state.projection_version,
            match_ranges,
        }
    }

    /// 用给定片段替换某路径的 excerpts，保持其余路径不变并维持路径升序。
    fn apply_excerpts_for_path(
        &mut self,
        path: PathKey,
        excerpts: Vec<ExcerptRange>,
        cx: &mut Context<Self>,
    ) -> Vec<TextRange> {
        self.state.topology_version = self.state.topology_version.wrapping_add(1);
        let has_suffix = self
            .state
            .excerpts
            .last()
            .is_some_and(|last| last.path > path);
        let entries = self.build_entries_for_excerpts(
            excerpts.into_iter().map(|excerpt| (path.clone(), excerpt)),
            has_suffix,
        );
        let output = self.splice_excerpt_entries(&path, entries, cx);
        let match_ranges = self.match_ranges_for_path(&path);
        self.publish_projection_edits(output);
        self.emit_projection_changed(cx);
        match_ranges
    }
}
