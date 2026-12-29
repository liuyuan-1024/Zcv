use std::fs;

use gpui::{AppContext, TestAppContext};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::ByteOffset;

use super::*;

fn new_store() -> BufferStore {
    BufferStore::new(Arc::new(LanguageRegistry::new()))
}

fn read_text(buffer: &Entity<LanguageBuffer>, cx: &TestAppContext) -> String {
    cx.read_entity(buffer, |b, _| {
        let snap = b.text_snapshot();
        snap.slice_byte_range(ByteOffset::ZERO, snap.len_bytes())
            .unwrap()
            .as_str()
            .to_owned()
    })
}

#[gpui::test]
fn buffer_identity_reuse_isolation_and_survival(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.txt");
    fs::write(&path, "共享内容").unwrap();

    // 同一 store 复用实体；不同 store 隔离实体。
    let mut store = new_store();
    let mut other = new_store();
    let (first, second, isolated) = cx.update(|cx| {
        (
            store.open_buffer(&path, cx).unwrap(),
            store.open_buffer(&path, cx).unwrap(),
            other.open_buffer(&path, cx).unwrap(),
        )
    });
    assert_eq!(first, second);
    assert_ne!(first, isolated);

    // 存活文档不因磁盘变成非法 UTF-8 或被删除而重读/重建。
    fs::write(&path, [0xff, 0xfe, 0xff]).unwrap();
    assert_eq!(cx.update(|cx| store.open_buffer(&path, cx).unwrap()), first);
    fs::remove_file(&path).unwrap();
    assert_eq!(cx.update(|cx| store.open_buffer(&path, cx).unwrap()), first);
    assert_eq!(read_text(&first, cx), "共享内容");

    // 缺失文件打开的空文档在文件重建后保持同一实体身份。
    let deleted_path = dir.path().join("deleted.txt");
    let deleted = cx.update(|cx| store.open_deleted_buffer(&deleted_path, cx).unwrap());
    fs::write(&deleted_path, "重新创建").unwrap();
    assert_eq!(
        cx.update(|cx| store.open_buffer(&deleted_path, cx).unwrap()),
        deleted
    );
}

#[gpui::test]
fn released_buffer_is_loaded_again(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reload.txt");
    fs::write(&path, "第一次").unwrap();

    let mut store = new_store();
    let first_id = cx.update(|cx| store.open_buffer(&path, cx).unwrap().entity_id());
    cx.run_until_parked();

    fs::write(&path, "第二次").unwrap();
    let second = cx.update(|cx| store.open_buffer(&path, cx).unwrap());
    assert_ne!(first_id, second.entity_id());
    assert_eq!(read_text(&second, cx), "第二次");
}

#[gpui::test]
fn directory_events_find_only_live_buffers_in_the_subtree(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    let file = root.join("file.txt");
    let nested = root.join("sub/nested.txt");
    let sibling = root.join("sibling.txt");
    fs::create_dir_all(root.join("sub")).unwrap();
    for (p, body) in [(&file, "文件"), (&nested, "嵌套"), (&sibling, "同级")] {
        fs::write(p, body).unwrap();
    }

    let mut store = new_store();
    let (file_buf, nested_buf, sibling_buf) = cx.update(|cx| {
        (
            store.open_buffer(&file, cx).unwrap(),
            store.open_buffer(&nested, cx).unwrap(),
            store.open_buffer(&sibling, cx).unwrap(),
        )
    });
    assert_eq!(store.buffers_under_path(&file), vec![file_buf]);
    assert_eq!(
        store.buffers_under_path(&root.join("sub")),
        vec![nested_buf]
    );
    assert_eq!(store.buffers_under_path(&sibling), vec![sibling_buf]);
}
