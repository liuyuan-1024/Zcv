use std::fs;

use gpui::TestAppContext;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

use crate::test_support::test_project;

const SMALL_SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"></svg>"#;
const LARGE_SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"></svg>"#;

#[gpui::test]
fn image_document_reuses_identity_and_reloads_across_edits_rename_and_move(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    fs::create_dir(root.join("target")).unwrap();
    let initial = root.join("diagram.svg");
    let renamed = root.join("renamed.svg");
    let moved = root.join("target/renamed.svg");
    fs::write(&initial, SMALL_SVG).unwrap();

    let project = test_project(root, cx);
    let image = project
        .update(cx, |p, cx| p.open_image(&initial, cx))
        .unwrap();
    // 同一路径复用存活实体。
    assert_eq!(
        image.entity_id(),
        project
            .update(cx, |p, cx| p.open_image(&initial, cx))
            .unwrap()
            .entity_id()
    );
    cx.run_until_parked();
    let small_width = image.read_with(cx, |doc, _| doc.image().unwrap().size(0).width);

    // 磁盘内容变化后重载出更大尺寸。
    fs::write(&initial, LARGE_SVG).unwrap();
    image.update(cx, |doc, cx| doc.file_changed_on_disk(cx));
    cx.run_until_parked();
    let large_width = image.read_with(cx, |doc, _| doc.image().unwrap().size(0).width);
    assert!(large_width > small_width);

    // 重命名保持实体身份，并能从新路径继续重载。
    project
        .update(cx, |p, cx| p.rename_path(&initial, &renamed, cx))
        .unwrap();
    assert_eq!(
        image.read_with(cx, |doc, _| doc.path().to_path_buf()),
        renamed
    );
    assert_eq!(
        project
            .update(cx, |p, cx| p.open_image(&renamed, cx))
            .unwrap(),
        image
    );
    fs::write(&renamed, SMALL_SVG).unwrap();
    image.update(cx, |doc, cx| doc.file_changed_on_disk(cx));
    cx.run_until_parked();
    image.read_with(cx, |doc, _| {
        assert!(doc.error().is_none());
        assert_eq!(doc.image().unwrap().size(0).width, small_width);
    });

    // 跨目录移动同样保持实体身份并更新路径。
    project
        .update(cx, |p, cx| p.move_path(&renamed, &moved, false, cx))
        .unwrap();
    assert_eq!(
        project
            .update(cx, |p, cx| p.open_image(&moved, cx))
            .unwrap(),
        image
    );
    assert_eq!(
        image.read_with(cx, |doc, _| doc.path().to_path_buf()),
        moved
    );
}
