use super::*;
use zcv_git::StatusCode;
fn target(section: GitSection, status: FileStatus) -> MenuTarget {
    let path = AbsolutePathBuf::new(std::env::temp_dir().join("menu-test/file.txt")).unwrap();
    MenuTarget {
        workdir: path.parent().unwrap().to_path_buf(),
        section,
        path: Some(path.clone()),
        is_dir: false,
        files: vec![(path, status)],
    }
}
fn modified() -> FileStatus {
    FileStatus::Tracked {
        index_status: StatusCode::Modified,
        worktree_status: StatusCode::Modified,
    }
}
#[test]
fn context_menu_file_open_is_first_and_diff_commands_are_absent() {
    let target = target(GitSection::Unstaged, modified());
    let entries = target.entries();
    assert_eq!(entries[0], ("打开文件", MenuCommand::OpenFile, false));
    assert!(
        entries
            .iter()
            .any(|(_, command, _)| *command == MenuCommand::Stage)
    );
    assert!(
        entries
            .iter()
            .any(|(_, command, disabled)| *command == MenuCommand::Discard && !disabled)
    );
    assert!(!entries.iter().any(|(label, _, _)| label.contains("差异")));
}
#[test]
fn context_menu_staged_and_conflicted_files_do_not_offer_discard() {
    for section in [GitSection::Staged, GitSection::Conflict] {
        let status = if section == GitSection::Conflict {
            FileStatus::Unmerged
        } else {
            modified()
        };
        let entries = target(section, status).entries();
        assert!(!entries.iter().any(|(_, command, _)| matches!(
            command,
            MenuCommand::Discard | MenuCommand::TrashNewFile | MenuCommand::Stage
        )));
    }
}
#[test]
fn context_menu_new_file_discard_means_trash_and_deleted_file_discard_means_restore() {
    let entries = target(GitSection::Unstaged, FileStatus::Untracked).entries();
    assert!(
        entries
            .iter()
            .any(|(_, command, _)| *command == MenuCommand::TrashNewFile)
    );
    assert!(
        !entries
            .iter()
            .any(|(_, command, _)| *command == MenuCommand::Discard)
    );
    let entries = target(
        GitSection::Unstaged,
        FileStatus::Tracked {
            index_status: StatusCode::Unmodified,
            worktree_status: StatusCode::Deleted,
        },
    )
    .entries();
    assert_eq!(entries[0], ("打开文件", MenuCommand::OpenFile, true));
    assert!(
        entries
            .iter()
            .any(|(_, command, disabled)| *command == MenuCommand::Discard && !disabled)
    );
}
#[test]
fn context_menu_directory_discard_filters_out_new_files() {
    let mut target = target(GitSection::Unstaged, modified());
    target.is_dir = true;
    target.files.push((
        AbsolutePathBuf::new(target.path.as_ref().unwrap().join("new.txt")).unwrap(),
        FileStatus::Untracked,
    ));
    assert_eq!(target.tracked_paths().len(), 1);
    assert!(
        !target
            .entries()
            .iter()
            .any(|(_, command, _)| *command == MenuCommand::OpenFile)
    );
    target.path = None;
    assert!(
        target
            .entries()
            .iter()
            .any(|(label, _, _)| *label == "放弃全部未暂存更改…")
    );
}

#[gpui::test]
fn context_menu_discard_cancel_keeps_the_new_file(cx: &mut gpui::TestAppContext) {
    use std::sync::Arc;
    use zcv_language::LanguageRegistry;
    use zcv_settings::{SettingsStore, UserSettings};
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, Arc::new(LanguageRegistry::new())));
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("new.txt");
    std::fs::write(&file, "新增内容").unwrap();
    let project = crate::test_support::test_project(temp.path().to_path_buf(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    let path = AbsolutePathBuf::canonicalize(&file).unwrap();
    let target = MenuTarget {
        workdir: path.parent().unwrap().to_path_buf(),
        section: GitSection::Unstaged,
        path: Some(path.clone()),
        is_dir: false,
        files: vec![(path, FileStatus::Untracked)],
    };
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.confirm_discard(target, MenuCommand::TrashNewFile, window, cx)
        })
    });
    assert_eq!(cx.pending_prompt().unwrap().0, "删除新增文件");
    cx.simulate_prompt_answer("取消");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "新增内容");
}

#[test]
fn context_menu_path_actions_follow_project_tree_order() {
    for section in [
        GitSection::Staged,
        GitSection::Unstaged,
        GitSection::Conflict,
    ] {
        let target = target(section, modified());
        let entries = target.entries();
        let path_actions = entries
            .iter()
            .filter(|(_, command, _)| {
                matches!(
                    command,
                    MenuCommand::CopyAbsolute
                        | MenuCommand::CopyRelative
                        | MenuCommand::RevealSystem
                )
            })
            .map(|(label, _, _)| *label)
            .collect::<Vec<_>>();
        assert_eq!(
            path_actions,
            ["复制绝对路径", "复制相对路径", "在系统文件管理器中打开"]
        );
    }
}
