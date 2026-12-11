//! 变更树菜单：固定仓库、分组与文件清单；菜单状态由面板拥有。
use super::*;
use gpui::{DismissEvent, Focusable as _, Pixels, Point, PromptLevel};
use zcv_keymap::display_shortcut;
use zcv_ui::{ContextMenu, ContextMenuEntry};

pub(super) struct DeployedMenu {
    pub(super) menu: Entity<ContextMenu>,
    pub(super) position: Point<Pixels>,
    _subscription: Subscription,
}
#[derive(Clone)]
struct MenuTarget {
    workdir: PathBuf,
    section: GitSection,
    path: Option<AbsolutePathBuf>,
    is_dir: bool,
    files: Vec<(AbsolutePathBuf, FileStatus)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuCommand {
    OpenFile,
    Stage,
    Unstage,
    Discard,
    TrashNewFile,
    RevealSystem,
    CopyRelative,
    CopyAbsolute,
}

fn collect_files(
    nodes: &[GitTreeNode],
    prefix: Option<&Path>,
    files: &mut Vec<(AbsolutePathBuf, FileStatus)>,
) {
    for node in nodes {
        if node.is_dir {
            collect_files(&node.children, prefix, files);
        } else if prefix.is_none_or(|prefix| node.path.starts_with(prefix))
            && let Some(status) = node.status
        {
            files.push((node.path.clone(), status));
        }
    }
}
impl MenuTarget {
    fn tracked_paths(&self) -> Vec<AbsolutePathBuf> {
        self.files
            .iter()
            .filter(|(_, status)| matches!(status, FileStatus::Tracked { .. }))
            .map(|(path, _)| path.clone())
            .collect()
    }
    fn discard_entry(&self) -> Option<(&'static str, MenuCommand, bool)> {
        if self.section != GitSection::Unstaged {
            return None;
        }
        if !self.is_dir && matches!(self.files.as_slice(), [(_, FileStatus::Untracked)]) {
            return Some(("放弃更改…", MenuCommand::TrashNewFile, false));
        }
        Some((
            if self.path.is_none() {
                "放弃全部未暂存更改…"
            } else {
                "放弃未暂存更改…"
            },
            MenuCommand::Discard,
            !self
                .files
                .iter()
                .any(|(_, status)| matches!(status, FileStatus::Tracked { .. })),
        ))
    }

    fn entries(&self) -> Vec<(&'static str, MenuCommand, bool)> {
        let mut entries = Vec::new();
        if self.path.is_some() && !self.is_dir {
            let deleted = self
                .files
                .first()
                .is_some_and(|(_, status)| status.is_deleted());
            entries.push(("打开文件", MenuCommand::OpenFile, deleted));
        }
        let group = self.path.is_none();
        match self.section {
            GitSection::Staged => entries.push((
                if group {
                    "全部取消暂存"
                } else {
                    "取消暂存"
                },
                MenuCommand::Unstage,
                self.files.is_empty(),
            )),
            GitSection::Unstaged => {
                entries.push((
                    if group {
                        "全部暂存"
                    } else {
                        "暂存更改"
                    },
                    MenuCommand::Stage,
                    self.files.is_empty(),
                ));
            }
            GitSection::Conflict => {}
        }
        if let Some(entry) = self.discard_entry() {
            entries.push(entry);
        }
        if self.path.is_some() {
            entries.extend([
                ("复制绝对路径", MenuCommand::CopyAbsolute, false),
                ("复制相对路径", MenuCommand::CopyRelative, false),
                ("在系统文件管理器中打开", MenuCommand::RevealSystem, false),
            ]);
        }
        entries
    }
}
impl VersionControlPanel {
    fn menu_target(&self, row: &GitRow, cx: &App) -> Option<MenuTarget> {
        let (section, path, is_dir) = match row {
            GitRow::Header { section, .. } => (*section, None, true),
            GitRow::Entry(entry) => (entry.section, Some(entry.path.clone()), entry.is_dir),
            GitRow::Empty(_) => {
                return None;
            }
        };
        let store = self.project.read(cx).git_store();
        let store = store.read(cx);
        let workdir = store.active_repository_workdir()?;
        let trees = build_section_trees(
            Some(workdir),
            store
                .repositories()
                .map(|(path, status)| (path, status.ready())),
        );
        let mut files = Vec::new();
        collect_files(
            trees.get(section),
            path.as_ref().map(AbsolutePathBuf::as_path),
            &mut files,
        );
        Some(MenuTarget {
            workdir: workdir.to_path_buf(),
            section,
            path,
            is_dir,
            files,
        })
    }

    pub(super) fn handle_discard_changes(
        &mut self,
        _: &DiscardChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.changes_tree_is_focused(window) {
            return;
        }
        let row = {
            let state = self.state.borrow();
            state
                .selected_idx()
                .map(|index| state.rows()[index].clone())
        };
        let Some(target) = row.as_ref().and_then(|row| self.menu_target(row, cx)) else {
            return;
        };
        if let Some((_, command, false)) = target.discard_entry() {
            self.run_context_command(target, command, window, cx);
        }
    }

    pub(super) fn handle_copy_path(
        &mut self,
        _: &CopyPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copy_selected_path(false, window, cx);
    }

    pub(super) fn handle_copy_relative_path(
        &mut self,
        _: &CopyRelativePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copy_selected_path(true, window, cx);
    }

    fn copy_selected_path(&mut self, relative: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changes_tree_is_focused(window) {
            cx.propagate();
            return;
        }
        let row = {
            let state = self.state.borrow();
            state
                .selected_idx()
                .map(|index| state.rows()[index].clone())
        };
        let Some(target) = row.as_ref().and_then(|row| self.menu_target(row, cx)) else {
            return;
        };
        if target.path.is_none() {
            return;
        }
        let command = if relative {
            MenuCommand::CopyRelative
        } else {
            MenuCommand::CopyAbsolute
        };
        self.run_context_command(target, command, window, cx);
    }

    pub(super) fn deploy_context_menu(
        &mut self,
        row: &GitRow,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let GitRow::Entry(entry) = row {
            self.state
                .borrow_mut()
                .select((entry.section, entry.path.clone()));
        }
        let Some(target) = self.menu_target(row, cx) else {
            self.dismiss_context_menu(window, cx);
            return;
        };
        let entries = target.entries();
        if entries.is_empty() {
            self.dismiss_context_menu(window, cx);
            return;
        }
        let weak = cx.weak_entity();
        let focus = self.focus.clone();
        let menu = ContextMenu::build(window, cx, move |mut menu, _, cx| {
            menu = menu.context(focus);
            for (index, (label, command, disabled)) in entries.into_iter().enumerate() {
                if index > 0
                    && matches!(
                        command,
                        MenuCommand::Stage
                            | MenuCommand::Unstage
                            | MenuCommand::CopyAbsolute
                            | MenuCommand::RevealSystem
                    )
                {
                    menu = menu.separator();
                }
                let target = target.clone();
                let weak = weak.clone();
                let mut entry = ContextMenuEntry::new(label).disabled(disabled);
                let shortcut = match command {
                    MenuCommand::Discard | MenuCommand::TrashNewFile => {
                        display_shortcut(&DiscardChanges, cx)
                    }
                    MenuCommand::CopyAbsolute => display_shortcut(&CopyPath, cx),
                    MenuCommand::CopyRelative => display_shortcut(&CopyRelativePath, cx),
                    _ => None,
                };
                if let Some(shortcut) = shortcut {
                    entry = entry.end_slot_text(shortcut);
                }
                menu = menu.entry(entry.handler(move |_, window, cx| {
                    let weak = weak.clone();
                    let target = target.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = weak.update(cx, |panel, cx| {
                            panel.run_context_command(target, command, window, cx)
                        });
                    });
                }));
            }
            menu
        });
        let menu_focus = menu.focus_handle(cx);
        let subscription =
            cx.subscribe_in(&menu, window, |panel, _, _: &DismissEvent, window, cx| {
                panel.dismiss_context_menu(window, cx)
            });
        self.context_menu = Some(DeployedMenu {
            menu,
            position,
            _subscription: subscription,
        });
        if self.menu_host.is_open() {
            self.menu_host
                .refocus(menu_focus.clone(), menu_focus, window, cx);
        } else {
            self.menu_host
                .toggle(menu_focus.clone(), menu_focus, window, cx);
        }
        cx.notify();
    }
    pub(super) fn dismiss_context_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            self.menu_host.dismiss(window, cx);
            cx.notify();
        }
    }
    fn context_error(&self, message: String, cx: &mut Context<Self>) {
        cx.emit(VersionControlEvent::Error(message));
    }
    fn run_context_command(
        &mut self,
        target: MenuTarget,
        command: MenuCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        let store = self.project.read(cx).git_store();
        if store.read(cx).active_repository_workdir() != Some(target.workdir.as_path()) {
            self.context_error("操作已取消：活动仓库已改变，请重新打开菜单".into(), cx);
            return;
        }
        match command {
            MenuCommand::OpenFile => {
                if let Some(path) = target.path {
                    cx.emit(VersionControlEvent::OpenFile(path.into_path_buf()));
                }
            }
            MenuCommand::Stage | MenuCommand::Unstage => {
                let paths = target.files.into_iter().map(|(path, _)| path).collect();
                store.update(cx, |store, cx| match command {
                    MenuCommand::Stage => store.stage_paths(paths, cx),
                    _ => store.unstage_paths(paths, cx),
                });
            }
            MenuCommand::CopyAbsolute | MenuCommand::CopyRelative => {
                if let Some(path) = target.path {
                    let target_path = if command == MenuCommand::CopyRelative {
                        path.as_path()
                            .strip_prefix(&target.workdir)
                            .expect("菜单路径属于仓库")
                    } else {
                        path.as_path()
                    };
                    zcv_workspace::copy_path_to_clipboard(target_path, cx);
                }
            }
            MenuCommand::RevealSystem => {
                if let Some(path) = target.path
                    && let Err(error) =
                        zcv_workspace::reveal_existing_in_file_manager(path.as_path(), cx)
                {
                    self.context_error(format!("在系统文件管理器中打开失败：{error:#}"), cx);
                }
            }
            MenuCommand::Discard | MenuCommand::TrashNewFile => {
                self.confirm_discard(target, command, window, cx)
            }
        }
    }
    fn confirm_discard(
        &mut self,
        target: MenuTarget,
        command: MenuCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = if command == MenuCommand::TrashNewFile {
            target.files.iter().map(|(path, _)| path.clone()).collect()
        } else {
            target.tracked_paths()
        };
        if paths.is_empty() {
            return;
        }
        let title = if command == MenuCommand::TrashNewFile {
            "删除新增文件"
        } else {
            "放弃未暂存更改"
        };
        let names = paths
            .iter()
            .map(|path| {
                path.as_path()
                    .strip_prefix(&target.workdir)
                    .expect("路径属于仓库")
                    .display()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let detail = if command == MenuCommand::TrashNewFile {
            format!(
                "将以下 {} 个新增文件移到回收站。编辑器中的未保存内容不会写入回收站。\n\n{names}",
                paths.len()
            )
        } else {
            format!(
                "将以下 {} 个文件恢复到暂存区版本，覆盖其未保存编辑；保留已暂存内容，不删除未跟踪文件。\n\n{names}",
                paths.len()
            )
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            title,
            Some(&detail),
            &["取消", title],
            cx,
        );
        let project = self.project.clone();
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() != Some(1) {
                return;
            }
            let valid = project.read_with(cx, |project, cx| {
                project.git_store().read(cx).active_repository_workdir()
                    == Some(target.workdir.as_path())
            });
            if !valid {
                let _ = this.update(cx, |panel, cx| {
                    panel.context_error("操作已取消：活动仓库已改变".into(), cx)
                });
                return;
            }
            if command == MenuCommand::TrashNewFile {
                let still_untracked = project.read_with(cx, |project, cx| {
                    paths.iter().all(|path| {
                        project
                            .git_store()
                            .read(cx)
                            .status_for_path(path.as_path())
                            .is_some_and(|entry| entry.status == FileStatus::Untracked)
                    })
                });
                if !still_untracked {
                    let _ = this.update(cx, |panel, cx| {
                        panel.context_error(
                            "删除新增文件已取消：文件状态已改变，请刷新后重试".into(),
                            cx,
                        )
                    });
                    return;
                }
                let _ = this.update(cx, |_, cx| cx.emit(VersionControlEvent::TrashFiles(paths)));
            } else {
                let task =
                    project.update(cx, |project, cx| project.discard_unstaged_files(paths, cx));
                if let Err(error) = task.await {
                    let _ = this.update(cx, |panel, cx| {
                        panel.context_error(format!("放弃未暂存更改失败：{error:#}"), cx)
                    });
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
#[path = "tests/context_menu_tests.rs"]
mod tests;
