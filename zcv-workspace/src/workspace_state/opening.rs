//! 工作区文件打开、导航和 Item 发布；真实加载由 Provider 完成，标签身份由 Pane 持有。

use super::{ItemNavigation, OpenOptions, OpenRequest, Restoration, Workspace};
use crate::{ItemHandle, Pane, item_provider::load_file, preview};
use gpui::{Context, Entity, Window};
use std::{ops::Range, path::PathBuf, time::Duration};
use zcv_i18n::fmt;
use zcv_ui::ToastKind;

impl Workspace {
    pub(super) fn reopen_closed_tab(
        &mut self,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = pane.update(cx, |pane, cx| pane.begin_reopen_closed_tab(cx)) else {
            return;
        };
        self.activate_pane(pane.clone(), window, cx);
        let restore = self.restore_pane_items(pane.clone(), vec![item], None, window, cx);
        cx.spawn_in(window, async move |workspace, cx| {
            let errors = restore.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                if !workspace.center.contains(&pane) {
                    return;
                }
                pane.update(cx, |pane, cx| pane.finish_reopen_closed_tab(cx));
                if !errors.is_empty() {
                    let joined = errors.join("\n");
                    workspace.show_toast(
                        ToastKind::Error,
                        fmt::workspace::reopen_tab_failed(cx, joined),
                        vec![],
                        Some(Duration::from_secs(5)),
                        cx,
                    );
                } else if pane.read(cx).focus_handle().contains_focused(window, cx) {
                    workspace.activate_pane(pane, window, cx);
                }
            });
        })
        .detach();
    }

    // ═══ 文件打开 ═════════════════════════════════════════════════

    /// 按显式策略打开文件。
    pub fn open_path(
        &mut self,
        path: PathBuf,
        options: OpenOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_paths_now(vec![path], options, None, window, cx);
    }

    /// 按传入顺序打开多个本地文件。
    pub fn open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        options: OpenOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_paths_now(paths, options, None, window, cx);
    }

    /// 打开文件并把文本 Item 定位到指定 UTF-8 字节范围。
    pub fn open_path_at(
        &mut self,
        path: PathBuf,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_paths_now(
            vec![path],
            OpenOptions {
                focus: true,
                transient: false,
            },
            Some(ItemNavigation::ByteRange(range)),
            window,
            cx,
        );
    }

    /// 打开文件并定位到 0-indexed 逻辑行列（列按 Unicode scalar value 计数）。
    pub fn open_path_at_line_column(
        &mut self,
        path: PathBuf,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_paths_now(
            vec![path],
            OpenOptions {
                focus: true,
                transient: false,
            },
            Some(ItemNavigation::LineColumn { line, column }),
            window,
            cx,
        );
    }

    /// 打开一个已经构造完成的工作区 Item。
    pub fn open_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_open_request(OpenRequest::Item(item), window, cx);
    }

    fn submit_open_request(
        &mut self,
        request: OpenRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.restoration, Restoration::Complete { .. }) {
            self.pending_opens.push(request);
        } else {
            self.execute_open_request(request, window, cx);
        }
    }

    pub(super) fn execute_open_request(
        &mut self,
        request: OpenRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            OpenRequest::Paths {
                paths,
                options,
                navigation,
            } => self.execute_open_paths(paths, options, navigation, window, cx),
            OpenRequest::Item(item) => {
                let focus = self
                    .active_pane
                    .update(cx, |pane, cx| pane.open_item(item, false, window, cx));
                window.focus(&focus, cx);
            }
        }
    }

    /// 已完成点击判定后的实际文件打开流程：经 ItemProvider 注册表创建 Item。
    /// 单文件与顺序打开的多个文件共用同一条 Provider、Pane 和错误处理管线。
    fn open_paths_now(
        &mut self,
        paths: Vec<PathBuf>,
        options: OpenOptions,
        navigation: Option<ItemNavigation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_open_request(
            OpenRequest::Paths {
                paths,
                options,
                navigation,
            },
            window,
            cx,
        );
    }

    fn execute_open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        options: OpenOptions,
        navigation: Option<ItemNavigation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut tasks = Vec::new();
        for path in paths {
            let task = load_file(path.clone(), self.project.clone(), cx);
            tasks.push((path, task));
        }
        let pane = self.active_pane.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            let mut navigation = navigation;
            for (path, task) in tasks {
                let item = match task.await {
                    Ok(item) => item,
                    Err(error) => {
                        workspace
                            .update_in(cx, |workspace, _window, cx| {
                                workspace.show_toast(
                                    ToastKind::Error,
                                    fmt::workspace::open_file_failed(
                                        cx,
                                        path.display(),
                                        format_args!("{error:#}"),
                                    ),
                                    vec![],
                                    Some(Duration::from_secs(5)),
                                    cx,
                                );
                            })
                            .ok();
                        continue;
                    }
                };
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        let context = workspace.preview_context(cx);
                        let navigation = navigation.take();
                        let focus = pane.update(cx, |pane, cx| {
                            let source = preview::source_for_file(pane, item, cx);
                            let focus = preview::open_source(
                                pane,
                                source,
                                options.transient,
                                &context,
                                window,
                                cx,
                            );
                            // 打开编排可能复用已经打开的同路径标签。
                            // 导航必须作用于 Pane 最终激活的 Item，而不是可能被丢弃的新建候选 Item。
                            if let Some(navigation) = navigation
                                && let Some(active_item) = pane.active_item()
                            {
                                match navigation {
                                    ItemNavigation::ByteRange(range) => {
                                        active_item.navigate_to_byte_range(range, cx);
                                    }
                                    ItemNavigation::LineColumn { line, column } => {
                                        active_item.navigate_to_line_column(line, column, cx);
                                    }
                                }
                            }
                            focus
                        });
                        if options.focus {
                            window.focus(&focus, cx);
                        }
                    })
                    .ok();
            }
        })
        .detach();
    }
}
