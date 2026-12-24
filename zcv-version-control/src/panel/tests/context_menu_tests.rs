use std::{fs, sync::Arc};

use gpui::{Modifiers, TestAppContext};
use zcv_git::{FileStatus, StatusCode};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
fn target(section: GitSection, status: FileStatus) -> MenuTarget {
    let path = AbsolutePathBuf::new(std::env::temp_dir().join("menu-test/file.txt")).unwrap();
    MenuTarget {
        workdir: path.parent().unwrap().to_path_buf(),
        section,
        path: Some(path.clone()),
        is_dir: false,
        is_section: false,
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
    target.is_section = true;
    assert!(
        target
            .entries()
            .iter()
            .any(|(label, _, _)| *label == "放弃全部未暂存更改…")
    );
}

#[test]
fn context_menu_role_group_uses_non_section_labels_without_path_actions() {
    let mut unstaged = target(GitSection::Unstaged, modified());
    unstaged.path = None;
    unstaged.is_dir = true;
    unstaged.is_section = false;
    assert_eq!(
        unstaged.entries(),
        [
            ("暂存更改", MenuCommand::Stage, false),
            ("放弃未暂存更改…", MenuCommand::Discard, false),
        ]
    );

    let mut staged = target(GitSection::Staged, modified());
    staged.path = None;
    staged.is_dir = true;
    staged.is_section = false;
    assert_eq!(
        staged.entries(),
        [("取消暂存", MenuCommand::Unstage, false)]
    );

    let mut conflict = target(GitSection::Conflict, FileStatus::Unmerged);
    conflict.path = None;
    conflict.is_dir = true;
    conflict.is_section = false;
    assert!(conflict.entries().is_empty());
}

#[gpui::test]
fn context_menu_role_group_targets_and_stages_only_matching_role(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, Arc::new(LanguageRegistry::new())));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let run = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} 失败: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("src/main_test.rs"), "#[test] fn t() {}\n").unwrap();
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    fs::write(root.join("docs/guide.md"), "# guide\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);
    fs::write(root.join("src/main.rs"), "fn main() { let x = 1; }\n").unwrap();
    fs::write(
        root.join("src/main_test.rs"),
        "#[test] fn t() { assert!(true); }\n",
    )
    .unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(root.join("docs/guide.md"), "# guide\nupdated\n").unwrap();

    let project = crate::test_support::test_project(root.clone(), cx);
    let (panel, visual) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let button = visual
        .debug_bounds("version-control-grouping-button")
        .expect("应存在分组切换按钮");
    visual.simulate_click(button.center(), Modifiers::default());
    visual.run_until_parked();

    let source_header = panel.read_with(visual, |panel, _| {
        panel
            .state
            .borrow()
            .rows()
            .iter()
            .find(|row| {
                matches!(
                    row,
                    GitRow::Header {
                        section: GitSection::Unstaged,
                        role: Some(Role::Source),
                        ..
                    }
                )
            })
            .cloned()
            .expect("应存在核心源码分组标题")
    });
    let workdir = visual.update(|_, cx| {
        panel
            .read(cx)
            .project
            .read(cx)
            .git_store()
            .read(cx)
            .active_repository_workdir()
            .unwrap()
            .to_path_buf()
    });
    let target = visual.update(|_, cx| {
        panel
            .read(cx)
            .menu_target(&source_header, cx)
            .expect("角色分组标题应有右键菜单目标")
    });
    let rel_paths = target
        .files
        .iter()
        .map(|(path, _)| path.as_path().strip_prefix(&workdir).unwrap().to_path_buf())
        .collect::<Vec<_>>();
    assert_eq!(rel_paths, [PathBuf::from("src/main.rs")]);
    assert_eq!(
        target.entries(),
        [
            ("暂存更改", MenuCommand::Stage, false),
            ("放弃未暂存更改…", MenuCommand::Discard, false),
        ]
    );

    visual.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.run_context_command(target, MenuCommand::Stage, window, cx);
        });
    });
    visual.run_until_parked();
    visual.run_until_parked();

    let staged_rel = panel.read_with(visual, |panel, _| {
        panel
            .state
            .borrow()
            .rows()
            .iter()
            .filter_map(|row| match row {
                GitRow::Entry(entry) if entry.section == GitSection::Staged => {
                    Some(PathBuf::from(&entry.name))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(staged_rel, [PathBuf::from("src/main.rs")]);
}

#[gpui::test]
fn context_menu_trash_new_file_rejects_stale_repo_without_blocking_prompt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, Arc::new(LanguageRegistry::new())));
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("new.txt");
    fs::write(&file, "新增内容").unwrap();
    let project = crate::test_support::test_project(temp.path().to_path_buf(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    let path = AbsolutePathBuf::canonicalize(&file).unwrap();
    let target = MenuTarget {
        workdir: path.parent().unwrap().to_path_buf(),
        section: GitSection::Unstaged,
        path: Some(path.clone()),
        is_dir: false,
        is_section: false,
        files: vec![(path, FileStatus::Untracked)],
    };
    cx.update(|_, cx| {
        panel.update(cx, |panel, cx| panel.trash_new_files(target, cx));
    });
    assert!(
        cx.pending_prompt().is_none(),
        "移到回收站不应弹阻塞式系统框"
    );
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(file).unwrap(), "新增内容");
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
