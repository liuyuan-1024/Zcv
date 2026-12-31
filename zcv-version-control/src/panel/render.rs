//! VersionControlPanel 渲染实现与树／工具栏渲染辅助。

use std::{cell::RefCell, path::Path, rc::Rc};

use gpui::{
    AnyElement, App, AvailableSpace, Context, Div, ElementId, Entity, FocusHandle, Pixels, Render,
    SharedString, WeakEntity, Window, div, prelude::*, size, uniform_list,
};
use zcv_actions::{Commit, ToggleStaged};
use zcv_activity::ActivityPhase;
use zcv_editor::Editor;
use zcv_git::{DiffStat, FileStatus};
use zcv_path::AbsolutePathBuf;
use zcv_project::{DiffGrouping, GitOperationKind, GitScanState, RemoteOperationState};
use zcv_theme::{color, scale};
use zcv_ui::{
    BAR_ACTION_GAP, Badge, Button, ButtonSize, ButtonStyle, Checkbox, Clickable, DividerTone,
    IconFrame, MouseInteraction, OUTER_INSET, Surface, SvgIcon, Text, TooltipSpec, TreeDisclosure,
    TreeNodeRow, TreeRowFrame, TreeState, UniformListScroll, bar_actions, bar_height,
    content_inset, control_inset, row_height, selection_border, tree_row_label,
};
use zcv_workspace::OpenOptions;

use super::{COMMIT_LINES, GitRow, ProjectDiffKind, Role, VersionControlPanel, row_entry_key};
use crate::{
    branch_picker::BranchPicker, project_diff::diff_title, repository_picker::RepositoryPicker,
};

#[derive(Clone)]
struct GitPanelRenderContext {
    grouped: bool,
    state: Rc<RefCell<TreeState<(ProjectDiffKind, AbsolutePathBuf), GitRow>>>,
    rows: Rc<[GitRow]>,
    focus: FocusHandle,
    /// 条目点击直接调用 Entity 方法。
    weak: WeakEntity<VersionControlPanel>,
}

impl Render for VersionControlPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.state.borrow_mut().ensure_selected();
        let project = self.project.read(cx);
        let git_store = project.git_store();
        let store = git_store.read(cx);
        let status = store.active_repository_status();
        let rows = self.state.borrow().row_snapshot();
        let has_changes = !rows.is_empty();
        let content = match status {
            Some(GitScanState::Ready(_)) => {
                if rows.is_empty() {
                    centered_placeholder(cx)
                        .debug_selector(|| "version-control-no-changes".into())
                        .child(zcv_i18n::t(cx, zcv_i18n::key::version_control::NO_CHANGES))
                        .into_any_element()
                } else {
                    let render_context = GitPanelRenderContext {
                        grouped: *store.diff_grouping().read(cx) == DiffGrouping::Role,
                        state: Rc::clone(&self.state),
                        rows,
                        focus: self.changes_tree_focus.clone(),
                        weak: cx.weak_entity(),
                    };
                    render_list(
                        &self.scroll,
                        render_context,
                        self.changes_tree_focus.is_focused(window),
                    )
                    .into_any_element()
                }
            }
            Some(GitScanState::Pending) => render_centered_message(
                zcv_i18n::t(cx, zcv_i18n::key::version_control::LOADING_GIT_STATUS),
                cx,
            ),
            Some(GitScanState::Failed(error)) => render_centered_message(error.clone(), cx),
            None if project.roots().next().is_none() => render_centered_message(
                zcv_i18n::t(cx, zcv_i18n::key::version_control::NO_PROJECT_FOLDER),
                cx,
            ),
            None => match store.repository_discovery() {
                GitScanState::Pending => render_centered_message(
                    zcv_i18n::t(cx, zcv_i18n::key::version_control::DETECTING_GIT_REPO),
                    cx,
                ),
                GitScanState::Failed(error) => render_centered_message(error.clone(), cx),
                GitScanState::Ready(()) => {
                    render_empty_state(cx.weak_entity(), cx).into_any_element()
                }
            },
        };
        // 变更树焦点与树级命令始终挂载在内容区容器上（与底部提交区为兄弟节点）：
        // 既保证仓库扫描期间聚焦不丢失，又避免点击提交区把焦点抢回变更树。
        let content = div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.changes_tree_focus)
            .key_context("ChangesList")
            .tab_index(0)
            .on_action(cx.listener(Self::handle_select_prev))
            .on_action(cx.listener(Self::handle_select_next))
            .on_action(cx.listener(Self::handle_collapse))
            .on_action(cx.listener(Self::handle_expand))
            .on_action(cx.listener(Self::handle_activate))
            .on_action(cx.listener(Self::handle_toggle_staged))
            .on_action(cx.listener(Self::handle_discard_changes))
            .on_action(cx.listener(Self::handle_copy_path))
            .on_action(cx.listener(Self::handle_copy_relative_path))
            .child(content);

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
                if has_changes {
                    body = body.child(render_stats_row(
                        store.diff_stat_for_repository(workdir),
                        store.diff_grouping(),
                        window,
                        cx,
                    ));
                }
                let key = AbsolutePathBuf::new(workdir.to_path_buf())
                    .expect("仓库工作目录必须是绝对路径");
                footer = self.commit_states.get(&key).map(|state| {
                    render_commit_footer(
                        &state.editor,
                        snapshot.last_commit_message.as_deref(),
                        store.has_staged_changes(workdir),
                        state.pending_message.is_some(),
                        cx.weak_entity(),
                        window,
                        cx,
                    )
                });
            }
        }
        body = body.child(content);
        if let Some(footer) = footer {
            // 让两侧使用同一设备像素高度，避免独立布局在分数缩放下各自取整。
            body = body.child(footer.h(self.commit_section_height(window, cx)));
        }
        div()
            .size_full()
            .track_focus(&self.focus)
            .key_context("GitPanel")
            .on_action(cx.listener(Self::handle_commit))
            .child(body)
            .children(self.context_menu.render_right_click(window))
    }
}

// ═══ 私有渲染辅助函数 ═══════════════════════════════════════════

/// 仓库标题行：项目名按钮打开仓库选择器，分支名按钮打开当前仓库分支选择器，
/// 右侧依次是拉取、推送、获取远程更新与版本控制图入口。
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
    let show_graph = has_branch.is_some();
    let branch = has_branch.map(|has_branch| {
        if has_branch {
            div()
                .debug_selector(|| "version-control-branch-button".into())
                .child(branch_picker)
                .into_any_element()
        } else {
            Button::text(
                "version-control.branch",
                zcv_i18n::t(cx, zcv_i18n::key::version_control::NO_BRANCH),
                ButtonSize::Compact,
            )
            .label(zcv_i18n::t(
                cx,
                zcv_i18n::key::version_control::NO_BRANCH_TOOLTIP,
            ))
            .disabled(true)
            .into_any_element()
        }
    });
    let actions = (remote_state.has_remote || show_graph).then(|| {
        let mut actions = bar_actions().ml_auto().flex_none();
        if remote_state.has_remote {
            actions = actions.child(
                render_remote_operations(remote_state, weak.clone(), cx)
                    .debug_selector(|| "version-control-remote-operations".into()),
            );
        }
        if show_graph {
            actions = actions.child(
                div()
                    .debug_selector(|| "version-control-git-graph-button".into())
                    .flex_none()
                    .child(
                        Button::icon(
                            "version-control-git-graph",
                            "icons/git_graph.svg",
                            ButtonSize::Compact,
                        )
                        .label(zcv_i18n::t(cx, zcv_i18n::key::version_control::GIT_GRAPH))
                        .on_click(move |_, window, cx| {
                            if let Some(panel) = weak.upgrade() {
                                panel.update(cx, |panel, cx| panel.open_git_graph(window, cx));
                            }
                        }),
                    ),
            );
        }
        actions
    });
    panel_row(window, cx)
        .id(ElementId::Name("version-control-repository-header".into()))
        .debug_selector(|| "version-control-repository-header".into())
        .text_color(colors.text)
        .child(
            div()
                .debug_selector(|| "version-control-repository-button".into())
                .flex_none()
                .max_w_full()
                .child(repository_picker),
        )
        .when_some(branch, |header, branch| {
            header.child(div().flex_none().max_w_full().min_w_0().child(branch))
        })
        .children(actions)
}

/// 拉取、推送、获取远程更新按钮：只对活动仓库的远程状态生效。
fn render_remote_operations(
    state: RemoteOperationState,
    weak: WeakEntity<VersionControlPanel>,
    cx: &App,
) -> Div {
    let mut buttons = bar_actions();
    let busy = state.operation.is_some();
    let operation_label = remote_operation_label(&state, cx);
    // 远程操作进行中时三个按钮共用同一条进度提示并一起禁用。
    let operation_button = |button: Button, idle_label, kind| {
        let weak = weak.clone();
        button
            .label(operation_label.unwrap_or(idle_label))
            .disabled(busy)
            .on_click(move |_, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |panel, cx| panel.run_git_operation(kind, window, cx));
                }
            })
    };
    if state.behind > 0 {
        buttons = buttons.child(operation_button(
            Button::icon_text(
                "version-control-git-pull",
                "icons/arrow_down.svg",
                state.behind.to_string(),
                ButtonSize::Compact,
            ),
            zcv_i18n::t(cx, zcv_i18n::key::version_control::PULL),
            GitOperationKind::Pull,
        ));
    }
    if state.ahead > 0 {
        buttons = buttons.child(operation_button(
            Button::icon_text(
                "version-control-git-push",
                "icons/arrow_up.svg",
                state.ahead.to_string(),
                ButtonSize::Compact,
            ),
            zcv_i18n::t(cx, zcv_i18n::key::version_control::PUSH),
            GitOperationKind::Push,
        ));
    }
    buttons.child(operation_button(
        Button::icon(
            "version-control-git-fetch",
            "icons/arrow_circle.svg",
            ButtonSize::Compact,
        ),
        zcv_i18n::t(cx, zcv_i18n::key::version_control::FETCH),
        GitOperationKind::Fetch,
    ))
}

fn remote_operation_label(state: &RemoteOperationState, cx: &App) -> Option<&'static str> {
    use zcv_i18n::key::version_control as k;
    let operation = state.operation?;
    let key = match state.phase.unwrap_or(ActivityPhase::Queued) {
        ActivityPhase::Queued => match operation {
            GitOperationKind::Fetch => k::QUEUED_FETCH,
            GitOperationKind::Pull => k::QUEUED_PULL,
            GitOperationKind::Push => k::QUEUED_PUSH,
        },
        ActivityPhase::Running => match operation {
            GitOperationKind::Fetch => k::RUNNING_FETCH,
            GitOperationKind::Pull => k::RUNNING_PULL,
            GitOperationKind::Push => k::RUNNING_PUSH,
        },
        ActivityPhase::Cancelling => k::CANCELLING_REMOTE,
        ActivityPhase::Confirming => k::CONFIRMING_REMOTE,
    };
    Some(zcv_i18n::t(cx, key))
}

fn render_diff_stat(stat: DiffStat, cx: &App) -> Option<[Div; 2]> {
    if stat.added == 0 && stat.deleted == 0 {
        return None;
    }
    let colors = color::current(cx);
    Some([
        div()
            .text_color(colors.version_control_added)
            .child(format!("+{}", stat.added)),
        div()
            .text_color(colors.version_control_deleted)
            .child(format!("−{}", stat.deleted)),
    ])
}

/// 变更统计行（仅在有变更时显示）：活动仓库的新增/删除行数，右侧是分组切换入口。
fn render_stats_row(
    total: DiffStat,
    grouping: Entity<DiffGrouping>,
    window: &Window,
    cx: &App,
) -> Div {
    let grouped = *grouping.read(cx) == DiffGrouping::Role;
    let toggle = Button::icon(
        "version-control-grouping",
        if grouped {
            "icons/blocks.svg"
        } else {
            "icons/list_tree.svg"
        },
        ButtonSize::Compact,
    )
    .label(if grouped {
        zcv_i18n::t(cx, zcv_i18n::key::version_control::GROUP_BY_DIR)
    } else {
        zcv_i18n::t(cx, zcv_i18n::key::version_control::GROUP_BY_ROLE)
    })
    .on_click(move |_, _, cx| {
        grouping.update(cx, |mode, cx| {
            *mode = match mode {
                DiffGrouping::Tree => DiffGrouping::Role,
                DiffGrouping::Role => DiffGrouping::Tree,
            };
            cx.notify();
        });
    });

    let counts = render_diff_stat(total, cx).map(|numbers| {
        // 复用 IconFrame 单侧透明留白作为数字间距，使 `±` 到 `+N` 与 `+N` 到 `−M` 等距。
        let number_gap = content_inset(window, cx) - control_inset(window, cx);
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .max_w_full()
            .items_center()
            .gap_y(scale::S2)
            .debug_selector(|| "version-control-diff-counts".into())
            .child(
                IconFrame::new(SvgIcon::new("icons/diff.svg"))
                    .id(ElementId::Name("version-control-total-diff".into()))
                    .label(zcv_i18n::t(
                        cx,
                        zcv_i18n::key::version_control::DIFF_STAT_TOOLTIP,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(number_gap)
                    .gap_y(scale::S2)
                    .children(numbers),
            )
    });

    panel_row(window, cx)
        .debug_selector(|| "version-control-stats-row".into())
        .children(counts)
        .child(
            div()
                .ml_auto()
                .debug_selector(|| "version-control-grouping-button".into())
                .flex_none()
                .child(toggle),
        )
}

/// 版本控制面板顶部可折行紧凑工具行（仓库头与变更统计行共用），与下方树行共享 `row_height`。
fn panel_row(window: &Window, cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .relative()
        .min_h(row_height(window, cx))
        .px(OUTER_INSET)
        .gap_x(scale::S6)
        .gap_y(scale::S2)
}

fn render_list(
    scroll: &UniformListScroll,
    render_context: GitPanelRenderContext,
    changes_tree_focused: bool,
) -> gpui::UniformList {
    let len = render_context.rows.len();
    scroll.bind(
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
                            .w_full()
                            .px(OUTER_INSET)
                            .debug_selector(move || format!("version-control-list-row-{index}"))
                            .on_context_press({
                                let weak = render_context.weak.clone();
                                let target = row.clone();
                                move |event, window, cx| {
                                    let _ = weak.update(cx, |panel, cx| {
                                        panel.deploy_context_menu(
                                            &target,
                                            event.position,
                                            window,
                                            cx,
                                        )
                                    });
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
        .size_full(),
    )
}

fn group_checkbox(
    section: ProjectDiffKind,
    role: Option<Role>,
    weak: WeakEntity<VersionControlPanel>,
    cx: &App,
) -> Checkbox {
    let staged = section == ProjectDiffKind::Staged;
    let (id, tooltip) = match role {
        Some(role) => {
            let role_label = role.label(cx);
            let tooltip = if staged {
                zcv_i18n::fmt::version_control::unstage_role_all(cx, role_label)
            } else {
                zcv_i18n::fmt::version_control::stage_role_all(cx, role_label)
            };
            (
                format!("version-control-role-checkbox-{section:?}-{role:?}"),
                tooltip,
            )
        }
        None => {
            let key = if staged {
                zcv_i18n::key::version_control::UNSTAGE_ALL
            } else {
                zcv_i18n::key::version_control::STAGE_ALL
            };
            (
                format!("version-control-header-checkbox-{section:?}"),
                zcv_i18n::t(cx, key).to_owned(),
            )
        }
    };
    Checkbox::new(ElementId::Name(id.into()), staged)
        .tooltip(tooltip)
        .on_click(move |_, cx| {
            if let Some(panel) = weak.upgrade() {
                panel.update(cx, |panel, cx| panel.toggle_group_all(section, role, cx));
            }
        })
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
        GitRow::Header {
            section,
            role,
            file_count,
            collapsed,
            ..
        } => {
            let (section, role) = (*section, *role);
            let id = match role {
                Some(role) => format!("{section:?}-{role:?}"),
                None => format!("{section:?}"),
            };
            let weak = render_context.weak.clone();
            let toggle = move |cx: &mut App| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |panel, cx| {
                        panel.toggle_group_collapsed(section, role, cx)
                    });
                }
            };
            let mut frame = TreeRowFrame::default()
                .leading_control(TreeDisclosure::new(
                    ElementId::Name(format!("version-control-section-{id}").into()),
                    !collapsed,
                    toggle.clone(),
                ))
                .content(role.map_or_else(|| diff_title(section), |role| role.label(cx)));
            if role.is_some() {
                frame = frame.tree_depth(1);
            }
            frame = frame.trailing(Badge::new(file_count.to_string()));
            if section != ProjectDiffKind::Conflict {
                frame = frame.trailing(group_checkbox(
                    section,
                    role,
                    render_context.weak.clone(),
                    cx,
                ));
            }
            frame
                .interactive(format!("version-control-header-row-{id}"), window, cx)
                .on_primary_press(move |_, _, cx| toggle(cx))
                .into_any_element()
        }
        GitRow::Entry(entry) => {
            let section = entry.section;
            let path = entry.path.clone();
            let is_dir = entry.is_dir;
            let relative = render_context.grouped.then(|| Path::new(&entry.name));
            let name = match relative {
                Some(path) => path
                    .file_name()
                    .expect("角色行对应变更文件")
                    .to_string_lossy()
                    .into_owned(),
                None => entry.name.clone(),
            };
            let status_color = zcv_workspace::git_status_color(entry.status, cx);
            // 删除线只作用于文件行。
            let is_deleted = !is_dir && entry.status.is_deleted();
            // 文件名按 git 状态着色（删除文件加删除线）。
            let content = tree_row_label(name)
                .when_some(status_color, |label, label_color| {
                    label.text_color(label_color)
                })
                .when(is_deleted, |label| label.line_through());
            let content = if let Some(relative) = relative {
                let parent = relative.parent().filter(|dir| !dir.as_os_str().is_empty());
                div()
                    .id(ElementId::Name(
                        format!("change-path-{section:?}-{}", path.display()).into(),
                    ))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .child(
                        content
                            .flex_none()
                            .max_w_full()
                            .text_ellipsis_middle()
                            .debug_selector(|| "change-file-name".into()),
                    )
                    .when_some(parent, |row, dir| {
                        row.child(
                            Text::sm_muted(window, cx)
                                .flex_1()
                                .min_w_0()
                                .ml(scale::S6)
                                .truncate()
                                .text_ellipsis_start()
                                .debug_selector(|| "change-parent-path".into())
                                .child(dir.display().to_string()),
                        )
                    })
                    .when_some(
                        TooltipSpec::from_lines([&entry.name]).build(cx),
                        |row, build| row.tooltip(build),
                    )
                    .into_any_element()
            } else {
                content.into_any_element()
            };
            // 行尾暂存复选框（在改动计数之后）。
            let checkbox = if entry.status == FileStatus::Unmerged {
                None
            } else {
                Some(
                    Checkbox::new(
                        ElementId::Name(
                            // id 带分组：部分暂存文件同时在两组出现时，两个复选框共享元素 state 会互相干扰。
                            format!("version-control-checkbox-{:?}-{}", section, path.display())
                                .into(),
                        ),
                        section == ProjectDiffKind::Staged,
                    )
                    .tooltip(if section == ProjectDiffKind::Staged {
                        zcv_i18n::t(cx, zcv_i18n::key::version_control::UNSTAGE)
                    } else {
                        zcv_i18n::t(cx, zcv_i18n::key::version_control::STAGE)
                    })
                    .on_action_click(ToggleStaged, {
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
            if let Some([added, deleted]) = render_diff_stat(entry.diff_stat, cx) {
                node = node.trailing(added).trailing(deleted);
            }
            if let Some(checkbox) = checkbox {
                node = node.trailing(checkbox);
            }
            node.frame()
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
                        selection_border(cx)
                            .debug_selector(|| "version-control-selection-border".into()),
                    )
                })
                .on_primary_press({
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
                                let focus = OpenOptions::from_file_click(event.click_count).focus;
                                panel.activate_selected(focus, cx);
                            });
                        }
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
    is_committing: bool,
    weak: WeakEntity<VersionControlPanel>,
    window: &Window,
    cx: &App,
) -> Div {
    let colors = color::current(cx);
    // is_some 提前提取：when 闭包是 'static，不能捕获 &str 借用。
    let has_last_commit = last_commit_message.is_some();
    let has_message = !editor.read(cx).text(cx).trim().is_empty();
    // child 接受 'static 内容，&str 借用先转为 owned。
    let last_commit_text = last_commit_message
        .unwrap_or(zcv_i18n::t(
            cx,
            zcv_i18n::key::version_control::NO_COMMITS_YET,
        ))
        .to_string();
    let editor_focus = editor.read(cx).focus_handle();
    let body = div()
        .key_context("CommitEditor")
        .cursor_text()
        .on_primary_press(move |_, window, cx| {
            window.focus(&editor_focus, cx);
        });
    let (button_text, button_label, button_disabled) = if is_committing {
        (
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMITTING),
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMITTING_TOOLTIP),
            true,
        )
    } else if !has_staged_changes && !has_message {
        (
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMIT),
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMIT_DISABLED_BOTH),
            true,
        )
    } else if !has_staged_changes {
        (
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMIT),
            zcv_i18n::t(
                cx,
                zcv_i18n::key::version_control::COMMIT_DISABLED_NO_STAGED,
            ),
            true,
        )
    } else if !has_message {
        (
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMIT),
            zcv_i18n::t(
                cx,
                zcv_i18n::key::version_control::COMMIT_DISABLED_NO_MESSAGE,
            ),
            true,
        )
    } else {
        (
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMIT),
            zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMIT_TOOLTIP),
            false,
        )
    };
    let button = commit_button(button_text)
        .disabled(button_disabled)
        .label(button_label);
    let button = if button_disabled {
        button
    } else {
        button.on_action_click(Commit, {
            let weak = weak.clone();
            move |_, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |panel, cx| {
                        panel.handle_commit(&Commit, window, cx);
                    });
                }
            }
        })
    };
    let last_commit = last_commit_bar(window, cx)
        .child(
            Clickable::new("version-control-last-commit")
                .flex_grow()
                .tooltip(if has_last_commit {
                    TooltipSpec::from_lines([zcv_i18n::fmt::version_control::last_commit_tooltip(
                        cx,
                        &last_commit_text,
                    )])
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
                        Button::icon(
                            "version-control-uncommit",
                            "icons/undo.svg",
                            ButtonSize::Compact,
                        )
                        .label(zcv_i18n::t(cx, zcv_i18n::key::version_control::UNCOMMIT))
                        .on_click({
                            let weak = weak.clone();
                            move |_, _, cx| {
                                if let Some(panel) = weak.upgrade() {
                                    panel.update(cx, |panel, cx| {
                                        panel.uncommit(cx);
                                    });
                                }
                            }
                        }),
                    ),
            )
        });
    commit_section(body, editor.clone(), button, last_commit, window, cx)
}

fn last_commit_bar(window: &Window, cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .h(bar_height(window, cx))
        .px(BAR_ACTION_GAP)
        .border_t_1()
        .border_color(DividerTone::Subtle.color(cx))
        .gap(scale::S6)
}

fn commit_button(label: &'static str) -> Button {
    Button::text("version-control-commit", label, ButtonSize::Medium).style(ButtonStyle::Accent)
}

#[derive(PartialEq)]
struct CommitMetrics {
    rem: Pixels,
    editor_line: Pixels,
    ui_line: Pixels,
    scale: f32,
}

pub(super) struct CommitLayout {
    metrics: CommitMetrics,
    height: Pixels,
}

impl VersionControlPanel {
    /// 布局阶段按当前窗口排版测量。纵向尺寸与仓库内容无关，无需挂载编辑器实体。
    pub fn commit_section_height(&mut self, window: &mut Window, cx: &mut App) -> Pixels {
        let metrics = CommitMetrics {
            rem: window.rem_size(),
            editor_line: zcv_workspace::typography_for_window(window, cx).ui_line(),
            ui_line: zcv_theme::typography::ui_line_at(window.rem_size(), cx),
            scale: window.scale_factor(),
        };
        if let Some(layout) = &self.commit_layout
            && layout.metrics == metrics
        {
            return layout.height;
        }
        let editor = div().h(metrics.editor_line * COMMIT_LINES);
        let height = commit_section(
            div(),
            editor,
            commit_button(zcv_i18n::t(cx, zcv_i18n::key::version_control::COMMIT)),
            last_commit_bar(window, cx),
            window,
            cx,
        )
        .into_any_element()
        .layout_as_root(
            size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
            window,
            cx,
        )
        .height;
        self.commit_layout = Some(CommitLayout { metrics, height });
        height
    }
}

fn commit_section(
    body: Div,
    editor: impl IntoElement,
    button: Button,
    last_commit: Div,
    _window: &Window,
    cx: &App,
) -> Div {
    div()
        .debug_selector(|| "version-control-commit-section".into())
        .px(OUTER_INSET)
        .flex()
        .flex_col()
        .child(
            Surface::canvas_secondary(cx)
                .flex()
                .flex_col()
                .child(
                    body.flex()
                        .flex_col()
                        .child(div().pt(scale::S8).px(scale::S8).child(editor))
                        .child(
                            div()
                                .id("version-control-commit-footer")
                                .debug_selector(|| "version-control-commit-footer".into())
                                .pt(scale::S4)
                                .pb(scale::S6)
                                .px(scale::S6)
                                .flex()
                                .justify_end()
                                .child(
                                    div()
                                        .debug_selector(|| "version-control-commit-button".into())
                                        .child(button),
                                ),
                        ),
                )
                .child(last_commit),
        )
}

fn centered_placeholder(cx: &App) -> Div {
    zcv_ui::centered_empty_state(cx).gap(scale::S6)
}

fn render_centered_message(message: impl Into<SharedString>, cx: &App) -> AnyElement {
    centered_placeholder(cx)
        .child(message.into())
        .into_any_element()
}

fn render_empty_state(panel: WeakEntity<VersionControlPanel>, cx: &App) -> Div {
    centered_placeholder(cx)
        .child(zcv_i18n::t(cx, zcv_i18n::key::version_control::NO_GIT_REPO))
        .child(
            div()
                .debug_selector(|| "version-control-init".into())
                .child(
                    Button::text(
                        "version-control-init",
                        zcv_i18n::t(cx, zcv_i18n::key::version_control::INIT_REPO),
                        ButtonSize::Loose,
                    )
                    .style(ButtonStyle::Accent)
                    .on_click(move |_, _, cx| {
                        panel.update(cx, |panel, cx| panel.init_repository(cx)).ok();
                    }),
                ),
        )
}
