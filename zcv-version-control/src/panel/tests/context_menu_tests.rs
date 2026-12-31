use std::{fs, sync::Arc};

use gpui::{Modifiers, TestAppContext};
use zcv_git::{FileStatus, StatusCode};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use crate::project_diff::classify::Role;

fn target(section: ProjectDiffKind, status: FileStatus) -> MenuTarget {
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

fn init_context(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, Arc::new(LanguageRegistry::new())));
}

#[test]
fn context_menu_entries_match_file_status_and_section() {
    // 未暂存已修改文件：打开文件居首，含暂存与放弃，无“差异”项。
    let entries = target(ProjectDiffKind::Unstaged, modified()).entries(&zcv_i18n::Locale::ZhCn);
    assert_eq!(entries[0], ("打开文件", MenuCommand::OpenFile, false));
    assert!(entries.iter().any(|(_, c, _)| *c == MenuCommand::Stage));
    assert!(
        entries
            .iter()
            .any(|(_, c, d)| *c == MenuCommand::Discard && !d)
    );
    assert!(!entries.iter().any(|(label, _, _)| label.contains("差异")));

    // 已暂存与冲突文件不提供放弃/移到回收站/暂存。
    for (section, status) in [
        (ProjectDiffKind::Staged, modified()),
        (ProjectDiffKind::Conflict, FileStatus::Unmerged),
    ] {
        assert!(
            !target(section, status)
                .entries(&zcv_i18n::Locale::ZhCn)
                .iter()
                .any(|(_, c, _)| matches!(
                    c,
                    MenuCommand::Discard | MenuCommand::TrashNewFile | MenuCommand::Stage
                ))
        );
    }

    // 新文件放弃走回收站；已删除文件禁用打开文件并可放弃恢复。
    let untracked =
        target(ProjectDiffKind::Unstaged, FileStatus::Untracked).entries(&zcv_i18n::Locale::ZhCn);
    assert!(
        untracked
            .iter()
            .any(|(_, c, _)| *c == MenuCommand::TrashNewFile)
    );
    assert!(!untracked.iter().any(|(_, c, _)| *c == MenuCommand::Discard));

    let deleted = target(
        ProjectDiffKind::Unstaged,
        FileStatus::Tracked {
            index_status: StatusCode::Unmodified,
            worktree_status: StatusCode::Deleted,
        },
    )
    .entries(&zcv_i18n::Locale::ZhCn);
    assert_eq!(deleted[0], ("打开文件", MenuCommand::OpenFile, true));
    assert!(
        deleted
            .iter()
            .any(|(_, c, d)| *c == MenuCommand::Discard && !d)
    );

    // 路径解析仅对条目生效。
    for section in [
        ProjectDiffKind::Staged,
        ProjectDiffKind::Unstaged,
        ProjectDiffKind::Conflict,
    ] {
        let mut t = target(section, modified());
        let resolved = t.resolved_path().unwrap();
        assert_eq!(
            resolved.absolute.as_path(),
            t.workdir.join("file.txt").as_path()
        );
        assert_eq!(resolved.relative.as_deref(), Some("file.txt"));
        t.path = None;
        assert!(t.resolved_path().is_none());
    }
}

#[test]
fn context_menu_directory_section_and_role_group_labels() {
    let mut dir = target(ProjectDiffKind::Unstaged, modified());
    dir.is_dir = true;
    dir.files.push((
        AbsolutePathBuf::new(dir.path.as_ref().unwrap().join("new.txt")).unwrap(),
        FileStatus::Untracked,
    ));
    assert_eq!(dir.tracked_paths().len(), 1);
    assert!(
        !dir.entries(&zcv_i18n::Locale::ZhCn)
            .iter()
            .any(|(_, c, _)| *c == MenuCommand::OpenFile)
    );
    dir.path = None;
    dir.is_section = true;
    assert!(
        dir.entries(&zcv_i18n::Locale::ZhCn)
            .iter()
            .any(|(l, _, _)| *l == "放弃全部未暂存更改…")
    );

    for (section, status, expected) in [
        (
            ProjectDiffKind::Unstaged,
            modified(),
            vec![
                ("暂存更改", MenuCommand::Stage, false),
                ("放弃未暂存更改…", MenuCommand::Discard, false),
            ],
        ),
        (
            ProjectDiffKind::Staged,
            modified(),
            vec![("取消暂存", MenuCommand::Unstage, false)],
        ),
        (ProjectDiffKind::Conflict, FileStatus::Unmerged, vec![]),
    ] {
        let mut role = target(section, status);
        role.path = None;
        role.is_dir = true;
        assert_eq!(role.entries(&zcv_i18n::Locale::ZhCn), expected);
    }
}

#[gpui::test]
fn context_menu_role_group_targets_and_stages_only_matching_role(cx: &mut TestAppContext) {
    init_context(cx);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} 失败: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    for (p, initial) in [
        ("src/main.rs", "fn main() {}\n"),
        ("src/main_test.rs", "#[test] fn t() {}\n"),
        ("Cargo.toml", "[package]\nname = \"demo\"\n"),
        ("docs/guide.md", "# guide\n"),
    ] {
        fs::write(root.join(p), initial).unwrap();
    }
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);
    for (p, updated) in [
        ("src/main.rs", "fn main() { let x = 1; }\n"),
        ("src/main_test.rs", "#[test] fn t() { assert!(true); }\n"),
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        ("docs/guide.md", "# guide\nupdated\n"),
    ] {
        fs::write(root.join(p), updated).unwrap();
    }

    let project = crate::test_support::test_project(root, cx);
    let (panel, visual) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let button = visual
        .debug_bounds("version-control-grouping-button")
        .unwrap();
    visual.simulate_click(button.center(), Modifiers::default());
    visual.run_until_parked();

    let source_header = panel.read_with(visual, |panel, _| {
        panel
            .state
            .borrow()
            .rows()
            .iter()
            .find(|r| {
                matches!(
                    r,
                    GitRow::Header {
                        section: ProjectDiffKind::Unstaged,
                        role: Some(Role::Source),
                        ..
                    }
                )
            })
            .cloned()
            .unwrap()
    });
    let (workdir, target) = visual.update(|_, cx| {
        let p = panel.read(cx);
        let workdir = p
            .project
            .read(cx)
            .git_store()
            .read(cx)
            .active_repository_workdir()
            .unwrap()
            .to_path_buf();
        (workdir, p.menu_target(&source_header, cx).unwrap())
    });
    let rel_paths: Vec<_> = target
        .files
        .iter()
        .map(|(p, _)| p.as_path().strip_prefix(&workdir).unwrap().to_path_buf())
        .collect();
    assert_eq!(rel_paths, [PathBuf::from("src/main.rs")]);
    assert_eq!(
        target.entries(&zcv_i18n::Locale::ZhCn),
        [
            ("暂存更改", MenuCommand::Stage, false),
            ("放弃未暂存更改…", MenuCommand::Discard, false)
        ]
    );

    visual.update(|w, cx| {
        panel.update(cx, |p, cx| {
            p.run_context_command(target, MenuCommand::Stage, w, cx)
        })
    });
    visual.run_until_parked();
    visual.run_until_parked();

    let staged_rel: Vec<_> = panel.read_with(visual, |panel, _| {
        panel
            .state
            .borrow()
            .rows()
            .iter()
            .filter_map(|r| match r {
                GitRow::Entry(e) if e.section == ProjectDiffKind::Staged => {
                    Some(PathBuf::from(&e.name))
                }
                _ => None,
            })
            .collect()
    });
    assert_eq!(staged_rel, [PathBuf::from("src/main.rs")]);
}

#[gpui::test]
fn context_menu_trash_new_file_rejects_stale_repo_without_blocking_prompt(cx: &mut TestAppContext) {
    init_context(cx);
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("new.txt");
    fs::write(&file, "新增内容").unwrap();
    let project = crate::test_support::test_project(temp.path().to_path_buf(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    let path = AbsolutePathBuf::canonicalize(&file).unwrap();
    let target = MenuTarget {
        workdir: path.parent().unwrap().to_path_buf(),
        section: ProjectDiffKind::Unstaged,
        path: Some(path.clone()),
        is_dir: false,
        is_section: false,
        files: vec![(path, FileStatus::Untracked)],
    };
    cx.update(|w, cx| {
        panel.update(cx, |p, cx| {
            p.run_context_command(target, MenuCommand::TrashNewFile, w, cx)
        })
    });
    assert!(
        cx.pending_prompt().is_none(),
        "移到回收站不应弹阻塞式系统框"
    );
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(file).unwrap(), "新增内容");
}
