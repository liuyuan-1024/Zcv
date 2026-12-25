//! 文件显示 Provider：所有普通文件通过同一 Editor 和 FileDisplay 选择文本或默认页面。
//!
//! 打开文件时工作区经 ItemProvider 注册表分发到本 provider，使 Workspace 不直接依赖 Editor 类型。

use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Entity, Task};
use zcv_multi_buffer::MultiBuffer;
use zcv_path::normalize_for_comparison;
use zcv_project::{Project, ProjectEvent, translate_path};
use zcv_workspace::{DefaultPage, ItemHandle, ItemProvider, LoadedFile};

use crate::{Editor, FileDisplay, FileDisplayContent, FileDisplayEntry};

/// 普通文件共用显示入口，包含无扩展名文本与无法解码的文件。
pub(crate) struct FileDisplayProvider;

impl ItemProvider for FileDisplayProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        !path.is_dir()
    }

    fn load(
        &self,
        path: PathBuf,
        project: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        let path = match normalize_for_comparison(&path) {
            Ok(path) => path.into_path_buf(),
            Err(error) => return Task::ready(Err(error.into())),
        };
        let language_buffer = match project.update(cx, |project, cx| project.open_buffer(&path, cx))
        {
            Ok(language_buffer) => language_buffer,
            Err(error) if error.unsupported_reason().is_some() => {
                let loaded = LoadedFile::new(path.clone(), move |cx| {
                    let editor = cx.new(|cx| {
                        let multi = cx.new(MultiBuffer::empty_tree_ordered);
                        let mut editor = Editor::for_multi_buffer(multi, cx);
                        editor.set_file_display(
                            FileDisplay::single(FileDisplayEntry {
                                path: path.clone(),
                                display_path: path.clone(),
                                content: FileDisplayContent::DefaultPage(
                                    DefaultPage::unsupported_file(path),
                                ),
                            }),
                            cx,
                        );
                        cx.subscribe(&project, |editor, _, event, cx| {
                            if let ProjectEvent::PathChanged { from, to } = event {
                                let path =
                                    editor.file_path(cx).expect("默认文件页面必须有文件位置");
                                if path.starts_with(from) {
                                    let path = translate_path(&path, from, to);
                                    editor.set_file_display(
                                        FileDisplay::single(FileDisplayEntry {
                                            path: path.clone(),
                                            display_path: path.clone(),
                                            content: FileDisplayContent::DefaultPage(
                                                DefaultPage::unsupported_file(path),
                                            ),
                                        }),
                                        cx,
                                    );
                                    cx.emit(crate::EditorEvent::PathChanged);
                                }
                            }
                        })
                        .detach();
                        editor
                    });
                    Box::new(editor) as Box<dyn ItemHandle>
                });
                return Task::ready(Ok(loaded));
            }
            Err(error) => return Task::ready(Err(error.into())),
        };
        // 普通编辑器统一经 `singleton` 构建独立组合文档（整文件可编辑 excerpt）：
        // 项目共享 LanguageBuffer 只作为工作区源，展开 diff hunk 时的 set_excerpts 只影响本组合文档，不污染项目共享文档（DiffView 等仍引用同一 LanguageBuffer）。
        let path = language_buffer
            .read(cx)
            .file_path()
            .expect("文件显示必须使用文档模型的规范路径身份");
        let loaded = LoadedFile::new(path.clone(), move |cx| {
            let store = project.read(cx).git_store();
            let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer.clone(), cx));
            let editor = cx.new(|cx| {
                let mut editor = Editor::for_multi_buffer(multi_buffer, cx);
                editor.bind_annotations(project.clone(), cx);
                editor.bind_file_git_diff(language_buffer, store, cx);
                editor.set_file_display(
                    FileDisplay::single(FileDisplayEntry {
                        path: path.clone(),
                        display_path: path,
                        content: FileDisplayContent::Text,
                    }),
                    cx,
                );
                editor
            });
            Box::new(editor) as Box<dyn ItemHandle>
        });
        Task::ready(Ok(loaded))
    }
}

/// 注册文件显示 Provider；可重复调用（按具体 Provider 类型去重）。
pub(crate) fn init(cx: &mut App) {
    zcv_workspace::register_item_provider(FileDisplayProvider, cx);
}

#[cfg(test)]
#[path = "tests/item_provider_tests.rs"]
mod tests;
