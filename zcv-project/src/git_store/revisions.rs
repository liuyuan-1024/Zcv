//! HEAD／index 修订文档的按路径共享加载、代次去重与刷新。

use std::{collections::BTreeSet, mem, path::Path, sync::Arc};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, Context, Entity, Task};
use zcv_git::GitRevision;
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer};
use zcv_path::{AbsolutePathBuf, normalize_for_comparison};
use zcv_text::{Buffer, BufferConfig};

use super::{GitStore, GitStoreEvent, diff::snapshot_text, repository_working_directory};
use crate::text_file::{UnsupportedTextReason, decode_to_string};

#[derive(Clone)]
pub(super) enum RevisionDocument {
    Present(Entity<LanguageBuffer>),
    Unsupported(UnsupportedTextReason),
    Missing {
        /// 缺失修订在 diff 新侧需要一个稳定的空文档实体；普通修订读取仍保持缺失语义。
        empty_diff_source: Option<Entity<LanguageBuffer>>,
    },
}

impl RevisionDocument {
    fn present(&self) -> Option<Entity<LanguageBuffer>> {
        match self {
            Self::Present(document) => Some(document.clone()),
            Self::Missing { .. } | Self::Unsupported(_) => None,
        }
    }

    fn source(&self) -> Option<Entity<LanguageBuffer>> {
        match self {
            Self::Present(document) => Some(document.clone()),
            Self::Missing { empty_diff_source } => empty_diff_source.clone(),
            Self::Unsupported(_) => None,
        }
    }
}

enum LoadedRevision {
    Text {
        text: String,
        text_arc: Arc<str>,
        buffer: Option<Box<Buffer>>,
    },
    Missing,
    Unsupported(UnsupportedTextReason),
}

pub(super) type RevisionKey = (GitRevision, AbsolutePathBuf);
pub type RevisionLoadResult = Result<Option<Entity<LanguageBuffer>>, Arc<anyhow::Error>>;
type RevisionLoad = Shared<Task<RevisionLoadResult>>;

#[derive(Default)]
pub(super) enum RevisionLoading {
    #[default]
    Idle,
    Loading(RevisionLoad),
    Failed(Arc<anyhow::Error>),
}

impl RevisionLoading {
    pub(super) fn active(&self) -> Option<RevisionLoad> {
        match self {
            Self::Loading(load) => Some(load.clone()),
            Self::Idle | Self::Failed(_) => None,
        }
    }
}

/// 同一路径／修订的文档、加载代次与在途任务由 GitStore 一起管理。
#[derive(Default)]
pub(super) struct RevisionState {
    pub(super) document: Option<RevisionDocument>,
    pub(super) generation: u64,
    pub(super) loading: RevisionLoading,
}

impl GitStore {
    /// 读取 HEAD 或 index 文本；同一路径的调用共享在途加载。
    ///
    /// 刷新替换该路径的加载代次。旧调用等待新任务，只有最新代次可以安装文档与 diff 输入。
    pub(crate) fn load_revision_document(
        &mut self,
        revision: GitRevision,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Task<RevisionLoadResult> {
        let path = match normalize_for_comparison(path) {
            Ok(path) => path,
            Err(error) => return Task::ready(Err(Arc::new(error.into()))),
        };
        let key = (revision, path);
        let load = self
            .revision_documents
            .get(&key)
            .and_then(|state| state.loading.active())
            .or_else(|| self.start_revision_load(key, cx));
        match load {
            Some(load) => cx.spawn(async move |_, _| load.await),
            None => Task::ready(Err(Arc::new(anyhow::anyhow!(
                "文件不属于已加载的 Git 仓库"
            )))),
        }
    }

    fn start_revision_load(
        &mut self,
        key: RevisionKey,
        cx: &mut Context<Self>,
    ) -> Option<RevisionLoad> {
        let (revision, path) = key.clone();
        let repository = self.repo_for_path(path.as_path())?.repository.clone();
        let relative =
            repository_working_directory(repository.as_ref()).relative_path(path.as_path())?;
        let revision_spec = match revision {
            GitRevision::Head => format!("HEAD:{relative}"),
            GitRevision::Index => format!(":{relative}"),
        };
        let state = self.revision_documents.entry(key.clone()).or_default();
        let needs_buffer = state
            .document
            .as_ref()
            .and_then(RevisionDocument::source)
            .is_none();
        state.generation = state.generation.wrapping_add(1).max(1);
        let generation = state.generation;
        let loaded = self.background.spawn(async move {
            let contents = repository.load_revisions(&[&revision_spec])?;
            let Some(content) = contents.into_iter().next().flatten() else {
                return Ok::<_, anyhow::Error>(LoadedRevision::Missing);
            };
            let text = match decode_to_string(content.as_slice()) {
                Ok(text) => text,
                Err(error) => match error.unsupported_reason() {
                    Some(reason) => return Ok(LoadedRevision::Unsupported(reason)),
                    None => return Err(error.into()),
                },
            };
            let text_arc = Arc::from(zcv_text::normalize_to_lf(text.clone()));
            let buffer = needs_buffer
                .then(|| Buffer::from_text(text.clone(), BufferConfig::default()).map(Box::new))
                .transpose()?;
            Ok(LoadedRevision::Text {
                text,
                text_arc,
                buffer,
            })
        });
        let task_key = key.clone();
        let task = cx
            .spawn(async move |this, cx| {
                let mut loaded = loaded.await.map_err(Arc::new);
                let edit_text = match loaded.as_mut().ok() {
                    Some(LoadedRevision::Text { text, .. }) => Some(mem::take(text)),
                    Some(LoadedRevision::Missing) => Some(String::new()),
                    Some(LoadedRevision::Unsupported(_)) | None => None,
                };
                let source = this
                    .update(cx, |store, _| {
                        let state = store.revision_documents.get(&key)?;
                        (state.generation == generation && edit_text.is_some())
                            .then(|| state.document.as_ref().and_then(RevisionDocument::source))
                            .flatten()
                    })
                    .ok()
                    .flatten();
                let edited = if let (Some(source), Some(edit_text)) = (&source, edit_text) {
                    match source
                        .update(cx, |source, cx| source.snapshot_with_text(edit_text, cx))
                        .await
                    {
                        Ok(edited) => Some(edited),
                        Err(error) => {
                            loaded = Err(Arc::new(error.into()));
                            None
                        }
                    }
                } else {
                    None
                };
                let installed = this.update(cx, |store, cx| {
                    let state = store
                        .revision_documents
                        .get(&key)
                        .expect("加载任务必须有修订状态");
                    if state.generation != generation {
                        return match &state.loading {
                            RevisionLoading::Loading(current) => Err(current.clone()),
                            RevisionLoading::Failed(error) => Ok(Err(error.clone())),
                            RevisionLoading::Idle => Ok(Ok(state
                                .document
                                .as_ref()
                                .and_then(RevisionDocument::present))),
                        };
                    }
                    if let Err(error) = loaded {
                        store.revision_documents.get_mut(&key).unwrap().loading =
                            RevisionLoading::Failed(error.clone());
                        cx.emit(GitStoreEvent::RevisionLoadFailed(format!(
                            "读取 Git 修订失败（{}，{revision:?}）：{error:#}",
                            path.display()
                        )));
                        return Ok(Err(error));
                    }
                    let loaded = loaded.expect("读取失败已提前返回");
                    // 版本检查覆盖读取、文本差异计算和语法解析，安装与 diff 推送在同一轮更新中完成。
                    if let (Some(source), Some(edited)) = (&source, edited) {
                        let result = source.update(cx, |source, cx| {
                            source.fast_forward(edited, cx)?;
                            source.did_save(&source.text_snapshot(), cx);
                            Ok::<_, zcv_text::TextError>(())
                        });
                        if let Err(error) = result {
                            let error = Arc::new(anyhow::Error::from(error));
                            store.revision_documents.get_mut(&key).unwrap().loading =
                                RevisionLoading::Failed(error.clone());
                            cx.emit(GitStoreEvent::RevisionLoadFailed(format!(
                                "安装 Git 修订失败（{}，{revision:?}）：{error:#}",
                                path.display()
                            )));
                            return Ok(Err(error));
                        }
                    }
                    let document =
                        store.store_revision_document(revision, path, loaded, source, cx);
                    store.revision_documents.get_mut(&key).unwrap().loading = RevisionLoading::Idle;
                    Ok(Ok(document))
                });
                match installed {
                    Ok(Ok(document)) => document,
                    Ok(Err(current)) => current.await,
                    Err(error) => Err(Arc::new(error)),
                }
            })
            .shared();
        self.revision_documents.get_mut(&task_key).unwrap().loading =
            RevisionLoading::Loading(task.clone());
        Some(task)
    }

    /// 安装修订存在性与文本。文件删除／恢复时仍保留被 diff 引用的同一个源实体。
    fn store_revision_document(
        &mut self,
        revision: GitRevision,
        path: AbsolutePathBuf,
        loaded: LoadedRevision,
        source: Option<Entity<LanguageBuffer>>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<LanguageBuffer>> {
        let key = (revision, path.clone());
        let (document, diff_text_update) = match loaded {
            LoadedRevision::Missing => (
                RevisionDocument::Missing {
                    empty_diff_source: source,
                },
                Some(None),
            ),
            LoadedRevision::Unsupported(reason) => (RevisionDocument::Unsupported(reason), None),
            LoadedRevision::Text {
                text_arc, buffer, ..
            } => (
                RevisionDocument::Present(source.unwrap_or_else(|| {
                    let buffer = *buffer.expect("新修订文档必须由后台准备文本 Buffer");
                    let registry = Arc::clone(&self.language_registry);
                    cx.new(|cx| {
                        LanguageBuffer::new(
                            buffer,
                            Some(FileHandle::new(
                                path.as_path().to_path_buf(),
                                FileDiskState::Historic,
                            )),
                            registry,
                            cx,
                        )
                    })
                })),
                Some(Some(text_arc)),
            ),
        };
        let present = document.present();
        let state = self.revision_documents.get_mut(&key).unwrap();
        let was_unsupported = state
            .document
            .as_ref()
            .map(|document| matches!(document, RevisionDocument::Unsupported(_)));
        let is_unsupported = matches!(document, RevisionDocument::Unsupported(_));
        state.document = Some(document);
        if revision == GitRevision::Index
            && self.pending_index.get(&path).is_some_and(|pending| {
                Some(pending.base.as_ref())
                    != diff_text_update.as_ref().and_then(|text| text.as_deref())
            })
        {
            self.pending_index.remove(&path);
        }
        if let Some(text) = diff_text_update {
            self.push_revision_text_to_diffs(revision, &path, text, cx);
        }
        if was_unsupported.is_some_and(|previous| previous != is_unsupported) {
            cx.emit(GitStoreEvent::RevisionSupportChanged);
        }
        present
    }

    /// 读取缓存中的实际修订文档；`None` 表示文件在该修订中缺失或尚未加载。
    ///
    /// 与 [`GitStore::revision_document_loaded`] 搭配区分“未加载”和“确实不存在”。
    pub(crate) fn revision_document(
        &self,
        revision: GitRevision,
        path: &Path,
    ) -> Option<Entity<LanguageBuffer>> {
        self.revision_documents
            .get(&(revision, normalize_for_comparison(path).ok()?))
            .and_then(|state| state.document.as_ref())
            .and_then(RevisionDocument::present)
    }

    /// 修订文档的 diff 新侧；修订缺失时返回 GitStore 拥有的稳定空语言文档。
    ///
    /// 空侧与工作区 Buffer 身份分离，因此 index 缺失时不会误用同路径的磁盘文件。
    pub(crate) fn revision_diff_document(
        &mut self,
        revision: GitRevision,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<Entity<LanguageBuffer>> {
        let key = (revision, normalize_for_comparison(path).ok()?);
        let language_registry = Arc::clone(&self.language_registry);
        let absolute_path = key.1.as_path().to_path_buf();
        match self.revision_documents.get_mut(&key)?.document.as_mut()? {
            RevisionDocument::Present(document) => Some(document.clone()),
            RevisionDocument::Unsupported(_) => None,
            RevisionDocument::Missing { empty_diff_source } => {
                if let Some(document) = empty_diff_source {
                    return Some(document.clone());
                }
                let buffer = Buffer::from_text(String::new(), BufferConfig::default())
                    .expect("缺失修订的 diff 空侧必须能创建 Buffer");
                let document = cx.new(|cx| {
                    LanguageBuffer::new(
                        buffer,
                        Some(FileHandle::new(absolute_path, FileDiskState::Historic)),
                        language_registry,
                        cx,
                    )
                });
                *empty_diff_source = Some(document.clone());
                Some(document)
            }
        }
    }

    /// 修订文档的完整文本；修订尚未加载或文件缺失时返回 None。
    pub(crate) fn revision_text(
        &self,
        revision: GitRevision,
        path: &Path,
        cx: &App,
    ) -> Option<String> {
        let document = self.revision_document(revision, path)?;
        Some(snapshot_text(&document.read(cx).text_snapshot()))
    }

    /// diff 的 index 参照：确认缺失时以空文本参与暂存判定；尚未加载仍为 None。
    pub(crate) fn index_reference_text(&self, path: &Path, cx: &App) -> Option<Arc<str>> {
        let key = (GitRevision::Index, normalize_for_comparison(path).ok()?);
        match self.revision_documents.get(&key)?.document.as_ref()? {
            RevisionDocument::Present(document) => {
                Some(Arc::from(snapshot_text(&document.read(cx).text_snapshot())))
            }
            RevisionDocument::Missing { .. } => Some(Arc::from("")),
            RevisionDocument::Unsupported(_) => None,
        }
    }

    /// 该修订文档是否已经完成一次加载（缺失也算已加载）。
    pub fn revision_document_loaded(&self, revision: GitRevision, path: &Path) -> bool {
        let Ok(path) = normalize_for_comparison(path) else {
            return false;
        };
        self.revision_documents
            .get(&(revision, path))
            .is_some_and(|state| state.document.is_some())
    }

    /// 已读取的修订内容不能作为文本组合进编辑器。
    pub(crate) fn revision_unsupported_reason(
        &self,
        revision: GitRevision,
        path: &Path,
    ) -> Option<UnsupportedTextReason> {
        let path = normalize_for_comparison(path).ok()?;
        match self
            .revision_documents
            .get(&(revision, path))?
            .document
            .as_ref()?
        {
            RevisionDocument::Unsupported(reason) => Some(*reason),
            RevisionDocument::Present(_) | RevisionDocument::Missing { .. } => None,
        }
    }

    /// 修订内容可能变化：对已加载或被共享 diff 引用的路径就地重新读取。
    ///
    /// 未加载且无引用的路径直接跳过——首次读取时拿到的就是当前文本。
    /// 安装时把新文本经 push_revision_text_to_diffs 增量推入同一 diff 实体。
    pub(super) fn refresh_revision_documents(
        &mut self,
        revision: GitRevision,
        paths: &[AbsolutePathBuf],
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        // 目录／仓库元数据事件覆盖其下已加载、正在加载或被 diff 引用的文件。
        let mut targets: BTreeSet<AbsolutePathBuf> = self
            .revision_documents
            .keys()
            .filter(|(cached, path)| {
                *cached == revision
                    && paths
                        .iter()
                        .any(|changed| path.starts_with(changed.as_path()))
            })
            .map(|(_, path)| path.clone())
            .collect();
        targets.extend(
            self.shared_diffs
                .iter()
                .filter(|(key, diff)| {
                    (diff.base_revision == revision || revision == GitRevision::Index)
                        && paths
                            .iter()
                            .any(|changed| key.0.starts_with(changed.as_path()))
                })
                .map(|(key, _)| key.0.clone()),
        );
        for path in targets {
            self.start_revision_load((revision, path), cx);
        }
    }

    /// 刷新某修订下所有已加载或被引用的路径（HEAD 整体改写时使用）。
    pub(super) fn refresh_all_revision_documents(
        &mut self,
        revision: GitRevision,
        cx: &mut Context<Self>,
    ) {
        let mut paths: BTreeSet<AbsolutePathBuf> = self
            .revision_documents
            .keys()
            .filter(|(cached, _)| *cached == revision)
            .map(|(_, path)| path.clone())
            .collect();
        paths.extend(
            self.shared_diffs
                .iter()
                .filter(|(_, diff)| {
                    diff.base_revision == revision || revision == GitRevision::Index
                })
                .map(|(key, _)| key.0.clone()),
        );
        let paths: Vec<AbsolutePathBuf> = paths.into_iter().collect();
        self.refresh_revision_documents(revision, &paths, cx);
    }
}
