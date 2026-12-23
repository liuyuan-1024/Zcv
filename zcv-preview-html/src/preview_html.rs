//! HTML 外部预览：通过系统默认浏览器打开当前 HTML 文档。

mod platform;

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use gpui::{App, AppContext as _, Context, Window};
use zcv_editor::Editor;
use zcv_project::FileSaveConflictPolicy;
use zcv_ui::ToastKind;
use zcv_workspace::{ExternalPreviewProvider, ItemHandle, Workspace, register_external_preview};

pub fn init(cx: &mut App) {
    register_external_preview(HtmlPreviewProvider, cx);
}

fn is_html_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
        })
}

struct HtmlPreviewProvider;

impl ExternalPreviewProvider for HtmlPreviewProvider {
    fn supports(&self, item: &dyn ItemHandle, path: &Path, cx: &App) -> bool {
        is_html_path(path)
            && item.act_as::<Editor>(cx).is_some_and(|editor| {
                editor.entity_id() == item.item_id()
                    && editor
                        .read(cx)
                        .multi_buffer()
                        .read(cx)
                        .singleton_source()
                        .is_some()
            })
    }

    fn label(&self) -> &'static str {
        "在默认浏览器中预览 HTML"
    }

    fn open(
        &self,
        workspace: &mut Workspace,
        item: Box<dyn ItemHandle>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        open_preview(workspace, item, path, window, cx);
    }
}

fn open_preview(
    workspace: &mut Workspace,
    item: Box<dyn ItemHandle>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let save = item.is_dirty(cx).then(|| {
        item.save(
            workspace.project().clone(),
            FileSaveConflictPolicy::Reject,
            window,
            cx,
        )
    });
    cx.spawn(async move |workspace, cx| {
        let save_result = match save {
            Some(task) => task.await.context("保存 HTML 文件失败"),
            None => Ok(()),
        };
        let result = match save_result {
            Ok(()) => {
                cx.background_spawn(async move { platform::open_in_default_browser(&path) })
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result
            && let Some(workspace) = workspace.upgrade()
        {
            workspace.update(cx, |workspace, cx| {
                log::error!("event=浏览器预览HTML失败 error={error:#}");
                workspace.show_toast(
                    ToastKind::Error,
                    format!("在默认浏览器中预览 HTML 失败：{error:#}"),
                    vec![],
                    None,
                    cx,
                );
            });
        }
    })
    .detach();
}

#[cfg(test)]
#[path = "tests/preview_html_tests.rs"]
mod tests;
