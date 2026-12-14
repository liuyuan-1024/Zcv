use std::fs;

use gpui::TestAppContext;
use zcv_settings::{SettingsStore, UserSettings};

use crate::test_support::test_project;

#[gpui::test]
async fn directory_navigation_respects_scan_policy_and_supports_external_files(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings {
        file_scan_exclusions: vec!["**/hidden.txt".into()],
        ..UserSettings::default()
    }));
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let project = test_project(root.path().to_path_buf(), cx);
    for directory in [root.path(), external.path()] {
        fs::create_dir(directory.join("nested")).unwrap();
        for name in ["file10.rs", "file2.rs", "hidden.txt"] {
            fs::write(directory.join(name), "").unwrap();
        }
        let entries = project
            .update(cx, |project, cx| {
                project.directory_entries(directory.to_path_buf(), cx)
            })
            .await
            .unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["nested", "file2.rs", "file10.rs"]
        );
        assert!(entries[0].is_dir);
        assert!(entries[1..].iter().all(|entry| !entry.is_dir));
    }
    let result = project
        .update(cx, |project, cx| {
            project.directory_entries(root.path().join("missing"), cx)
        })
        .await;
    assert!(result.is_err(), "导航到已经消失的目录必须返回错误");
}
