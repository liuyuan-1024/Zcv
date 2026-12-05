use std::{path::Path, sync::Arc};

use gpui::TestAppContext;
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{DockPosition, WindowZoom, WorkspaceStorage};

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

#[gpui::test]
fn branch_requests_display_creation_checkout_and_deletion_errors(cx: &mut TestAppContext) {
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
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        zcv_editor::init(cx, Arc::new(LanguageRegistry::new()));
    });
    let project = crate::test_support::test_project(dir.path().to_path_buf(), cx);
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
                panel = Some(installed);
            },
        )
    });
    visual.run_until_parked();
    let panel = panel.unwrap();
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
