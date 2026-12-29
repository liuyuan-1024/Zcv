use std::sync::Arc;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{DockPosition, Panel, WindowZoom, WorkspaceStorage};

use super::*;

fn init_test_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "测试仓库命令失败：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-q", "-b", "master"]);
    run(&[
        "-c",
        "user.name=测试",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "初始提交",
    ]);
    dir
}

fn setup_workspace_panel(
    root: std::path::PathBuf,
    open_panel: bool,
    cx: &mut TestAppContext,
) -> (Entity<VersionControlPanel>, &mut VisualTestContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        zcv_editor::init(cx, Arc::new(LanguageRegistry::new()));
    });
    let project = crate::test_support::test_project(root, cx);
    let storage = tempfile::tempdir().unwrap();
    cx.set_global(WorkspaceStorage::new(storage.path().to_path_buf()));
    cx.on_quit(move || drop(storage));
    let mut panel = None;
    let (_workspace, visual) = cx.add_window_view(|window, cx| {
        Workspace::new_with_project(
            project,
            WindowZoom::default(),
            window,
            cx,
            |ws, window, cx| {
                let installed = install(ws, window, cx);
                ws.register_panel(installed.clone(), DockPosition::Left, window, cx);
                if open_panel {
                    assert!(ws.open_panel(VersionControlPanel::persistent_name(), window, cx));
                }
                panel = Some(installed);
            },
        )
    });
    visual.run_until_parked();
    (panel.unwrap(), visual)
}

#[gpui::test]
fn branch_requests_display_creation_checkout_and_deletion_errors(cx: &mut TestAppContext) {
    let dir = init_test_repo();
    let (panel, visual) = setup_workspace_panel(dir.path().to_path_buf(), false, cx);
    for (toast_id, action) in [
        ("toast-0", GitBranchAction::Create("master".into())),
        (
            "toast-1",
            GitBranchAction::Checkout("missing-test-branch".into()),
        ),
        (
            "toast-2",
            GitBranchAction::Delete("missing-test-branch".into()),
        ),
    ] {
        panel.update(visual, |_, cx| cx.emit(VersionControlEvent::Branch(action)));
        visual.run_until_parked();
        assert!(
            visual.debug_bounds(toast_id).is_some(),
            "分支操作失败必须通过工作区提示"
        );
    }
}

#[gpui::test]
fn trash_files_requires_confirmation_before_moving_new_files_to_trash(cx: &mut TestAppContext) {
    let dir = init_test_repo();
    let new_file = dir.path().join("new-theme.toml");
    std::fs::write(&new_file, "name = \"测试\"\n").unwrap();
    let canonical_root = AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    let canonical_file = AbsolutePathBuf::canonicalize(&new_file).unwrap();

    let (panel, visual) = setup_workspace_panel(canonical_root.clone(), true, cx);
    let origin_focus = visual.update(|w, cx| w.focused(cx).expect("打开面板后应持有焦点"));

    panel.update(visual, |_, cx| {
        cx.emit(VersionControlEvent::TrashFiles {
            workdir: canonical_root,
            paths: vec![canonical_file],
        });
    });
    visual.run_until_parked();

    assert!(
        visual.pending_prompt().is_none(),
        "应使用应用内确认浮层而非阻塞式系统框"
    );
    assert!(visual.debug_bounds("confirm-overlay-card").is_some());
    assert_ne!(
        visual.update(|w, cx| w.focused(cx)),
        Some(origin_focus.clone())
    );
    assert!(new_file.exists(), "用户确认前不应删除新增文件");

    let cancel = visual.debug_bounds("confirm-overlay-cancel").unwrap();
    visual.simulate_click(cancel.center(), Modifiers::none());
    visual.run_until_parked();

    assert!(visual.debug_bounds("confirm-overlay-card").is_none());
    assert_eq!(visual.update(|w, cx| w.focused(cx)), Some(origin_focus));
    assert_eq!(
        std::fs::read_to_string(&new_file).unwrap(),
        "name = \"测试\"\n"
    );
}
