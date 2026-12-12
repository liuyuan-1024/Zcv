//! VersionControlPanel 渲染实现与树／工具栏渲染辅助。

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, MouseButton, Render,
    SharedString, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, uniform_list,
};
use zcv_actions::{Commit, ToggleStaged, Uncommit};
use zcv_activity::ActivityPhase;
use zcv_editor::Editor;
use zcv_git::{DiffStat, FileStatus, FileStatusTone};
use zcv_keymap::display_shortcut;
use zcv_path::AbsolutePathBuf;
use zcv_project::{GitOperationKind, GitScanState, RemoteOperationState};
use zcv_theme::{color, radius, scale, typography};
use zcv_ui::{
    Button, ButtonSize, ButtonStyle, Checkbox, Clickable, IconFrame, RowClickAction, Scrollbar,
    SvgIcon, TooltipSpec, TreeDisclosure, TreeNodeRow, TreeRowFrame, TreeState, bar_height,
    content_inset, control_bar, control_inset, row_click_action, selection_border, tree_row_label,
    tree_vertical_inset,
};

use super::{GitRow, GitSection, VersionControlPanel, row_entry_key};
use crate::{branch_picker::BranchPicker, repository_picker::RepositoryPicker};

#[derive(Clone)]
struct GitPanelRenderContext {
    state: Rc<RefCell<TreeState<(GitSection, AbsolutePathBuf), GitRow>>>,
    rows: Rc<[GitRow]>,
    focus: FocusHandle,
    /// 折叠的分区（标题行 chevron 渲染与点击共享）。
    collapsed: Rc<RefCell<HashSet<GitSection>>>,
    /// 条目点击直接调用 Entity 方法。
    weak: WeakEntity<VersionControlPanel>,
}

impl Render for VersionControlPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus_listeners_initialized {
            let focus = self.focus.clone();
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()).detach();
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()).detach();
            self.focus_listeners_initialized = true;
        }
        self.state.borrow_mut().ensure_selected();
        let project = self.project.read(cx);
        let git_store = project.git_store();
        let store = git_store.read(cx);
        let status = store.active_repository_status();
        let content = match status {
            Some(GitScanState::Ready(_)) => {
                let rows = self.state.borrow().row_snapshot();
                let render_context = GitPanelRenderContext {
                    state: Rc::clone(&self.state),
                    rows,
                    focus: self.focus.clone(),
                    collapsed: Rc::clone(&self.collapsed_sections),
                    weak: cx.weak_entity(),
                };
                // 列表占满剩余高度；底部提交区存在时收缩。
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        render_list(
                            &self.scroll_handle,
                            &self.scrollbar,
                            render_context,
                            self.changes_tree_is_focused(window),
                            window,
                            cx,
                        )
                        .into_any_element(),
                    )
                    .into_any_element()
            }
            Some(GitScanState::Pending) => render_centered_message("正在读取 Git 状态…", cx),
            Some(GitScanState::Failed(error)) => render_centered_message(error.clone(), cx),
            None if project.roots().next().is_none() => {
                render_centered_message("未打开项目文件夹", cx)
            }
            None => match store.repository_discovery() {
                GitScanState::Pending => render_centered_message("正在检测 Git 仓库…", cx),
                GitScanState::Failed(error) => render_centered_message(error.clone(), cx),
                GitScanState::Ready(()) => {
                    render_empty_state(cx.weak_entity(), cx).into_any_element()
                }
            },
        };

        let mut body = div().size_full().flex().flex_col();
        let mut footer = None;
        if let Some(workdir) = store.active_repository_workdir() {
            let snapshot = status.and_then(GitScanState::ready);
            body = body.child(render_repository_header(
                self.repository_picker.clone(),
                self.branch_picker.clone(),
                snapshot.map(|snapshot| snapshot.branch.is_some() || snapshot.head.is_some()),
                store.remote_operation_state(),
                cx.weak_entity(),
                window,
                cx,
            ));
            if let Some(snapshot) = snapshot {
                body = body.child(render_stats_row(
                    store.diff_stat_for_repository(workdir),
                    cx.weak_entity(),
                    window,
                    cx,
                ));
                let key = AbsolutePathBuf::new(workdir.to_path_buf())
                    .expect("仓库工作目录必须是绝对路径");
                footer = self.commit_states.get(&key).map(|state| {
                    render_commit_footer(
                        &state.editor,
                        snapshot.last_commit_message.as_deref(),
                        store.has_staged_changes(workdir),
                        cx.weak_entity(),
                        window,
                        cx,
                    )
                });
            }
        }
        body = body.child(content);
        if let Some(footer) = footer {
            body = body.child(footer);
        }
        div()
            .size_full()
            .track_focus(&self.focus)
            .key_context(self.dispatch_context(window, cx))
            .tab_index(0)
            .on_action(cx.listener(Self::handle_select_prev))
            .on_action(cx.listener(Self::handle_select_next))
            .on_action(cx.listener(Self::handle_collapse))
            .on_action(cx.listener(Self::handle_expand))
            .on_action(cx.listener(Self::handle_activate))
            .on_action(cx.listener(Self::handle_init_repository))
            .on_action(cx.listener(Self::handle_toggle_staged))
            .on_action(cx.listener(Self::handle_discard_changes))
            .on_action(cx.listener(Self::handle_copy_path))
            .on_action(cx.listener(Self::handle_copy_relative_path))
            .on_action(cx.listener(Self::handle_commit))
            .on_action(cx.listener(Self::handle_uncommit))
            .child(body)
            .children(self.context_menu.as_ref().map(|deployed| {
                let weak = cx.weak_entity();
                zcv_ui::overlay(window)
                    .anchor(zcv_ui::OverlayAnchor::AtPosition(deployed.position))
                    .min_width(zcv_ui::ContextMenu::SUGGESTED_WIDTH)
                    .outside(zcv_ui::OverlayOutside::Passthrough(Box::new(
                        move |_, window, cx| {
                            let _ =
                                weak.update(cx, |panel, cx| panel.dismiss_context_menu(window, cx));
                        },
                    )))
                    .child(deployed.menu.clone())
            }))
    }
}

// ═══ 私有渲染辅助函数 ═══════════════════════════════════════════

/// 仓库标题行：项目名按钮打开仓库选择器，分支名按钮打开当前仓库分支选择器，
/// 右侧依次是拉取、推送、同步入口。
fn render_repository_header(
    repository_picker: Entity<RepositoryPicker>,
    branch_picker: Entity<BranchPicker>,
    has_branch: Option<bool>,
    remote_state: RemoteOperationState,
    weak: WeakEntity<VersionControlPanel>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let colors = color::current(cx);
    let branch = has_branch.map(|has_branch| {
        if has_branch {
            div()
                .debug_selector(|| "version-control-branch-button".into())
                .child(branch_picker)
                .into_any_element()
        } else {
            Button::text("version-control.branch", "无分支")
                .label("当前仓库没有分支")
                .disabled(true)
                .color(colors.text_muted)
                .into_any_element()
        }
    });
    control_bar(window, cx)
        .id(ElementId::Name("version-control-repository-header".into()))
        .min_h(bar_height(window, cx))
        .border_b_1()
        .border_color(colors.border)
        .flex_wrap()
        .gap_x(scale::S6)
        .gap_y(scale::S2)
        .text_color(colors.text)
        .child(
            div()
                .debug_selector(|| "version-control-repository-button".into())
                .flex_none()
                .max_w_full()
                .child(repository_picker),
        )
        .when_some(branch, |header, branch| {
            header.child(
                div()
                    .flex()
                    .flex_none()
                    .max_w_full()
                    .items_center()
                    .gap(scale::S6)
                    .child(div().flex_none().text_color(colors.text_muted).child("/"))
                    .child(div().min_w_0().child(branch)),
            )
        })
        .when(remote_state.has_remote, |header| {
            header.child(
                render_remote_operations(remote_state, weak)
                    .debug_selector(|| "version-control-remote-operations".into())
                    .flex_none()
                    .ml_auto(),
            )
        })
}

/// 拉取、推送、同步按钮：只对活动仓库的远程状态生效。
fn render_remote_operations(
    state: RemoteOperationState,
    weak: WeakEntity<VersionControlPanel>,
) -> Div {
    let mut buttons = div().flex().items_center().gap(scale::S2);
    let busy = state.operation.is_some();
    let operation_label = remote_operation_label(&state);
    if state.behind > 0 {
        let weak = weak.clone();
        buttons = buttons.child(
            Button::icon_text(
                "version-control-git-pull",
                "icons/arrow_down.svg",
                state.behind.to_string(),
            )
            .label(operation_label.unwrap_or("拉取"))
            .disabled(busy)
            .on_click(move |_, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |panel, cx| {
                        panel.run_git_operation(GitOperationKind::Pull, window, cx);
                    });
                }
            }),
        );
    }
    if state.ahead > 0 {
        let weak = weak.clone();
        buttons = buttons.child(
            Button::icon_text(
                "version-control-git-push",
                "icons/arrow_up.svg",
                state.ahead.to_string(),
            )
            .label(operation_label.unwrap_or("推送"))
            .disabled(busy)
            .on_click(move |_, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |panel, cx| {
                        panel.run_git_operation(GitOperationKind::Push, window, cx);
                    });
                }
            }),
        );
    }
    let weak = weak;
    buttons.child(
        Button::icon("version-control-git-sync", "icons/arrow_circle.svg")
            .label(operation_label.unwrap_or("同步"))
            .disabled(busy)
            .on_click(move |_, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |panel, cx| {
                        panel.run_git_operation(GitOperationKind::Fetch, window, cx);
                    });
                }
            }),
    )
}

fn remote_operation_label(state: &RemoteOperationState) -> Option<&'static str> {
    let operation = state.operation?;
    Some(match state.phase.unwrap_or(ActivityPhase::Queued) {
        ActivityPhase::Queued => match operation {
            GitOperationKind::Fetch => "等待同步…",
            GitOperationKind::Pull => "等待拉取…",
            GitOperationKind::Push => "等待推送…",
        },
        ActivityPhase::Running => match operation {
            GitOperationKind::Fetch => "正在同步…",
            GitOperationKind::Pull => "正在拉取…",
            GitOperationKind::Push => "正在推送…",
        },
        ActivityPhase::Cancelling => "正在取消远程操作…",
        ActivityPhase::Confirming => "正在确认远端状态…",
    })
}

/// 面板统计行：活动仓库的新增/删除行数，右侧是版本控制图入口。
fn render_stats_row(
    total: DiffStat,
    weak: WeakEntity<VersionControlPanel>,
    window: &Window,
    cx: &App,
) -> Div {
    let colors = color::current(cx);
    let graph_button = Button::icon("version-control-git-graph", "icons/git_graph.svg")
        .label("版本控制图")
        .on_click(move |_, window, cx| {
            if let Some(panel) = weak.upgrade() {
                panel.update(cx, |panel, cx| panel.open_git_graph(window, cx));
            }
        });

    let counts = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .max_w_full()
        .items_center()
        .gap_y(scale::S2)
        .child(
            IconFrame::new(SvgIcon::new("icons/diff.svg").color(colors.icon_muted))
                .id(ElementId::Name("version-control-total-diff".into()))
                .label("变更行数统计"),
        )
        .when(total.added > 0 || total.deleted > 0, |counts| {
            // 复用 IconFrame 单侧透明留白作为数字间距，使 `±` 到 `+N` 与 `+N` 到 `−M` 等距。
            let number_gap = content_inset(window) - control_inset(window, cx);
            counts.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(number_gap)
                    .gap_y(scale::S2)
                    .child(
                        div()
                            .text_color(colors.version_control_added)
                            .child(format!("+{}", total.added)),
                    )
                    .child(
                        div()
                            .text_color(colors.version_control_deleted)
                            .child(format!("−{}", total.deleted)),
                    ),
            )
        });

    control_bar(window, cx)
        .min_h(bar_height(window, cx))
        .border_b_1()
        .border_color(colors.border)
        .flex_wrap()
        .gap_x(scale::S6)
        .gap_y(scale::S2)
        .child(counts.debug_selector(|| "version-control-diff-counts".into()))
        .child(
            div()
                .debug_selector(|| "version-control-git-graph-button".into())
                .ml_auto()
                .flex_none()
                .child(graph_button),
        )
}

fn render_list(
    scroll_handle: &UniformListScrollHandle,
    scrollbar: &Scrollbar<UniformListScrollHandle>,
    render_context: GitPanelRenderContext,
    changes_tree_focused: bool,
    window: &Window,
    cx: &App,
) -> gpui::UniformList {
    let handle = scroll_handle.clone();
    let len = render_context.rows.len();
    uniform_list("version-control-list", len, move |range, window, cx| {
        let state = render_context.state.borrow();
        let rows = &render_context.rows;
        let selected = state.selected().cloned();
        range
            .filter_map(|index| {
                rows.get(index).map(|row| {
                    let sel = row_entry_key(row) == selected;
                    div()
                        .id(("version-control-context-row", index))
                        .debug_selector(move || format!("version-control-list-row-{index}"))
                        .on_mouse_down(MouseButton::Right, {
                            let weak = render_context.weak.clone();
                            let target = row.clone();
                            move |event, window, cx| {
                                let _ = weak.update(cx, |panel, cx| {
                                    panel.deploy_context_menu(&target, event.position, window, cx)
                                });
                                cx.stop_propagation();
                            }
                        })
                        .child(render_row(
                            row,
                            sel,
                            changes_tree_focused,
                            &render_context,
                            window,
                            cx,
                        ))
                        .into_any_element()
                })
            })
            .collect()
    })
    .size_full()
    .py(tree_vertical_inset(window, cx))
    .track_scroll(&handle)
    .with_decoration(scrollbar.clone())
}

fn render_row(
    row: &GitRow,
    sel: bool,
    changes_tree_focused: bool,
    render_context: &GitPanelRenderContext,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    match row {
        // 分组头：不可选择；
        // 行首 chevron 折叠/展开分区，行尾复选框全选/取消全选（空分区不显示复选框）。
        GitRow::Header {
            section,
            file_count,
        } => {
            let is_collapsed = render_context.collapsed.borrow().contains(section);
            let weak = render_context.weak.clone();
            let section = *section;
            let checkbox_weak = weak.clone();
            let disclosure_weak = weak.clone();
            let show_checkbox = section != GitSection::Conflict && *file_count > 0;
            let mut frame = TreeRowFrame::default()
                .leading_control(TreeDisclosure::new(
                    ElementId::Name(format!("version-control-section-{section:?}").into()),
                    !is_collapsed,
                    move |cx| {
                        if let Some(panel) = disclosure_weak.upgrade() {
                            panel.update(cx, |panel, cx| {
                                panel.toggle_section_collapsed(section, cx);
                            });
                        }
                    },
                ))
                .content(section.label());
            if show_checkbox {
                // 已暂存组显示勾选（点击 = 全部取消暂存）、未暂存组显示未勾选（点击 = 全部暂存）。
                let colors = color::current(cx);
                let count_size = window.rem_size() * 0.75;
                let count_label = div()
                    .flex_none()
                    .px(scale::S4)
                    .rounded(radius::R4)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface_background)
                    .text_color(colors.text_muted)
                    .text_size(count_size)
                    .line_height(typography::ui_line_at(count_size, cx))
                    .child(file_count.to_string());
                frame = frame.trailing(count_label).trailing(
                    Checkbox::new(
                        ElementId::Name(
                            format!("version-control-header-checkbox-{section:?}").into(),
                        ),
                        section == GitSection::Staged,
                    )
                    .tooltip(if section == GitSection::Staged {
                        "全部取消暂存"
                    } else {
                        "全部暂存"
                    })
                    .on_click(move |_window, cx| {
                        if let Some(panel) = checkbox_weak.upgrade() {
                            panel.update(cx, |panel, cx| {
                                panel.toggle_section_all(section, cx);
                            });
                        }
                    }),
                );
            }
            frame
                .render(window, cx)
                .id(ElementId::Name(
                    format!("version-control-header-row-{section:?}").into(),
                ))
                .text_color(color::current(cx).text_muted)
                .cursor_pointer()
                .hover(|style| style.bg(color::current(cx).element_hover))
                // 整行点击折叠/展开。
                .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
                    if let Some(panel) = weak.upgrade() {
                        panel.update(cx, |panel, cx| {
                            panel.toggle_section_collapsed(section, cx);
                        });
                    }
                })
                .into_any_element()
        }
        // 空分组提示只是树内容的一部分，不参与选择、焦点或鼠标交互。
        GitRow::Empty(section) => TreeRowFrame::default()
            .content(section.empty_message())
            .render(window, cx)
            .text_color(color::current(cx).text_placeholder)
            .into_any_element(),
        GitRow::Entry(entry) => {
            let section = entry.section;
            let path = entry.path.clone();
            let is_dir = entry.is_dir;
            let name = entry.name.clone();
            let status_color = entry.status.and_then(|status| {
                let colors = color::current(cx);
                status.display_tone().map(|tone| match tone {
                    FileStatusTone::Conflict => colors.status_conflict,
                    FileStatusTone::Deleted => colors.version_control_deleted,
                    FileStatusTone::Modified => colors.version_control_modified,
                    FileStatusTone::Added => colors.version_control_added,
                    FileStatusTone::Ignored => colors.text_placeholder,
                })
            });
            // 删除线只作用于文件行。
            let is_deleted = !is_dir && entry.status.is_some_and(|status| status.is_deleted());
            // 文件名按 git 状态着色（删除文件加删除线）。
            let content = tree_row_label(name)
                .when_some(status_color, |label, label_color| {
                    label.text_color(label_color)
                })
                .when(is_deleted, |label| label.line_through());
            let diff_stat = entry.diff_stat;
            // 行尾改动计数（目录行为子项求和；全零不显示，如 untracked 文件）。
            // 加减分别用 git 状态色：+ 新增色、− 删除色。
            let colors = color::current(cx);
            // 行尾暂存复选框（在改动计数之后）。
            let checkbox = if entry.status == Some(FileStatus::Unmerged) {
                None
            } else {
                Some(
                    Checkbox::new(
                        ElementId::Name(
                            // id 带分组：部分暂存文件同时在两组出现时，两个复选框共享元素 state 会互相干扰。
                            format!("version-control-checkbox-{:?}-{}", section, path.display())
                                .into(),
                        ),
                        section == GitSection::Staged,
                    )
                    .tooltip(if section == GitSection::Staged {
                        "取消暂存"
                    } else {
                        "暂存"
                    })
                    .shortcut(display_shortcut(&ToggleStaged, cx))
                    .on_click({
                        let weak = render_context.weak.clone();
                        let path = path.clone();
                        move |_window, cx| {
                            if let Some(panel) = weak.upgrade() {
                                panel.update(cx, |panel, cx| {
                                    // 复选框会阻止行点击事件，必须显式把被操作的行设为选中项；
                                    // 目录暂存后整棵子树会重排，否则选中迁移会基于旧行。
                                    panel.state.borrow_mut().select((section, path.clone()));
                                    panel.toggle_staged_for(section, &path, cx);
                                });
                            }
                        }
                    })
                    .into_any_element(),
                )
            };
            let mut node =
                TreeNodeRow::new(entry.depth, &entry.path, is_dir, entry.expanded, content);
            if diff_stat.added > 0 || diff_stat.deleted > 0 {
                node = node
                    .trailing(
                        div()
                            .text_color(colors.version_control_added)
                            .child(format!("+{}", diff_stat.added)),
                    )
                    .trailing(
                        div()
                            .text_color(colors.version_control_deleted)
                            .child(format!("−{}", diff_stat.deleted)),
                    );
            }
            if let Some(checkbox) = checkbox {
                node = node.trailing(checkbox);
            }
            node.frame(window, cx)
                .selected(sel)
                .interactive(
                    ElementId::Name(
                        format!("version-control-row-{:?}-{}", section, entry.path.display())
                            .into(),
                    ),
                    window,
                    cx,
                )
                .when(!is_dir, |el| {
                    el.debug_selector(|| "version-control-file-row".into())
                })
                .when(sel && changes_tree_focused, |el| {
                    el.child(
                        selection_border(window, cx)
                            .debug_selector(|| "version-control-selection-border".into()),
                    )
                })
                .on_mouse_down(MouseButton::Left, {
                    let focus = render_context.focus.clone();
                    let weak = render_context.weak.clone();
                    move |event, window, cx| {
                        window.focus(&focus, cx);
                        if let Some(panel) = weak.upgrade() {
                            panel.update(cx, |panel, cx| {
                                panel
                                    .state
                                    .borrow_mut()
                                    .move_cursor((section, path.clone()));
                                match row_click_action(is_dir, event.click_count) {
                                    RowClickAction::Toggle => {
                                        panel.activate_selected(true, window, cx)
                                    }
                                    RowClickAction::Preview => {
                                        panel.activate_selected(false, window, cx)
                                    }
                                    RowClickAction::Activate => {
                                        panel.activate_selected(true, window, cx)
                                    }
                                }
                            });
                        }
                        cx.stop_propagation();
                    }
                })
                .into_any_element()
        }
    }
}

fn render_commit_footer(
    editor: &Entity<Editor>,
    last_commit_message: Option<&str>,
    has_staged_changes: bool,
    weak: WeakEntity<VersionControlPanel>,
    window: &Window,
    cx: &App,
) -> Div {
    let colors = color::current(cx);
    let message = editor.read(cx).text(cx);
    // is_some 提前提取：when 闭包是 'static，不能捕获 &str 借用。
    let has_last_commit = last_commit_message.is_some();
    // child 接受 'static 内容，&str 借用先转为 owned。
    let last_commit_text = last_commit_message.unwrap_or("暂无提交").to_string();
    let content_pad = content_inset(window);
    div()
        .border_t_1()
        .border_color(colors.border)
        .flex()
        .flex_col()
        // 提交信息编辑器（observe 已让按键即时触发重绘）。
        .child(
            div()
                .bg(colors.editor_background)
                .flex()
                .flex_col()
                .child(div().pt(content_pad).px(content_pad).child(editor.clone()))
                // 容器内底部 commit-footer：提交按钮（空消息时淡显，点击由 handler 兜底聚焦回编辑器）。
                .child(
                    div()
                        .id("version-control-commit-footer")
                        .p(content_pad)
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .debug_selector(|| "version-control-commit-button".into())
                                .child(
                                    Button::text("version-control-commit", "提交")
                                        .size(ButtonSize::Medium)
                                        .style(ButtonStyle::Solid)
                                        .disabled(!has_staged_changes)
                                        .label("提交当前暂存")
                                        .shortcut(display_shortcut(&Commit, cx))
                                        .color(if message.trim().is_empty() {
                                            colors.text_muted
                                        } else {
                                            colors.text
                                        })
                                        .on_click({
                                            let weak = weak.clone();
                                            move |_, window, cx| {
                                                if let Some(panel) = weak.upgrade() {
                                                    panel.update(cx, |panel, cx| {
                                                        panel.handle_commit(&Commit, window, cx);
                                                    });
                                                }
                                            }
                                        }),
                                ),
                        ),
                ),
        )
        // 上次提交信息（左右均含交互控件：`Clickable` 文本与撤销 `Button::icon`，用 `control_bar` + `bar_height` 与底栏对齐）。
        .child(
            control_bar(window, cx)
                .h(bar_height(window, cx))
                .border_t_1()
                .border_color(colors.border)
                .gap(scale::S6)
                .child(
                    Clickable::new("version-control-last-commit")
                        .flex_grow()
                        .tooltip(if has_last_commit {
                            TooltipSpec::from_lines([format!("最近提交：{last_commit_text}")])
                        } else {
                            TooltipSpec::default()
                        })
                        .child(
                            div()
                                .overflow_hidden()
                                .truncate()
                                .text_color(if has_last_commit {
                                    colors.text
                                } else {
                                    colors.text_muted
                                })
                                .child(last_commit_text),
                        ),
                )
                // 撤销按钮：仅在有提交时显示（无提交时 uncommit 无意义）。
                // hover 提示"撤销提交"。
                .when(has_last_commit, |element| {
                    element.child(
                        div()
                            .debug_selector(|| "version-control-uncommit-button".into())
                            .child(
                                Button::icon("version-control-uncommit", "icons/undo.svg")
                                    .label("撤销提交")
                                    .on_click({
                                        let weak = weak.clone();
                                        move |_, window, cx| {
                                            if let Some(panel) = weak.upgrade() {
                                                panel.update(cx, |panel, cx| {
                                                    panel.handle_uncommit(&Uncommit, window, cx);
                                                });
                                            }
                                        }
                                    }),
                            ),
                    )
                }),
        )
}

fn centered_placeholder(cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(scale::S6)
        .text_color(color::current(cx).text_placeholder)
}

fn render_centered_message(message: impl Into<SharedString>, cx: &App) -> AnyElement {
    centered_placeholder(cx)
        .child(message.into())
        .into_any_element()
}

fn render_empty_state(panel: WeakEntity<VersionControlPanel>, cx: &App) -> Div {
    let colors = color::current(cx);
    centered_placeholder(cx).child("没有 Git 仓库").child(
        div()
            .id("version-control-init")
            .debug_selector(|| "version-control-init".into())
            .p(scale::S6)
            .rounded(radius::R6)
            .border_1()
            .border_color(colors.border)
            .bg(colors.panel_background)
            .text_color(colors.text)
            .cursor_pointer()
            .hover(|style| style.bg(colors.element_hover))
            .child("初始化仓库")
            .on_click(move |_, _, cx| {
                panel.update(cx, |panel, cx| panel.init_repository(cx)).ok();
            }),
    )
}
