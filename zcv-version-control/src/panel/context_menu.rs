//! 变更树菜单：固定仓库、分组与文件清单，并交给共享宿主部署。
use std::path::{Path, PathBuf};

use gpui::{App, Context, Pixels, Point, Window};
use zcv_actions::{CopyPath, CopyRelativePath, DiscardChanges};
use zcv_git::FileStatus;
use zcv_path::AbsolutePathBuf;
use zcv_project::ProjectDiffKind;
use zcv_ui::{ContextMenu, ContextMenuEntry};
use zcv_workspace::{ResolvedFilePath, append_path_menu_entries};

use super::{GitRow, VersionControlEvent, VersionControlPanel};
use crate::project_diff::classify::role;
use zcv_i18n::{key, t};

#[derive(Clone)]
struct MenuTarget {
    workdir: PathBuf,
    section: ProjectDiffKind,
    path: Option<AbsolutePathBuf>,
    is_dir: bool,
    is_section: bool,
    files: Vec<(AbsolutePathBuf, FileStatus)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuCommand {
    OpenFile,
    Stage,
    Unstage,
    Discard,
    TrashNewFile,
}

fn repository_path(path: &AbsolutePathBuf, workdir: &Path) -> Option<ResolvedFilePath> {
    let path = path.as_path();
    ResolvedFilePath::from_parts(path, path.strip_prefix(workdir).ok()?)
}

impl MenuTarget {
    fn resolved_path(&self) -> Option<ResolvedFilePath> {
        repository_path(self.path.as_ref()?, &self.workdir)
    }

    fn tracked_paths(&self) -> Vec<AbsolutePathBuf> {
        self.files
            .iter()
            .filter(|(_, status)| matches!(status, FileStatus::Tracked { .. }))
            .map(|(path, _)| path.clone())
            .collect()
    }
    fn discard_entry(
        &self,
        source: &(impl zcv_i18n::LocaleSource + ?Sized),
    ) -> Option<(&'static str, MenuCommand, bool)> {
        if self.section != ProjectDiffKind::Unstaged {
            return None;
        }
        if !self.is_dir && matches!(self.files.as_slice(), [(_, FileStatus::Untracked)]) {
            return Some((
                t(source, key::version_control::DISCARD_CHANGES_ELLIPSIS),
                MenuCommand::TrashNewFile,
                false,
            ));
        }
        Some((
            if self.is_section {
                t(source, key::version_control::DISCARD_ALL_UNSTAGED)
            } else {
                t(source, key::version_control::DISCARD_UNSTAGED)
            },
            MenuCommand::Discard,
            !self
                .files
                .iter()
                .any(|(_, status)| matches!(status, FileStatus::Tracked { .. })),
        ))
    }

    fn entries(
        &self,
        source: &(impl zcv_i18n::LocaleSource + ?Sized),
    ) -> Vec<(&'static str, MenuCommand, bool)> {
        let mut entries = Vec::new();
        if self.path.is_some() && !self.is_dir {
            let deleted = self
                .files
                .first()
                .is_some_and(|(_, status)| status.is_deleted());
            entries.push((
                t(source, key::version_control::OPEN_FILE),
                MenuCommand::OpenFile,
                deleted,
            ));
        }
        let group = self.is_section;
        match self.section {
            ProjectDiffKind::Staged => entries.push((
                if group {
                    t(source, key::version_control::UNSTAGE_ALL)
                } else {
                    t(source, key::version_control::UNSTAGE)
                },
                MenuCommand::Unstage,
                self.files.is_empty(),
            )),
            ProjectDiffKind::Unstaged => {
                entries.push((
                    if group {
                        t(source, key::version_control::STAGE_ALL)
                    } else {
                        t(source, key::version_control::STAGE_CHANGES)
                    },
                    MenuCommand::Stage,
                    self.files.is_empty(),
                ));
            }
            ProjectDiffKind::Conflict => {}
        }
        if let Some(entry) = self.discard_entry(source) {
            entries.push(entry);
        }
        entries
    }
}
impl VersionControlPanel {
    fn menu_target(&self, row: &GitRow, cx: &App) -> Option<MenuTarget> {
        let (section, path, is_dir, is_section, group_role) = match row {
            GitRow::Header { section, role, .. } => (*section, None, true, role.is_none(), *role),
            GitRow::Entry(entry) => (
                entry.section,
                Some(entry.path.clone()),
                entry.is_dir,
                false,
                None,
            ),
        };
        let store = self.project.read(cx).git_store();
        let store = store.read(cx);
        let workdir = store.active_repository_workdir()?;
        let files = zcv_project::diff_file_list(
            section,
            Some(workdir),
            store
                .repositories()
                .map(|(path, status)| (path, status.ready())),
        )
        .files
        .into_iter()
        .filter(|file| {
            path.as_ref()
                .is_none_or(|prefix| file.path.starts_with(prefix.as_path()))
        })
        .filter(|file| {
            group_role.is_none_or(|group| {
                role(
                    file.path
                        .strip_prefix(workdir)
                        .expect("变更文件属于活动仓库"),
                ) == group
            })
        })
        .map(|file| {
            (
                AbsolutePathBuf::new(file.path).expect("变更文件使用绝对路径"),
                file.status,
            )
        })
        .collect();
        Some(MenuTarget {
            workdir: workdir.to_path_buf(),
            section,
            path,
            is_dir,
            is_section,
            files,
        })
    }

    pub(super) fn handle_discard_changes(
        &mut self,
        _: &DiscardChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = {
            let state = self.state.borrow();
            state
                .selected_idx()
                .map(|index| state.rows()[index].clone())
        };
        let Some(target) = row.as_ref().and_then(|row| self.menu_target(row, cx)) else {
            return;
        };
        if let Some((_, command, false)) = target.discard_entry(cx) {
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
        let Some(workdir) = self.active_workdir(cx) else {
            return;
        };
        let state = self.state.borrow();
        let Some(GitRow::Entry(entry)) = state.selected_idx().map(|index| &state.rows()[index])
        else {
            return;
        };
        let Some(path) = repository_path(&entry.path, workdir.as_path()) else {
            return;
        };
        if relative {
            if let Some(relative_path) = path.relative {
                self.context_menu.dismiss(window, cx);
                zcv_workspace::copy_text_to_clipboard(&relative_path, cx);
            }
        } else {
            self.context_menu.dismiss(window, cx);
            zcv_workspace::copy_path_to_clipboard(path.absolute.as_path(), cx);
        }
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
            self.context_menu.dismiss(window, cx);
            return;
        };
        let entries = target.entries(cx);
        let path = target.resolved_path();
        let has_commands = !entries.is_empty();
        if !has_commands && path.is_none() {
            self.context_menu.dismiss(window, cx);
            return;
        }
        let weak = cx.weak_entity();
        let focus = self.changes_tree_focus.clone();
        let menu = ContextMenu::build(window, cx, move |mut menu, _, cx| {
            menu = menu.context(focus);
            for (index, (label, command, disabled)) in entries.into_iter().enumerate() {
                if index > 0 && matches!(command, MenuCommand::Stage | MenuCommand::Unstage) {
                    menu = menu.separator();
                }
                let target = target.clone();
                let weak = weak.clone();
                let handler =
                    move |_: Option<&gpui::FocusHandle>, window: &mut Window, cx: &mut App| {
                        let weak = weak.clone();
                        let target = target.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = weak.update(cx, |panel, cx| {
                                panel.run_context_command(target, command, window, cx)
                            });
                        });
                    };
                let entry = match command {
                    MenuCommand::Discard | MenuCommand::TrashNewFile => {
                        ContextMenuEntry::action_handler(label, DiscardChanges, handler)
                    }
                    _ => ContextMenuEntry::new(label).handler(handler),
                }
                .disabled(disabled);
                menu = menu.entry(entry);
            }
            if let Some(path) = path {
                if has_commands {
                    menu = menu.separator();
                }
                menu = append_path_menu_entries(menu, path, cx);
            }
            menu
        });
        self.context_menu.deploy_at_position(
            menu,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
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
        self.context_menu.dismiss(window, cx);
        let store = self.project.read(cx).git_store();
        if store.read(cx).active_repository_workdir() != Some(target.workdir.as_path()) {
            self.context_error(
                t(cx, key::version_control::CONTEXT_REPO_CHANGED).to_owned(),
                cx,
            );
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
            MenuCommand::TrashNewFile => self.trash_new_files(target, cx),
            MenuCommand::Discard => self.confirm_discard(target, cx),
        }
    }

    fn trash_new_files(&mut self, target: MenuTarget, cx: &mut Context<Self>) {
        let paths: Vec<AbsolutePathBuf> = target.files.into_iter().map(|(path, _)| path).collect();
        if paths.is_empty() {
            return;
        }
        let still_untracked = {
            let store = self.project.read(cx).git_store();
            let store = store.read(cx);
            paths.iter().all(|path| {
                store
                    .status_for_path(path.as_path())
                    .is_some_and(|entry| entry.status == FileStatus::Untracked)
            })
        };
        if !still_untracked {
            self.context_error(
                t(cx, key::version_control::CONTEXT_TRASH_STATE_CHANGED).to_owned(),
                cx,
            );
            return;
        }
        cx.emit(VersionControlEvent::TrashFiles {
            workdir: target.workdir,
            paths,
        });
    }

    fn confirm_discard(&mut self, target: MenuTarget, cx: &mut Context<Self>) {
        let paths = target.tracked_paths();
        if paths.is_empty() {
            return;
        }
        cx.emit(VersionControlEvent::DiscardFiles {
            workdir: target.workdir,
            paths,
        });
    }
}

#[cfg(test)]
#[path = "tests/context_menu_tests.rs"]
mod tests;
