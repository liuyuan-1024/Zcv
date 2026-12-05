use std::fs;

use gpui::{AppContext, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::ByteOffset;

use super::super::*;
use crate::test_support::test_project;

#[gpui::test]
async fn background_file_load_installs_one_shared_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let first_path = directory.path().join("first.txt");
    let second_path = directory.path().join("second.txt");
    fs::write(&first_path, "后台读取\n").expect("应写入文件");
    fs::write(&second_path, "同一路径\n").expect("应写入文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    let first = project
        .update(cx, |project, cx| {
            project.open_buffer_async(first_path.clone(), cx)
        })
        .await
        .expect("后台打开应成功");
    let reopened = project.update(cx, |project, cx| project.open_buffer(&first_path, cx));
    assert_eq!(first, reopened.expect("已打开的文件应复用"));
    let snapshot = cx.read_entity(&first, |buffer, _| buffer.text_snapshot());
    let range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("全文范围应有效");
    assert_eq!(snapshot.slice_text(range).unwrap().as_str(), "后台读取\n");

    let loading = project.update(cx, |project, cx| {
        project.open_buffer_async(second_path.clone(), cx)
    });
    let opened = project
        .update(cx, |project, cx| project.open_buffer(&second_path, cx))
        .expect("同步打开应成功");
    assert_eq!(loading.await.expect("后台打开应复用已存在文档"), opened);
}

#[gpui::test]
fn released_document_drops_project_subscription_and_path_index(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let file = directory.path().join("open.txt");
    fs::write(&file, "内容").expect("应创建文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开文件");
    let indexed_file = normalize_for_comparison(&file).expect("文件路径应可规范化");
    project.read_with(cx, |project, _| {
        assert_eq!(project.buffer_store.subscriptions.len(), 1);
        assert_eq!(
            project.buffer_store.buffers_under_path(&indexed_file),
            vec![buffer.clone()]
        );
    });

    drop(buffer);
    cx.run_until_parked();
    project.read_with(cx, |project, _| {
        assert!(project.buffer_store.subscriptions.is_empty());
        assert!(
            project
                .buffer_store
                .buffers_under_path(&indexed_file)
                .is_empty()
        );
    });
}
