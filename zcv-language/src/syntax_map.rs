use std::{
    collections::{HashMap, HashSet},
    mem,
    ops::{ControlFlow, Range},
    path::Path,
    sync::{Arc, OnceLock},
    thread,
};

use tree_sitter::StreamingIterator;
use zcv_text::{
    Anchor, BufferVersion, ByteOffset, Snapshot, TextChangeBatch, TextRange, WordBoundaryPolicy,
};

use crate::{
    InputScope, Language,
    registry::LanguageRegistry,
    tree_sitter_utils::{
        IncrementalParser, PARSE_TIME_SLICE, ParseCancellation, ParseError, QueryCursorHandle,
        SnapshotTextProvider, drop_offloaded, edit_tree, node_text, parse_tree, ranges_overlap,
    },
};

/// 可增量更新的语法状态。
///
/// `parsed_version` 表示 Tree 真正完成解析的版本；
/// `interpolated_version` 表示旧树已经通过 `InputEdit` 推进到的文本版本。
/// 两者分离后，前台可以立即使用坐标正确的旧树，真正的增量解析则交给后台完成。
pub(crate) struct SyntaxMap {
    registry: Arc<LanguageRegistry>,
    language: Option<Arc<Language>>,
    state: Arc<SyntaxState>,
    parsed_version: BufferVersion,
    interpolated_version: BufferVersion,
    /// 最近一次插值对应的文本快照：推进语法树坐标与折叠范围时作为旧坐标基准。
    interpolated_snapshot: Snapshot,
}

#[derive(Debug, Default)]
struct SyntaxState {
    tree: Option<tree_sitter::Tree>,
    injections: Vec<SyntaxLayer>,
    /// 与注入层同序：同深度截至本项最远的终点，用于光标点查询剪枝。
    injection_max_ends: Vec<Anchor>,
    /// 最近一次解析安装的 capture 全局表（见 `SyntaxSnapshot::rebuild_capture_table`）。
    capture_names: Arc<[Arc<str>]>,
    capture_index_by_language: HashMap<&'static str, Arc<[u32]>>,
}

impl Clone for SyntaxState {
    fn clone(&self) -> Self {
        Self {
            tree: self.tree.clone(),
            injections: self.injections.clone(),
            injection_max_ends: self.injection_max_ends.clone(),
            capture_names: Arc::clone(&self.capture_names),
            capture_index_by_language: self.capture_index_by_language.clone(),
        }
    }
}

impl SyntaxState {
    fn has_trees(&self) -> bool {
        self.tree.is_some() || !self.injections.is_empty()
    }
}

/// 与一个 Buffer 版本绑定的不可变语法快照。
///
/// 语法树、注入层和 capture 表共享同一份不可变负载；
/// 只有插值或解析真正修改语法状态时才通过 `Arc::make_mut` 复制。
#[derive(Clone, Debug)]
pub struct SyntaxSnapshot {
    pub language: Option<Arc<Language>>,
    state: Arc<SyntaxState>,
    /// 语法树真正完成解析的版本；增量解析按它推导编辑区间。
    parsed_version: BufferVersion,
    /// 树坐标已经推进到的文本版本；查询一律以它为有效版本。
    pub version: BufferVersion,
}

impl Drop for SyntaxSnapshot {
    fn drop(&mut self) {
        offload_state_if_last(mem::replace(&mut self.state, empty_syntax_state()));
    }
}

impl Drop for SyntaxMap {
    fn drop(&mut self) {
        offload_state_if_last(mem::replace(&mut self.state, empty_syntax_state()));
    }
}

fn offload_state_if_last(state: Arc<SyntaxState>) {
    if state.has_trees() && Arc::strong_count(&state) == 1 {
        drop_offloaded(state);
    }
}

fn empty_syntax_state() -> Arc<SyntaxState> {
    static EMPTY: OnceLock<Arc<SyntaxState>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(SyntaxState::default())))
}

/// 语法层内容：已解析的注入树，或当前注册表无法解析的待处理注入。
#[derive(Clone, Debug)]
pub(crate) enum SyntaxLayerContent {
    Parsed {
        language: Arc<Language>,
        tree: tree_sitter::Tree,
    },
    /// 注入查询声明了语言名，但注册表中没有对应语言。
    ///
    /// 保留待处理层而不是静默丢弃，使层列表忠实反映注入点；
    /// 范围仍按锚点跟随编辑。
    Pending { language_name: Arc<str> },
}

#[derive(Clone, Debug)]
pub(crate) struct SyntaxLayer {
    pub(crate) depth: u32,
    /// 注入内容在文本中的范围；用锚点保存，跨编辑不手工映射。
    pub(crate) range: Range<Anchor>,
    pub(crate) content: SyntaxLayerContent,
}

impl SyntaxLayer {
    pub(crate) fn language(&self) -> Option<&Arc<Language>> {
        match &self.content {
            SyntaxLayerContent::Parsed { language, .. } => Some(language),
            SyntaxLayerContent::Pending { .. } => None,
        }
    }

    pub(crate) fn language_name(&self) -> &str {
        match &self.content {
            SyntaxLayerContent::Parsed { language, .. } => language.name(),
            SyntaxLayerContent::Pending { language_name } => language_name,
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct InjectionKey {
    depth: u32,
    language: Arc<str>,
    start: usize,
    end: usize,
}

impl InjectionKey {
    fn new(depth: u32, language: &str, range: &Range<usize>) -> Self {
        Self {
            depth,
            language: Arc::from(language),
            start: range.start,
            end: range.end,
        }
    }
}

/// 把当前快照中的字节范围转成吸收边界插入的锚点范围。
fn anchor_range(snapshot: &Snapshot, range: &Range<usize>) -> Option<Range<Anchor>> {
    let text_range =
        TextRange::new(ByteOffset::new(range.start), ByteOffset::new(range.end)).ok()?;
    Some(snapshot.anchor_range_outside(text_range))
}

/// 把层的锚点范围解析到当前快照的字节范围。
fn layer_bytes(snapshot: &Snapshot, layer: &SyntaxLayer) -> Option<Range<usize>> {
    let start = layer.range.start.resolve_in(snapshot).ok()?;
    let end = layer.range.end.resolve_in(snapshot).ok()?;
    Some(start.get()..end.get())
}

struct MaxEndAccumulator {
    current_depth: Option<u32>,
    farthest: usize,
    max_anchor: Option<Anchor>,
    result: Vec<Anchor>,
}

impl MaxEndAccumulator {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            current_depth: None,
            farthest: 0,
            max_anchor: None,
            result: Vec::with_capacity(capacity),
        }
    }

    fn push(&mut self, depth: u32, end: usize, end_anchor: Anchor) {
        if self.current_depth != Some(depth) || end > self.farthest {
            self.current_depth = Some(depth);
            self.farthest = end;
            self.max_anchor = Some(end_anchor);
        }
        self.result
            .push(self.max_anchor.expect("注入层必须存在终点"));
    }

    fn finish(self) -> Vec<Anchor> {
        self.result
    }
}

/// 取同一 Buffer 生命周期内的坐标编辑批次。
///
/// 坐标索引不衰减，插值/解析版本始终落在其覆盖范围内；
/// `None` 说明调用方把别的 Buffer 的快照传了进来，属于不变量破坏，必须显式失败而不是丢弃全部层做全文重跑。
/// 把语法状态（主树与注入层）的坐标从 `old_snapshot` 推进到 `new_snapshot`。
///
/// 返回 `(parsed_version, interpolated_version)`：`SyntaxMap` 与 `SyntaxSnapshot` 共用同一套插值语义，
/// 分别在自己的版本字段上落地。只做 `InputEdit`，不执行真正解析。
fn interpolate_state(
    language: &Option<Arc<Language>>,
    state: &mut Arc<SyntaxState>,
    parsed_version: BufferVersion,
    interpolated_version: BufferVersion,
    old_snapshot: &Snapshot,
    new_snapshot: &Snapshot,
) -> (BufferVersion, BufferVersion) {
    // 同版本重复调用必须保持原树；否则空批次会被当成整体重置。
    if new_snapshot.version() == interpolated_version {
        return (parsed_version, interpolated_version);
    }
    if language.is_none() {
        return (new_snapshot.version(), new_snapshot.version());
    }

    // 增量编辑走不衰减坐标索引：带文本 EditLog 被裁剪后仍可用。
    // 插值版本始终属于当前 Buffer 生命周期，坐标索引必然覆盖；
    // 缺失即不变量失败，不得回退为丢弃全部语法状态并全文重跑。
    let changes = coordinate_edits_or_fail(new_snapshot, interpolated_version);

    let state = Arc::make_mut(state);
    let mut tree = state.tree.take();
    if tree
        .as_mut()
        .is_some_and(|tree| !edit_tree(tree, old_snapshot, new_snapshot, &changes))
        && let Some(old_tree) = tree.take()
    {
        drop_offloaded(old_tree);
    }
    let mut invalid_layers = Vec::new();
    let mut retained = Vec::with_capacity(state.injections.len());
    let mut max_ends = MaxEndAccumulator::with_capacity(state.injections.len());
    for mut layer in mem::take(&mut state.injections) {
        // 锚点自行跟随编辑；范围被删空说明注入点已消失，必须丢弃该层。
        let bytes = layer_bytes(new_snapshot, &layer).filter(|bytes| bytes.start < bytes.end);
        // 已解析层把增量编辑应用到树上；待处理层没有树。
        let tree_ok = match &mut layer.content {
            SyntaxLayerContent::Parsed { tree, .. } => {
                edit_tree(tree, old_snapshot, new_snapshot, &changes)
            }
            SyntaxLayerContent::Pending { .. } => true,
        };
        if let Some(bytes) = bytes
            && tree_ok
        {
            max_ends.push(layer.depth, bytes.end, layer.range.end);
            retained.push(layer);
        } else {
            invalid_layers.push(layer);
        }
    }
    state.injection_max_ends = max_ends.finish();
    state.injections = retained;
    if !invalid_layers.is_empty() {
        drop_offloaded(invalid_layers);
    }

    state.tree = tree;
    (parsed_version, new_snapshot.version())
}

fn coordinate_edits_or_fail(snapshot: &Snapshot, since: BufferVersion) -> TextChangeBatch {
    snapshot.coordinate_edits_since(since).unwrap_or_else(|| {
        panic!(
            "语法快照版本 {since:?} 不在当前 Buffer 的坐标索引覆盖范围内；插值与解析只能在同一个 Buffer 生命周期内推进"
        )
    })
}

impl SyntaxMap {
    pub(crate) fn language(&self) -> Option<&Language> {
        self.language.as_deref()
    }

    /// 当前语言的共享句柄；调用方需要在 `SyntaxMap` 之外持有语言时使用。
    pub(crate) fn language_arc(&self) -> Option<Arc<Language>> {
        self.language.clone()
    }

    pub(crate) fn registry(&self) -> Arc<LanguageRegistry> {
        Arc::clone(&self.registry)
    }

    pub(crate) fn new(registry: Arc<LanguageRegistry>, snapshot: &Snapshot) -> Self {
        Self {
            registry,
            language: None,
            state: empty_syntax_state(),
            parsed_version: snapshot.version(),
            interpolated_version: snapshot.version(),
            interpolated_snapshot: snapshot.clone(),
        }
    }

    pub(crate) fn set_language_for_file(
        &mut self,
        path: &Path,
        first_line: Option<&str>,
        snapshot: &Snapshot,
    ) -> bool {
        self.set_language(self.registry.language_for_file(path, first_line), snapshot)
    }

    pub(crate) fn set_language(
        &mut self,
        language: Option<Arc<Language>>,
        snapshot: &Snapshot,
    ) -> bool {
        let unchanged = match (&self.language, &language) {
            (Some(current), Some(next)) => Arc::ptr_eq(current, next),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return false;
        }
        self.language = language;
        offload_state_if_last(mem::replace(&mut self.state, empty_syntax_state()));
        self.parsed_version = snapshot.version();
        self.interpolated_version = snapshot.version();
        self.interpolated_snapshot = snapshot.clone();
        true
    }

    /// 只把旧树推进到新坐标，不在调用线程执行解析。
    ///
    /// 编辑区间由 `interpolated_version` 与当前快照推导；调用方无需携带订阅批次，
    /// 因此快照读取与 observer 唤醒可以各自幂等推进（对齐 `Buffer::snapshot()`）。
    pub(crate) fn interpolate(&mut self, new_snapshot: &Snapshot) {
        let (parsed_version, interpolated_version) = interpolate_state(
            &self.language,
            &mut self.state,
            self.parsed_version,
            self.interpolated_version,
            &self.interpolated_snapshot,
            new_snapshot,
        );
        self.parsed_version = parsed_version;
        self.interpolated_version = interpolated_version;
        self.interpolated_snapshot = new_snapshot.clone();
    }

    pub(crate) fn snapshot(&self) -> SyntaxSnapshot {
        SyntaxSnapshot {
            language: self.language.clone(),
            state: Arc::clone(&self.state),
            parsed_version: self.parsed_version,
            version: self.interpolated_version,
        }
    }

    /// 安装一份在别处完整派生（已插值 + 已解析）的语法快照。
    ///
    /// 版本或语言与当前文本不一致时拒绝；调用方据此走常规重解析路径。
    pub(crate) fn install_snapshot(&mut self, mut syntax: SyntaxSnapshot, text: &Snapshot) -> bool {
        let same_language = match (&syntax.language, &self.language) {
            (Some(next), Some(current)) => Arc::ptr_eq(next, current),
            (None, None) => true,
            _ => false,
        };
        if syntax.version != text.version() || !same_language {
            return false;
        }
        let parsed_state = mem::replace(&mut syntax.state, empty_syntax_state());
        let old_state = mem::replace(&mut self.state, parsed_state);
        offload_state_if_last(old_state);
        self.parsed_version = syntax.parsed_version;
        self.interpolated_version = syntax.version;
        self.interpolated_snapshot = text.clone();
        true
    }

    pub(crate) fn did_parse(&mut self, mut parsed: SyntaxSnapshot) -> bool {
        let same_language = match (&parsed.language, &self.language) {
            (Some(parsed), Some(current)) => Arc::ptr_eq(parsed, current),
            (None, None) => true,
            _ => false,
        };
        if parsed.version != self.interpolated_version || !same_language {
            return false;
        }
        let parsed_state = mem::replace(&mut parsed.state, empty_syntax_state());
        let old_state = mem::replace(&mut self.state, parsed_state);
        offload_state_if_last(old_state);
        self.parsed_version = parsed.parsed_version;
        true
    }
}

impl SyntaxSnapshot {
    /// 空语法快照（无语言、无树）：语言匹配前或未安装语法时的占位，查询一律返回空。
    pub fn empty(version: BufferVersion) -> Self {
        Self {
            language: None,
            state: empty_syntax_state(),
            parsed_version: version,
            version,
        }
    }

    pub fn version(&self) -> BufferVersion {
        self.version
    }

    /// 当前快照的语法树是否已完成对应文本版本的解析（而非仅插值）。
    pub(crate) fn is_parsed(&self) -> bool {
        self.parsed_version == self.version
    }

    /// 不带位置的全局操作采用宿主语言政策，不以某个假定光标查询作用域。
    pub fn global_word_boundary(&self) -> WordBoundaryPolicy {
        self.language
            .as_ref()
            .map_or_else(WordBoundaryPolicy::default, |language| {
                language.word_boundary()
            })
    }

    /// 文尾的按词操作查看前一个字形所属作用域；普通输入仍按文尾边界查询。
    pub fn word_scope_at<'a>(
        &'a self,
        offset: ByteOffset,
        text: &'a Snapshot,
    ) -> Option<InputScope<'a>> {
        let query_offset = if offset == text.len_bytes() && offset > ByteOffset::ZERO {
            let char_offset = text.byte_to_char(offset).ok()?;
            let previous = text.previous_grapheme_boundary(char_offset).ok()?;
            text.char_to_byte(previous).ok()?
        } else {
            offset
        };
        self.input_scope_at(query_offset, text)
    }

    /// 光标位置选中的最深语法层。
    ///
    /// 注入层优先；同深度取节点更窄的层。空查询按点包含语义，与 `input_scope_at` 共用同一选择规则，避免两处口径分叉。
    pub(crate) fn selected_layer_at<'a>(
        &'a self,
        offset: usize,
        text: &'a Snapshot,
    ) -> Option<SyntaxLayerRef<'a>> {
        let mut selected: Option<(usize, u32, SyntaxLayerRef<'a>)> = None;
        if let (Some(language), Some(tree)) = (&self.language, &self.state.tree) {
            consider_layer(
                &mut selected,
                SyntaxLayerRef {
                    language,
                    tree,
                    depth: 0,
                },
                offset,
            );
        }
        // 注入层按 (深度, 起点) 排序；前缀最大终点剪除不可能覆盖光标的层。
        let layers = &self.state.injections;
        let max_ends = &self.state.injection_max_ends;
        let max_depth = layers.last().map_or(0, |layer| layer.depth);
        for depth in 1..=max_depth {
            let first = layers.partition_point(|layer| layer.depth < depth);
            let end = layers.partition_point(|layer| layer.depth <= depth);
            let at_depth = &layers[first..end];
            let insertion = at_depth.partition_point(|layer| {
                layer_bytes(text, layer)
                    .expect("同版本注入层的 Anchor 必须可解析")
                    .start
                    <= offset
            });
            let mut index = insertion;
            while let Some(previous) = index.checked_sub(1) {
                let farthest = max_ends[first + previous]
                    .resolve_in(text)
                    .expect("同版本注入索引的 Anchor 必须可解析")
                    .get();
                if farthest <= offset {
                    break;
                }
                if let Some(layer) =
                    resolved_layer_ref(text, &at_depth[previous], &(offset..offset))
                {
                    consider_layer(&mut selected, layer, offset);
                }
                index = previous;
            }
        }
        selected.map(|(_, _, layer)| layer)
    }

    /// 在同版本快照上按注入深度与最窄语法节点解析光标输入政策。
    /// 捕获只查询光标附近；普通捕获不含端点，`.inclusive` 包含端点。
    pub fn input_scope_at<'a>(
        &'a self,
        offset: ByteOffset,
        text: &'a Snapshot,
    ) -> Option<InputScope<'a>> {
        assert_eq!(
            self.version,
            text.version(),
            "输入作用域查询要求文本与语法同版本"
        );
        let offset = offset.get();
        if offset > text.len_bytes().get() {
            return None;
        }
        let (language, override_name) = if let Some(layer) = self.selected_layer_at(offset, text) {
            (
                layer.language,
                override_name_at(layer.language, layer.tree, offset, text),
            )
        } else {
            (self.language.as_deref()?, None)
        };
        Some(InputScope {
            language,
            override_name,
        })
    }

    /// 在快照副本上把语法树坐标推进到 `new_snapshot`，不执行真正解析。
    ///
    /// 供后台派生快照使用：调用方随后对本快照调用 `reparse` 安装真实解析结果。
    pub(crate) fn interpolate(&mut self, old_snapshot: &Snapshot, new_snapshot: &Snapshot) {
        let (parsed_version, version) = interpolate_state(
            &self.language,
            &mut self.state,
            self.parsed_version,
            self.version,
            old_snapshot,
            new_snapshot,
        );
        self.parsed_version = parsed_version;
        self.version = version;
    }

    pub(crate) fn can_query(&self, range: &Range<usize>, text: &Snapshot) -> bool {
        text.version() == self.version
            && range.start <= range.end
            && range.end <= text.len_bytes().get()
    }

    /// 返回与范围相交的语法层（主语言层 + 已解析注入层）。
    ///
    /// 注入层范围用锚点保存，查询时按 `text` 解析成本次查询坐标；
    /// 未解析的待处理层没有树，不参与查询。
    pub(crate) fn layers_for_range<'a>(
        &'a self,
        text: &'a Snapshot,
        range: &Range<usize>,
    ) -> impl Iterator<Item = SyntaxLayerRef<'a>> + 'a {
        let range = range.clone();
        let main = match (&self.language, &self.state.tree) {
            (Some(language), Some(tree)) => Some(SyntaxLayerRef {
                language: language.as_ref(),
                tree,
                depth: 0,
            }),
            _ => None,
        };
        main.into_iter().chain(
            self.state
                .injections
                .iter()
                .filter_map(move |layer| resolved_layer_ref(text, layer, &range)),
        )
    }

    /// 同步执行真正的 tree-sitter 增量解析。
    /// 调用方可在前台限时尝试，超时后交由后台重新解析；结果统一通过 `SyntaxMap::did_parse` 安装。
    ///
    /// 返回 `None` 表示本次没有可安装的结果：解析被取消、预算耗尽，或语言／范围设置失败（后者继续重试也不会成功）。
    ///
    /// `edits` 是本次编辑在新坐标下的字节区间：tree-sitter 的 `changed_ranges` 对等长替换（parser 直接复用旧叶子）不可见，必须用文本编辑区间兜底。
    /// 变化区间 = 编辑区间 ∪ 树变化区间，两者都不覆盖的区域注入层原样保留。
    pub(crate) fn reparse(
        mut self,
        snapshot: &Snapshot,
        registry: &Arc<LanguageRegistry>,
        cancellation: &ParseCancellation,
    ) -> Option<Self> {
        if cancellation.should_stop() {
            return None;
        }
        // 编辑区间按上一次真正完成解析的版本推导，优先走不衰减坐标索引：
        // 带文本 EditLog 被预算裁剪后仍能给出精确增量，不静默退化为全文。
        let changes = coordinate_edits_or_fail(snapshot, self.parsed_version);
        let edit_list = edit_ranges(&changes);
        let edits = Some(edit_list.as_slice());
        let Some(language) = self.language.as_ref() else {
            self.state = empty_syntax_state();
            self.version = snapshot.version();
            self.parsed_version = snapshot.version();
            return Some(self);
        };
        {
            let state = Arc::make_mut(&mut self.state);
            let old_tree = state.tree.take();
            // 主树解析按时间片进行：预算用尽中断后保留 parser 状态，下一片从断点恢复（每片 ~3ms，避免大文件解析长期独占后台线程）。
            let new_tree = if language.grammar().is_some() {
                let mut parser = IncrementalParser::new();
                loop {
                    match parser.parse_slice(
                        language,
                        snapshot,
                        old_tree.as_ref(),
                        None,
                        cancellation,
                        PARSE_TIME_SLICE,
                    ) {
                        Ok(tree) => break Some(tree),
                        // 预算用尽：让出后台线程，下一片继续。
                        Err(ParseError::BudgetExhausted) if cancellation.should_stop() => {
                            return None;
                        }
                        Err(ParseError::BudgetExhausted) => thread::yield_now(),
                        Err(ParseError::Cancelled) => return None,
                        // 语言或范围设置失败：继续重试不会成功，必须终止本次解析，不安装任何部分结果。
                        Err(ParseError::Setup(_) | ParseError::Failed) => return None,
                    }
                }
            } else {
                // 无语法树语言（纯文本兜底）：主树保持为空。
                None
            };
            if cancellation.should_stop() {
                return None;
            }
            // 变化区间：区间之外的注入与文本都未变，旧注入层原样保留，只在这些区间内重新收集注入。
            let changed = match (&old_tree, &new_tree) {
                (Some(old_tree), Some(new_tree)) => {
                    let mut ranges: Vec<Range<usize>> = old_tree
                        .changed_ranges(new_tree)
                        .map(|range| range.start_byte..range.end_byte)
                        .collect();
                    if let Some(edits) = edits {
                        ranges.extend(edits.iter().cloned());
                    }
                    merge_changed_ranges(ranges)
                }
                // 首次解析或语言切换：无旧树可比，全文收集（显式边界，不来自增量失败）。
                _ => std::iter::once(0..snapshot.len_bytes().get()).collect(),
            };
            state.tree = new_tree;

            let old_injections = mem::take(&mut state.injections);
            // 范围与任何变化区间相交的已解析旧层进入复用表（供增量解析）；其余原样保留。
            // 先把锚点范围解析成当前快照字节；无法解析的层直接丢弃。
            let mut seen = HashSet::new();
            let mut old_trees = HashMap::new();
            for layer in old_injections {
                let Some(byte_range) = layer_bytes(snapshot, &layer) else {
                    drop_offloaded(layer);
                    continue;
                };
                if byte_range.start >= byte_range.end {
                    drop_offloaded(layer);
                    continue;
                }
                let key = InjectionKey::new(layer.depth, layer.language_name(), &byte_range);
                if changed
                    .iter()
                    .any(|range| ranges_overlap(&byte_range, range))
                {
                    if let SyntaxLayerContent::Parsed { tree, .. } = layer.content {
                        old_trees.insert(key, tree);
                    }
                } else {
                    seen.insert(key);
                    state.injections.push(layer);
                }
            }

            let mut collected = Vec::new();
            if let Some(tree) = state.tree.as_ref() {
                let mut collector = InjectionCollector {
                    snapshot,
                    registry,
                    edits,
                    old_trees: &mut old_trees,
                    seen: &mut seen,
                    layers: &mut collected,
                    cancellation,
                };
                for range in &changed {
                    if !collector.collect(language, tree, range.clone(), 1) {
                        return None;
                    }
                }
            }

            // 保留层与重新收集层的同深重叠清理：变化区间边界可能命中同一注入（如围栏行编辑改了注入语言但内容范围未变），此时以新收集为准。
            // 预先解析一次字节区间并复用至重叠判定、排序与前缀最大终点计算，避免排序比较期间 O(N log N) 次重复解析 Anchor。
            let collected_with_bytes: Vec<(SyntaxLayer, Option<Range<usize>>)> = collected
                .into_iter()
                .map(|layer| {
                    let bytes = layer_bytes(snapshot, &layer);
                    (layer, bytes)
                })
                .collect();
            let mut final_layers =
                Vec::with_capacity(state.injections.len() + collected_with_bytes.len());
            for layer in mem::take(&mut state.injections) {
                let Some(old_bytes) = layer_bytes(snapshot, &layer) else {
                    continue;
                };
                let replaced = collected_with_bytes.iter().any(|(new, new_bytes)| {
                    new.depth == layer.depth
                        && new_bytes
                            .as_ref()
                            .is_some_and(|new_bytes| ranges_overlap(new_bytes, &old_bytes))
                });
                if !replaced {
                    final_layers.push((layer, Some((old_bytes.start, old_bytes.end))));
                }
            }
            for (layer, bytes) in collected_with_bytes {
                final_layers.push((layer, bytes.map(|range| (range.start, range.end))));
            }
            // 按 (深度, 解析后的字节区间) 排序；锚点本身不可比较。
            final_layers.sort_unstable_by_key(|(layer, bytes)| (layer.depth, *bytes));
            let mut max_ends = MaxEndAccumulator::with_capacity(final_layers.len());
            for (layer, bytes) in &final_layers {
                let (_, end) = bytes.expect("保留的注入层必须能在当前快照解析");
                max_ends.push(layer.depth, end, layer.range.end);
            }
            state.injection_max_ends = max_ends.finish();
            state.injections = final_layers.into_iter().map(|(layer, _)| layer).collect();
        }
        self.version = snapshot.version();
        self.parsed_version = snapshot.version();
        self.rebuild_capture_table();
        (!cancellation.should_stop()).then_some(self)
    }

    /// 当前快照的 capture 名字全局表（capture index -> 名字）。
    ///
    /// 渲染侧用它对每个 capture index 做一次数组索引取样式，不再逐 run 做字符串回退查找。
    pub fn capture_names(&self) -> Arc<[Arc<str>]> {
        Arc::clone(&self.state.capture_names)
    }

    /// 重建跨语言 capture 名字全局表：主语言与注入语言的名字合并去重，
    /// 使 `HighlightSpan::capture` 在快照内跨语言唯一；
    /// 同时构建每语言的局部 index -> 全局 index 映射，高亮收集时直接数组索引、零哈希查找。
    fn rebuild_capture_table(&mut self) {
        let mut names: Vec<Arc<str>> = Vec::new();
        let mut index_by_name: HashMap<Arc<str>, u32> = HashMap::new();
        let mut index_by_language: HashMap<&'static str, Arc<[u32]>> = HashMap::new();
        let mut add_language = |language: &Language| {
            let mut local = Vec::with_capacity(language.capture_names().len());
            for name in language.capture_names() {
                let global = if let Some(&index) = index_by_name.get(name) {
                    index
                } else {
                    let index = names.len() as u32;
                    index_by_name.insert(Arc::clone(name), index);
                    names.push(Arc::clone(name));
                    index
                };
                local.push(global);
            }
            index_by_language.insert(language.name(), Arc::from(local));
        };
        if let Some(language) = &self.language {
            add_language(language);
        }
        for layer in &self.state.injections {
            if let Some(language) = layer.language() {
                add_language(language);
            }
        }
        let state = Arc::make_mut(&mut self.state);
        state.capture_names = Arc::from(names);
        state.capture_index_by_language = index_by_language;
    }

    /// 语言局部 capture index -> 快照全局 index 的映射（高亮收集用）。
    pub(crate) fn capture_index_table(&self, language: &Language) -> Option<&Arc<[u32]>> {
        self.state.capture_index_by_language.get(language.name())
    }

    pub(crate) fn root_tree(&self) -> Option<&tree_sitter::Tree> {
        self.state.tree.as_ref()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SyntaxLayerRef<'a> {
    pub language: &'a Language,
    pub(crate) tree: &'a tree_sitter::Tree,
    pub(crate) depth: u32,
}

/// 候选语法层优先规则：注入深度更大者优先；同深度取覆盖光标的节点更窄者。
fn consider_layer<'a>(
    selected: &mut Option<(usize, u32, SyntaxLayerRef<'a>)>,
    layer: SyntaxLayerRef<'a>,
    offset: usize,
) {
    let root = layer.tree.root_node();
    let Some(node) = root.descendant_for_byte_range(offset, offset) else {
        return;
    };
    if node.start_byte() > offset || node.end_byte() <= offset {
        return;
    }
    let width = node.end_byte() - node.start_byte();
    if selected.as_ref().is_none_or(|(old_width, old_depth, _)| {
        layer.depth > *old_depth || (layer.depth == *old_depth && width < *old_width)
    }) {
        *selected = Some((width, layer.depth, layer));
    }
}

fn override_name_at<'a>(
    language: &'a Language,
    tree: &tree_sitter::Tree,
    offset: usize,
    text: &Snapshot,
) -> Option<&'a str> {
    let query = language.overrides()?;
    let mut cursor = QueryCursorHandle::new();
    let end = offset.saturating_add(1).min(text.len_bytes().get());
    cursor.set_byte_range(offset.saturating_sub(1)..end);
    let names = query.capture_names();
    let mut matches = cursor.matches(query, tree.root_node(), SnapshotTextProvider(text));
    let mut selected: Option<(&str, usize)> = None;
    while let Some(query_match) = matches.next() {
        for capture in query_match.captures {
            let Some(name) = names.get(capture.index as usize).copied() else {
                continue;
            };
            let range = capture.node.byte_range();
            let inclusive = name.ends_with(".inclusive");
            if (inclusive && range.start <= offset && offset <= range.end)
                || (!inclusive && range.start < offset && offset < range.end)
            {
                let width = range.end - range.start;
                if selected.is_none_or(|(_, old_width)| width < old_width) {
                    selected = Some((name.trim_end_matches(".inclusive"), width));
                }
            }
        }
    }
    selected.map(|(name, _)| name)
}

/// 把一条注入层解析到当前快照；待处理层或与查询范围不相交时返回 None。
fn resolved_layer_ref<'a>(
    text: &'a Snapshot,
    layer: &'a SyntaxLayer,
    range: &Range<usize>,
) -> Option<SyntaxLayerRef<'a>> {
    let SyntaxLayerContent::Parsed { language, tree } = &layer.content else {
        return None;
    };
    let bytes = layer_bytes(text, layer)?;
    // 空查询按“点包含”语义：起点恰在查询点的层也算命中。
    let intersects = if range.is_empty() {
        bytes.start <= range.start && range.start < bytes.end
    } else {
        ranges_overlap(&bytes, range)
    };
    intersects.then_some(SyntaxLayerRef {
        language: language.as_ref(),
        tree,
        depth: layer.depth,
    })
}

/// 按变化区间收集注入：查询限定在 `range` 内，旧树按注入键复用做增量解析，未变化的嵌套注入通过 `seen`（含全部保留层键）跳过，不重复收集。
struct InjectionCollector<'a> {
    snapshot: &'a Snapshot,
    registry: &'a Arc<LanguageRegistry>,
    /// 本次编辑的新坐标字节区间（等长替换等树变化不可见的信号，递归时按层范围裁剪）。
    edits: Option<&'a [Range<usize>]>,
    old_trees: &'a mut HashMap<InjectionKey, tree_sitter::Tree>,
    seen: &'a mut HashSet<InjectionKey>,
    layers: &'a mut Vec<SyntaxLayer>,
    cancellation: &'a ParseCancellation,
}

impl InjectionCollector<'_> {
    fn collect(
        &mut self,
        parent_language: &Language,
        parent_tree: &tree_sitter::Tree,
        range: Range<usize>,
        depth: u32,
    ) -> bool {
        const MAX_INJECTION_DEPTH: u32 = 8;
        if self.cancellation.should_stop() {
            return false;
        }
        if depth > MAX_INJECTION_DEPTH {
            return true;
        }
        let Some(query) = parent_language.injections() else {
            return true;
        };

        let capture_names = query.capture_names();
        let mut cursor = QueryCursorHandle::new();
        // 查询限定在变化区间：与区间相交的注入节点（含跨越边界的围栏块等）都会被命中，区间之外的注入不会进入收集路径。
        cursor.set_byte_range(range.clone());
        let cancellation = self.cancellation;
        let mut progress = |_: &tree_sitter::QueryCursorState| {
            if cancellation.should_stop() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let options = tree_sitter::QueryCursorOptions::new().progress_callback(&mut progress);
        let mut matches = cursor.matches_with_options(
            query,
            parent_tree.root_node(),
            SnapshotTextProvider(self.snapshot),
            options,
        );
        while let Some(query_match) = matches.next() {
            if self.cancellation.should_stop() {
                return false;
            }
            let mut language_name = query
                .property_settings(query_match.pattern_index)
                .iter()
                .find(|property| property.key.as_ref() == "injection.language")
                .and_then(|property| property.value.as_deref())
                .map(str::to_owned);
            let mut content_ranges = Vec::new();
            for capture in query_match.captures {
                match capture_names.get(capture.index as usize).copied() {
                    Some("injection.content") => content_ranges.push(capture.node.byte_range()),
                    Some("injection.language") => {
                        language_name = node_text(self.snapshot, capture.node.byte_range());
                    }
                    _ => {}
                }
            }
            let Some(language_name) = language_name else {
                continue;
            };
            let language = self.registry.language_for_injection(&language_name);
            for range in content_ranges {
                if range.start >= range.end {
                    continue;
                }
                let Some(anchors) = anchor_range(self.snapshot, &range) else {
                    continue;
                };
                let Some(language) = language.as_ref() else {
                    // 未注册的注入语言：保留待处理层，不再静默丢弃。
                    let key = InjectionKey::new(depth, &language_name, &range);
                    if !self.seen.insert(key) {
                        continue;
                    }
                    self.layers.push(SyntaxLayer {
                        depth,
                        range: anchors,
                        content: SyntaxLayerContent::Pending {
                            language_name: Arc::from(language_name.as_str()),
                        },
                    });
                    continue;
                };
                let key = InjectionKey::new(depth, language.name(), &range);
                // 保留层（`seen` 预置其键）与重复命中的变化区间：同一注入只收集一次。
                if !self.seen.insert(key.clone()) {
                    continue;
                }
                let old_tree = self.old_trees.remove(&key);
                let tree = match parse_tree(
                    language,
                    self.snapshot,
                    old_tree.as_ref(),
                    Some(range.clone()),
                    self.cancellation,
                ) {
                    Ok(tree) => tree,
                    Err(ParseError::Cancelled) => return false,
                    Err(ParseError::BudgetExhausted) if self.cancellation.should_stop() => {
                        return false;
                    }
                    // 注入解析没有独立时间片预算；设置失败或 tree-sitter 拒绝解析时跳过该层，不安装部分树。
                    Err(
                        ParseError::Setup(_) | ParseError::Failed | ParseError::BudgetExhausted,
                    ) => {
                        continue;
                    }
                };
                // 嵌套注入只在其树变化的区间内递归（含编辑区间按层范围裁剪），其余复用保留层。
                if let Some(old_tree) = old_tree {
                    let mut sub_ranges: Vec<Range<usize>> = old_tree
                        .changed_ranges(&tree)
                        .map(|changed| changed.start_byte..changed.end_byte)
                        .collect();
                    if let Some(edits) = self.edits {
                        for edit in edits {
                            let clipped = edit.start.max(range.start)..edit.end.min(range.end);
                            if clipped.start < clipped.end {
                                sub_ranges.push(clipped);
                            }
                        }
                    }
                    for sub_range in merge_changed_ranges(sub_ranges) {
                        if !self.collect(language.as_ref(), &tree, sub_range, depth + 1) {
                            return false;
                        }
                    }
                } else if !self.collect(language.as_ref(), &tree, range.clone(), depth + 1) {
                    return false;
                }
                self.layers.push(SyntaxLayer {
                    depth,
                    range: anchors,
                    content: SyntaxLayerContent::Parsed {
                        language: language.clone(),
                        tree,
                    },
                });
            }
        }
        true
    }
}

/// 合并字节变化区间（编辑区间 ∪ 树 `changed_ranges`，按起点有序、可相邻或重叠）为互不相交的列表。
fn merge_changed_ranges(ranges: impl IntoIterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

/// 提取一次文本变更在新坐标下的字节区间。
pub(crate) fn edit_ranges(changes: &TextChangeBatch) -> Vec<Range<usize>> {
    changes
        .patch()
        .edits()
        .iter()
        .map(|edit| edit.new_range().start().get()..edit.new_range().end().get())
        .collect()
}

#[cfg(test)]
#[path = "tests/syntax_map_tests.rs"]
mod tests;
