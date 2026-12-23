use std::{path::Path, sync::Arc};

use gpui::{TestAppContext, VisualTestContext};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{DockPosition, Panel, WindowZoom, WorkspaceStorage};

use super::*;

fn git(root: &Path, arguments: &[&str]) {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "测试仓库命令失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_test_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "master"]);
    git(
        dir.path(),
        &[
            "-c",
            "user.name=测试",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "初始提交",
        ],
    );
    dir
}

fn setup_workspace_panel<'a>(
    root: std::path::PathBuf,
    open_panel: bool,
    cx: &'a mut TestAppContext,
) -> (Entity<VersionControlPanel>, &'a mut VisualTestContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        zcv_editor::init(cx, Arc::new(LanguageRegistry::new()));
    });
    let project = crate::test_support::test_project(root, cx);
    let storage = tempfile::tempdir().expect("应创建独立的工作区存储目录");
    cx.set_global(WorkspaceStorage::new(storage.path().to_path_buf()));
    cx.on_quit(move || drop(storage));
    let mut panel = None;
    let (_workspace, visual) = cx.add_window_view(|window, cx| {
        Workspace::new_with_project(
            project,
            WindowZoom::default(),
            window,
            cx,
            |workspace, window, cx| {
                let installed = install(workspace, window, cx);
                workspace.register_panel(installed.clone(), DockPosition::Left, window, cx);
                if open_panel {
                    let name = VersionControlPanel::persistent_name();
                    assert!(workspace.open_panel(name, window, cx));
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
    for (index, action) in [
        GitBranchAction::Create("master".into()),
        GitBranchAction::Checkout("missing-test-branch".into()),
        GitBranchAction::Delete("missing-test-branch".into()),
    ]
    .into_iter()
    .enumerate()
    {
        panel.update(visual, |_, cx| cx.emit(VersionControlEvent::Branch(action)));
        visual.run_until_parked();
        assert!(
            visual
                .debug_bounds(["toast-0", "toast-1", "toast-2"][index])
                .is_some(),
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
    let origin_focus =
        visual.update(|window, cx| window.focused(cx).expect("打开面板后应持有焦点"));

    panel.update(visual, |_, cx| {
        cx.emit(VersionControlEvent::TrashFiles {
            workdir: canonical_root,
            paths: vec![canonical_file],
        });
    });
    visual.run_until_parked();

    assert!(
        visual.pending_prompt().is_none(),
        "新增文件移到回收站应使用应用内确认浮层，而非阻塞式系统框"
    );
    assert!(
        visual.debug_bounds("confirm-overlay-card").is_some(),
        "放弃新增文件前必须先弹出确认浮层"
    );
    assert_ne!(
        visual.update(|window, cx| window.focused(cx)),
        Some(origin_focus.clone()),
        "确认浮层打开后应接管焦点"
    );
    assert!(new_file.exists(), "用户确认前不应删除新增文件");

    let cancel_bounds = visual
        .debug_bounds("confirm-overlay-cancel")
        .expect("确认浮层应包含取消按钮");
    visual.simulate_click(cancel_bounds.center(), gpui::Modifiers::none());
    visual.run_until_parked();

    assert!(
        visual.debug_bounds("confirm-overlay-card").is_none(),
        "点击取消后应关闭确认浮层"
    );
    assert_eq!(
        visual.update(|window, cx| window.focused(cx)),
        Some(origin_focus),
        "取消确认浮层后焦点应恢复回原位置"
    );
    assert_eq!(
        std::fs::read_to_string(&new_file).unwrap(),
        "name = \"测试\"\n",
        "取消确认后新增文件应保持完好"
    );
}
