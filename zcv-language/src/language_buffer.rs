use std::{
    cell::Cell,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gpui::{App, AppContext, Context, EventEmitter, Task};
use zcv_settings::{SettingsStore, TabConfig};
use zcv_text::{
    Buffer, BufferId, BufferVersion, ByteOffset, Edit, EditedBufferSnapshot, HistoryEditOutcome,
    Line, LineEnding, Snapshot, TextEncoding, TextRange, TextResult, TextSubscription,
    TransactionError, TransactionId, TransactionMetadata,
};

use crate::{
    FileHandle, Language,
    highlight_cache::HighlightCache,
    language_settings::LanguageSettings,
    registry::LanguageRegistry,
    syntax_map::{SyntaxMap, SyntaxSnapshot},
    tree_sitter_utils::ParseCancellation,
};

/// 语言 Buffer 的显式更新语义；
/// 文本插值、后台解析和元数据变化具有不同消费成本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageBufferEvent {
    /// 文本订阅已有新变化；事件只唤醒消费者，不携带可延迟重放的版本化增量。
    TextChanged,
    Reparsed,
    MetadataChanged,
    FileChanged,
    /// 关联的磁盘文件已被删除。
    FileDeleted,
    /// 文件边界需要在当前文档仍存活时从磁盘重载。
    ReloadNeeded,
}

impl EventEmitter<LanguageBufferEvent> for LanguageBuffer {}

/// 编辑轮在前台尝试增量解析的最长时间。
const SYNC_PARSE_TIMEOUT: Duration = Duration::from_millis(1);

struct ParseTask {
    cancellation: ParseCancellation,
    _task: Task<()>,
}

impl Drop for ParseTask {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

/// 语言 Buffer 的一致性快照：文本与语法保证同一版本，并携带语言设置与高亮缓存句柄。
///
/// 消费方应一次取用本快照，而不是分别读取文本与语法；语言层不再提供需要调用方显式推进的手动同步协议。
#[derive(Clone)]
pub struct LanguageBufferSnapshot {
    pub text: Snapshot,
    pub syntax: SyntaxSnapshot,
    pub settings: Arc<LanguageSettings>,
    pub file_path: Option<PathBuf>,
    pub highlight_cache: Arc<HighlightCache>,
    pub is_dirty: bool,
}

/// 在只读基线上派生（文本 + 语法）快照，等待版本校验后安装。
///
/// `syntax` 为 None 表示后台无法提供预计算语法（被取消或语言设置失败），
/// 安装时回退到常规重解析路径。
pub struct EditedLanguageBufferSnapshot {
    text: EditedBufferSnapshot,
    syntax: Option<SyntaxSnapshot>,
    did_edit: bool,
    line_ending: Option<LineEnding>,
    encoding: Option<TextEncoding>,
}

impl EditedLanguageBufferSnapshot {
    /// 派生文本所基于的主文档版本；安装前调用方据此丢弃过期结果。
    pub fn base_version(&self) -> BufferVersion {
        self.text.base_version()
    }
}

/// 受同一把锁保护的派生语言状态。
struct LanguageState {
    syntax_map: SyntaxMap,
    detection_first_line: String,
    file: Option<FileHandle>,
    settings: Arc<LanguageSettings>,
    tab_override: Option<TabConfig>,
    highlight_cache: Arc<HighlightCache>,
}

/// 一个打开文档的唯一权威实体：直接拥有文本 Buffer 与树语法状态。
///
/// 文本与语法同属一个实体，snapshot() 返回同一版本的二者；
/// 语言层不暴露内层文本实体，也不维护第二份派生文本快照。
/// 多个 Editor 可以共享一个 LanguageBuffer，后台也只会存在一个解析任务。
pub struct LanguageBuffer {
    buffer: Buffer,
    state: Mutex<LanguageState>,
    parse_task: Option<ParseTask>,
    /// 最近一次保存或从磁盘重载时的文本版本。
    saved_version: BufferVersion,
    saved_line_ending: LineEnding,
    saved_encoding: TextEncoding,
    /// 记忆化 `has_edits_since(saved_version)`：内容为 (版本, 是否有未保存编辑)。
    has_unsaved_edits: Cell<(BufferVersion, bool)>,
    /// 磁盘事件到达时文档有未保存编辑；恢复干净后再请求重载。
    disk_changed_while_dirty: bool,
}

impl LanguageBuffer {
    pub fn new(
        buffer: Buffer,
        file: Option<FileHandle>,
        registry: Arc<LanguageRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = buffer.snapshot();
        let first_line = first_line(&snapshot);
        let mut syntax_map = SyntaxMap::new(Arc::clone(&registry), &snapshot);
        if let Some(file) = &file {
            let path = file.path();
            syntax_map.set_language_for_file(path, Some(&first_line), &snapshot);
        }
        let settings = resolve_settings(&syntax_map, None, cx);

        // 设置变化时刷新按语言解析的结果。
        cx.observe_global::<SettingsStore>(|language_buffer, cx| {
            language_buffer.refresh_settings(cx);
        })
        .detach();

        let saved_line_ending = buffer.line_ending();
        let saved_encoding = buffer.encoding();
        let mut this = Self {
            buffer,
            state: Mutex::new(LanguageState {
                syntax_map,
                detection_first_line: first_line,
                file,
                settings,
                tab_override: None,
                highlight_cache: Arc::new(HighlightCache::new()),
            }),
            parse_task: None,
            saved_version: snapshot.version(),
            saved_line_ending,
            saved_encoding,
            has_unsaved_edits: Cell::new((snapshot.version(), false)),
            disk_changed_while_dirty: false,
        };
        this.start_reparse(false, cx);
        this
    }

    /// 本 Buffer 使用的语言注册表；需要创建关联语言 Buffer 的消费方复用同一份注册表。
    pub fn language_registry(&self) -> Arc<LanguageRegistry> {
        self.state
            .lock()
            .expect("语言 Buffer 状态锁不应中毒")
            .syntax_map
            .registry()
    }

    /// 一致性快照：返回前把语法状态推进到文本版本，文本与语法属于同一 BufferVersion。
    pub fn snapshot(&self) -> LanguageBufferSnapshot {
        let text = self.buffer.snapshot();
        let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
        state.syntax_map.interpolate(&text);
        LanguageBufferSnapshot {
            text,
            syntax: state.syntax_map.snapshot(),
            settings: Arc::clone(&state.settings),
            file_path: state.file.as_ref().map(|file| file.path().to_path_buf()),
            highlight_cache: Arc::clone(&state.highlight_cache),
            is_dirty: self.is_dirty(),
        }
    }

    /// 同源只读文本快照：直接取自唯一权威文本，不复制第二份文本。
    ///
    /// 需要文本与语法一致版本的消费方应使用 Self::snapshot。
    pub fn text_snapshot(&self) -> Snapshot {
        self.buffer.snapshot()
    }

    /// 订阅本 Buffer 的版本化文本增量；语言层只转发权威文本的订阅，不维护第二份变更游标。
    pub fn subscribe(&self) -> TextSubscription {
        self.buffer.subscribe()
    }

    /// 当前文本版本。
    pub fn version(&self) -> BufferVersion {
        self.buffer.version()
    }

    /// 底层文本是否为只读；组合文档在多源编辑提交前据此一次性拒绝，避免跨源部分提交。
    pub fn is_read_only(&self) -> bool {
        self.buffer.is_read_only()
    }

    /// 当前文本字节长度。
    pub fn len_bytes(&self) -> ByteOffset {
        self.buffer.len_bytes()
    }

    /// 自保存点以来是否存在结构性文本编辑（含未保存编辑的记忆化）。
    fn has_unsaved_edits(&self) -> bool {
        let (last_version, has_unsaved_edits) = self.has_unsaved_edits.take();
        let version = self.buffer.version();
        if last_version == version {
            self.has_unsaved_edits
                .set((last_version, has_unsaved_edits));
            return has_unsaved_edits;
        }

        let has_edits = self
            .buffer
            .snapshot()
            .has_edits_since(self.saved_version)
            .unwrap_or(true);
        self.has_unsaved_edits.set((version, has_edits));
        has_edits
    }

    /// 正文编辑、换行格式或编码与实际保存点不同。
    pub fn is_dirty(&self) -> bool {
        self.has_unsaved_edits()
            || self.buffer.line_ending() != self.saved_line_ending
            || self.buffer.encoding() != self.saved_encoding
    }

    /// 当前文档的未保存编辑与磁盘上的外部修改发生冲突。
    pub fn has_disk_conflict(&self) -> bool {
        self.disk_changed_while_dirty && self.is_dirty()
    }

    /// 当前历史节点的事务身份；无历史时为 None。
    pub fn current_history_transaction_id(&self) -> Option<TransactionId> {
        self.buffer.current_history_transaction_id()
    }

    pub fn line_ending(&self) -> LineEnding {
        self.buffer.line_ending()
    }

    pub fn set_line_ending(
        &mut self,
        line_ending: LineEnding,
        cx: &mut Context<Self>,
    ) -> TextResult<()> {
        if self.buffer.line_ending() == line_ending {
            return Ok(());
        }
        self.buffer.set_line_ending(line_ending)?;
        cx.emit(LanguageBufferEvent::MetadataChanged);
        if self.disk_changed_while_dirty && !self.is_dirty() {
            cx.emit(LanguageBufferEvent::ReloadNeeded);
        }
        cx.notify();
        Ok(())
    }

    pub fn encoding(&self) -> TextEncoding {
        self.buffer.encoding()
    }

    pub fn set_encoding(
        &mut self,
        encoding: TextEncoding,
        cx: &mut Context<Self>,
    ) -> TextResult<()> {
        if self.buffer.encoding() == encoding {
            return Ok(());
        }
        self.buffer.set_encoding(encoding)?;
        cx.emit(LanguageBufferEvent::MetadataChanged);
        if self.disk_changed_while_dirty && !self.is_dirty() {
            cx.emit(LanguageBufferEvent::ReloadNeeded);
        }
        cx.notify();
        Ok(())
    }

    /// 当前文档的临时缩进覆盖；None 表示跟随语言设置。
    pub fn tab_override(&self) -> Option<TabConfig> {
        self.state
            .lock()
            .expect("语言 Buffer 状态锁不应中毒")
            .tab_override
    }

    pub fn set_tab_override(&mut self, tab: Option<TabConfig>, cx: &mut Context<Self>) {
        let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
        if state.tab_override == tab {
            return;
        }
        state.tab_override = tab;
        state.settings = resolve_settings(&state.syntax_map, tab, cx);
        drop(state);
        cx.emit(LanguageBufferEvent::MetadataChanged);
        cx.notify();
    }

    pub fn can_undo(&self) -> bool {
        self.buffer.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.buffer.can_redo()
    }

    pub fn file(&self) -> Option<FileHandle> {
        self.state
            .lock()
            .expect("语言 Buffer 状态锁不应中毒")
            .file
            .clone()
    }

    pub fn file_path(&self) -> Option<PathBuf> {
        self.state
            .lock()
            .expect("语言 Buffer 状态锁不应中毒")
            .file
            .as_ref()
            .map(|file| file.path().to_path_buf())
    }

    /// 底层文本 Buffer 的稳定身份。
    ///
    /// 组合文档用它区分没有文件路径的匿名 Buffer；文本重载和文件路径变化不改变该身份。
    pub fn buffer_id(&self) -> BufferId {
        self.buffer.buffer_id()
    }

    pub fn language_name(&self) -> Option<&'static str> {
        let state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
        state.file.as_ref()?;
        state.syntax_map.language().map(Language::name)
    }

    pub fn file_updated(&mut self, file: FileHandle, cx: &mut Context<Self>) {
        let previous = self.file();
        if previous.as_ref() == Some(&file) {
            return;
        }
        let path = file.path();
        let path_changed = previous.as_ref().is_none_or(|previous| {
            previous.path() != file.path()
                || previous.project_path() != file.project_path()
                || previous.display_path() != file.display_path()
        });
        let text = self.buffer.snapshot();
        let language_changed = {
            let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
            state.syntax_map.interpolate(&text);
            let first_line = first_line(&text);
            state.detection_first_line = first_line.clone();
            let language_changed =
                state
                    .syntax_map
                    .set_language_for_file(path, Some(&first_line), &text);
            state.file = Some(file);
            if language_changed {
                state.settings = resolve_settings(&state.syntax_map, state.tab_override, cx);
                state.highlight_cache = Arc::new(HighlightCache::new());
            }
            language_changed
        };
        if language_changed {
            self.start_reparse(false, cx);
        }
        cx.emit(if path_changed {
            LanguageBufferEvent::FileChanged
        } else {
            LanguageBufferEvent::MetadataChanged
        });
        cx.notify();
    }

    /// 应用一个本地编辑批次；委托权威文本提交后推进语法插值、解析与事件。
    pub fn edit(
        &mut self,
        edits: impl IntoIterator<Item = Edit>,
        metadata: TransactionMetadata,
        cx: &mut Context<Self>,
    ) -> TextResult<()> {
        let before = self.buffer.version();
        self.buffer.edit(edits, metadata)?;
        if self.buffer.version() != before {
            self.did_edit(cx);
        }
        Ok(())
    }

    /// 用外部文本重载：文本变化时推进语法，随后把新版本标记为保存点。
    pub fn replace_text(&mut self, text: String, cx: &mut Context<Self>) -> TextResult<()> {
        self.replace_decoded_text(text, self.buffer.encoding(), cx)
    }

    /// 用已解码文本与编码整体替换正文并重置保存点（用于磁盘重载、冲突还原与按编码重新打开）。
    pub fn replace_decoded_text(
        &mut self,
        text: String,
        encoding: TextEncoding,
        cx: &mut Context<Self>,
    ) -> TextResult<()> {
        let before = self.buffer.version();
        self.buffer.replace_decoded_text(text, encoding)?;
        if self.buffer.version() != before {
            self.did_edit(cx);
        }
        self.did_save(&self.buffer.snapshot(), cx);
        Ok(())
    }

    /// 文件边界发现磁盘变化时通知文档；未保存编辑不会被自动覆盖。
    pub fn file_changed_on_disk(&mut self, cx: &mut Context<Self>) {
        if self.is_dirty() {
            self.disk_changed_while_dirty = true;
        } else {
            cx.emit(LanguageBufferEvent::ReloadNeeded);
        }
    }

    /// 通知文档其关联的磁盘文件已被删除（应用内主动删除，或外部删除经宽限核对确认缺失）。
    pub fn mark_deleted(&mut self, cx: &mut Context<Self>) {
        cx.emit(LanguageBufferEvent::FileDeleted);
    }

    /// 在只读基线上派生文本与语法快照：文本在主线程规划，语法在后台插值并解析。
    ///
    /// 规划不推进主文档；安装由 [`LanguageBuffer::fast_forward`] 在版本校验后完成。
    pub fn snapshot_with_edits<I>(
        &self,
        edits: I,
        cx: &mut Context<Self>,
    ) -> Task<TextResult<EditedLanguageBufferSnapshot>>
    where
        I: IntoIterator<Item = Edit>,
    {
        let old_text = self.buffer.snapshot();
        let edited_text = match self.buffer.snapshot_with_edits(edits) {
            Ok(edited) => edited,
            Err(error) => return Task::ready(Err(error)),
        };
        if !edited_text.did_edit() {
            return Task::ready(Ok(EditedLanguageBufferSnapshot {
                text: edited_text,
                syntax: None,
                did_edit: false,
                line_ending: None,
                encoding: None,
            }));
        }

        let derived_text = edited_text.snapshot().clone();
        let (mut syntax, registry) = {
            let state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
            (state.syntax_map.snapshot(), state.syntax_map.registry())
        };
        cx.background_spawn(async move {
            syntax.interpolate(&old_text, &derived_text);
            let cancellation = ParseCancellation::default();
            let syntax = syntax.reparse(&derived_text, &registry, &cancellation);
            Ok(EditedLanguageBufferSnapshot {
                text: edited_text,
                syntax,
                did_edit: true,
                line_ending: None,
                encoding: None,
            })
        })
    }

    /// 用外部新文本派生（文本 + 语法）快照；差异计算在后台执行。
    ///
    /// 与 [`LanguageBuffer::snapshot_with_edits`] 一样只规划、不安装；
    /// 安装由 [`LanguageBuffer::fast_forward`] 在版本校验后完成。
    pub fn snapshot_with_text(
        &self,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<TextResult<EditedLanguageBufferSnapshot>> {
        self.snapshot_with_decoded_text(text, self.buffer.encoding(), cx)
    }

    /// 基于已解码的文本与编码在后台派生快照，用于外部磁盘重载或按指定编码重新打开。
    pub fn snapshot_with_decoded_text(
        &self,
        text: String,
        encoding: TextEncoding,
        cx: &mut Context<Self>,
    ) -> Task<TextResult<EditedLanguageBufferSnapshot>> {
        let line_ending = LineEnding::detect(&text);
        let text = zcv_text::normalize_to_lf(text);
        let (base_version, old_text) = {
            let snapshot = self.buffer.snapshot();
            let range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes())
                .expect("全文范围必须满足 start <= end");
            match snapshot.slice_text(range) {
                Ok(slice) => (snapshot.version(), slice.as_str().to_owned()),
                Err(error) => return Task::ready(Err(error)),
            }
        };
        if old_text == text {
            let edited = match self.buffer.snapshot_with_edits(Vec::<Edit>::new()) {
                Ok(edited) => edited,
                Err(error) => return Task::ready(Err(error)),
            };
            return Task::ready(Ok(EditedLanguageBufferSnapshot {
                text: edited,
                syntax: None,
                did_edit: false,
                line_ending: Some(line_ending),
                encoding: Some(encoding),
            }));
        }

        let entity = cx.entity();
        cx.spawn(async move |_this, cx| {
            // 行级 + 词级 diff 在后台计算，避免大文件外部更新阻塞主线程。
            let edits = cx
                .background_spawn(async move { zcv_text::diff_edits(&old_text, &text) })
                .await;
            let next_task = entity.update(cx, |entity, cx| {
                let current_version = entity.buffer.version();
                if current_version != base_version {
                    return Task::ready(Err(TransactionError::VersionMismatch {
                        expected: current_version,
                        actual: base_version,
                    }
                    .into()));
                }
                entity.snapshot_with_edits(edits, cx)
            });
            next_task.await.map(|mut edited| {
                edited.line_ending = Some(line_ending);
                edited.encoding = Some(encoding);
                edited
            })
        })
    }

    /// 主文档版本仍等于派生基线时，整体安装派生文本与预计算语法。
    ///
    /// 语言因首行变化而改变、或预计算语法缺失／版本不匹配时，回退到常规重解析路径。
    pub fn fast_forward(
        &mut self,
        edited: EditedLanguageBufferSnapshot,
        cx: &mut Context<Self>,
    ) -> TextResult<()> {
        let before = self.buffer.version();
        self.buffer.fast_forward(edited.text)?;
        let line_ending_changed = edited
            .line_ending
            .is_some_and(|ending| ending != self.buffer.line_ending());
        if let Some(ending) = edited.line_ending {
            self.buffer.set_line_ending(ending)?;
        }
        let encoding_changed = edited
            .encoding
            .is_some_and(|encoding| encoding != self.buffer.encoding());
        if let Some(encoding) = edited.encoding {
            self.buffer.set_encoding(encoding)?;
        }
        if !edited.did_edit || self.buffer.version() == before {
            if line_ending_changed || encoding_changed {
                cx.emit(LanguageBufferEvent::MetadataChanged);
                cx.notify();
            }
            return Ok(());
        }

        let text = self.buffer.snapshot();
        // 首行变化可能改变语言：此时预计算语法基于旧语言，必须让常规路径重新装配。
        let language_changed = {
            let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
            let next_first_line = first_line(&text);
            if next_first_line == state.detection_first_line {
                false
            } else {
                state.detection_first_line = next_first_line.clone();
                let changed = state
                    .file
                    .as_ref()
                    .map(|file| file.path().to_path_buf())
                    .is_some_and(|path| {
                        state
                            .syntax_map
                            .set_language_for_file(&path, Some(&next_first_line), &text)
                    });
                if changed {
                    state.settings = resolve_settings(&state.syntax_map, state.tab_override, cx);
                }
                changed
            }
        };
        if language_changed {
            self.did_edit(cx);
            return Ok(());
        }

        let installed = match edited.syntax {
            Some(syntax) => {
                let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
                let installed = state.syntax_map.install_snapshot(syntax, &text);
                if installed {
                    // 插值树被真实派生语法替换：派生高亮整体失效。
                    state.highlight_cache = Arc::new(HighlightCache::new());
                }
                installed
            }
            None => false,
        };
        if installed {
            // 预计算语法已安装：丢弃旧版本的在途解析任务并唤醒消费者。
            self.parse_task = None;
            cx.emit(LanguageBufferEvent::TextChanged);
            cx.notify();
        } else {
            self.did_edit(cx);
        }
        Ok(())
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) -> TextResult<Option<HistoryEditOutcome>> {
        let outcome = self.buffer.undo()?;
        if outcome.is_some() {
            self.did_edit(cx);
        }
        Ok(outcome)
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) -> TextResult<Option<HistoryEditOutcome>> {
        let outcome = self.buffer.redo()?;
        if outcome.is_some() {
            self.did_edit(cx);
        }
        Ok(outcome)
    }

    pub fn start_transaction(&mut self) -> TextResult<Option<TransactionId>> {
        self.buffer.start_transaction()
    }

    pub fn end_transaction(&mut self) -> TextResult<Option<TransactionId>> {
        self.buffer.end_transaction()
    }

    /// 标记给定版本为保存点；保存点是元数据变化，不推进语法。
    ///
    /// 快照必须来自实际写入磁盘的版本，包含对应换行格式。
    pub fn did_save(&mut self, snapshot: &Snapshot, cx: &mut Context<Self>) {
        let version = snapshot.version();
        self.saved_version = version;
        self.saved_line_ending = snapshot.line_ending();
        self.saved_encoding = snapshot.encoding();
        self.has_unsaved_edits.set((version, false));
        self.disk_changed_while_dirty = false;
        cx.emit(LanguageBufferEvent::MetadataChanged);
        cx.notify();
    }

    /// 设置变化时刷新按语言解析的结果。
    fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
        let settings = resolve_settings(&state.syntax_map, state.tab_override, cx);
        if state.settings != settings {
            state.settings = settings;
            drop(state);
            cx.emit(LanguageBufferEvent::MetadataChanged);
            cx.notify();
        }
    }

    /// 文本提交后推进语言状态：插值到新版本、失效高亮、必要时重检测语言并调度解析。
    fn did_edit(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.snapshot();
        {
            let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
            state.syntax_map.interpolate(&text);
            // 文本版本变化：高亮结果整体失效（对齐 Buffer::invalidate_tree_sitter_data 的语义）。
            state.highlight_cache = Arc::new(HighlightCache::new());

            let next_first_line = first_line(&text);
            if next_first_line != state.detection_first_line {
                state.detection_first_line = next_first_line;
                let detection_first_line = state.detection_first_line.clone();
                if let Some(path) = state.file.as_ref().map(|file| file.path().to_path_buf())
                    && state.syntax_map.set_language_for_file(
                        &path,
                        Some(&detection_first_line),
                        &text,
                    )
                {
                    state.settings = resolve_settings(&state.syntax_map, state.tab_override, cx);
                }
            }
        }
        cx.emit(LanguageBufferEvent::TextChanged);
        if self.disk_changed_while_dirty && !self.is_dirty() {
            cx.emit(LanguageBufferEvent::ReloadNeeded);
        }
        self.start_reparse(true, cx);
        cx.notify();
    }

    /// 在途解析继续运行；期间的新编辑合并为任务完成后的一次重解析。
    fn start_reparse(&mut self, may_block: bool, cx: &mut Context<Self>) {
        if self.parse_task.is_some() {
            return;
        }
        let text = self.buffer.snapshot();
        let (syntax, registry) = {
            let state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
            if state
                .syntax_map
                .language()
                .and_then(Language::grammar)
                .is_none()
            {
                return;
            }
            (state.syntax_map.snapshot(), state.syntax_map.registry())
        };

        let started = Instant::now();
        if may_block {
            let foreground = ParseCancellation::with_timeout(SYNC_PARSE_TIMEOUT);
            if let Some(parsed) = syntax.clone().reparse(&text, &registry, &foreground) {
                log::debug!(
                    "event=前台语法解析完成 elapsed_us={}",
                    started.elapsed().as_micros()
                );
                if self.install_parse_result(parsed, cx) {
                    cx.notify();
                }
                return;
            }
            // 配置或解析失败不能靠无限重试掩盖；仅预算耗尽时转入后台。
            if !foreground.was_timed_out() {
                return;
            }
        }

        let parsed_version = text.version();
        let parsed_language = syntax.language.clone();
        let cancellation = ParseCancellation::default();
        let parse_cancellation = cancellation.clone();
        let parse_task = cx
            .background_spawn(async move { syntax.reparse(&text, &registry, &parse_cancellation) });
        let task = cx.spawn(async move |this, cx| {
            let parsed = parse_task.await;
            log::debug!(
                "event=后台语法解析完成 success={} elapsed_us={}",
                parsed.is_some(),
                started.elapsed().as_micros()
            );
            let _ = this.update(cx, |this, cx| {
                this.parse_task = None;
                if let Some(parsed) = parsed {
                    if this.install_parse_result(parsed, cx) {
                        cx.notify();
                    } else {
                        this.start_reparse(false, cx);
                    }
                } else {
                    let language_changed = {
                        let state = this.state.lock().expect("语言 Buffer 状态锁不应中毒");
                        let current = state.syntax_map.language_arc();
                        match (current, &parsed_language) {
                            (Some(current), Some(parsed)) => !Arc::ptr_eq(&current, parsed),
                            (None, None) => false,
                            _ => true,
                        }
                    };
                    if this.version() != parsed_version || language_changed {
                        this.start_reparse(false, cx);
                    }
                }
            });
        });
        self.parse_task = Some(ParseTask {
            cancellation,
            _task: task,
        });
    }

    /// 唯一的解析安装入口：前台完成与后台完成都经这里替换语法，并让高亮缓存整体失效。
    fn install_parse_result(&mut self, parsed: SyntaxSnapshot, cx: &mut Context<Self>) -> bool {
        let mut state = self.state.lock().expect("语言 Buffer 状态锁不应中毒");
        if !state.syntax_map.did_parse(parsed) {
            return false;
        }
        // 插值树被真实解析树替换：派生高亮整体失效。
        state.highlight_cache = Arc::new(HighlightCache::new());
        drop(state);
        cx.emit(LanguageBufferEvent::Reparsed);
        true
    }
}

fn resolve_settings(
    syntax_map: &SyntaxMap,
    tab_override: Option<TabConfig>,
    cx: &App,
) -> Arc<LanguageSettings> {
    let mut settings = LanguageSettings::resolve(syntax_map.language().map(Language::name), cx);
    if let Some(tab) = tab_override {
        Arc::make_mut(&mut settings).tab = tab;
    }
    settings
}

fn first_line(snapshot: &Snapshot) -> String {
    snapshot
        .slice_line(Line::ZERO)
        .expect("文本快照始终至少包含第 0 行")
        .as_str()
        .trim_end_matches(['\r', '\n'])
        .to_owned()
}

#[cfg(test)]
#[path = "tests/language_buffer_tests.rs"]
mod tests;
