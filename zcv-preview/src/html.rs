//! HTML 外部预览：通过系统默认浏览器打开当前 HTML 文档。

mod platform;

use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, Context, Window};
use zcv_ui::ToastKind;
use zcv_workspace::{ExternalPreviewProvider, ItemHandle, Workspace, register_external_preview};

/// 注册 HTML 外部预览 Provider。可重复调用。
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
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        is_html_path(path)
    }

    fn label(&self, cx: &App) -> &'static str {
        zcv_i18n::t(cx, zcv_i18n::key::preview::HTML_OPEN_BROWSER)
    }

    fn open(
        &self,
        workspace: &mut Workspace,
        item: Box<dyn ItemHandle>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let save = item
            .is_dirty(cx)
            .then(|| workspace.save_preview_source(item.as_ref(), window, cx));
        cx.spawn(async move |workspace, cx| {
            let result = async {
                if let Some(task) = save {
                    task.await?;
                }
                cx.background_spawn(async move { platform::open_in_default_browser(&path) })
                    .await
            }
            .await;
            if let Err(error) = result
                && let Some(workspace) = workspace.upgrade()
            {
                workspace.update(cx, |workspace, cx| {
                    log::error!("event=浏览器预览HTML失败 error={error:#}");
                    workspace.show_toast(
                        ToastKind::Error,
                        zcv_i18n::fmt::preview::html_open_failed(cx, format_args!("{error:#}")),
                        vec![],
                        None,
                        cx,
                    );
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
#[path = "html/tests/preview_html_tests.rs"]
mod tests;
