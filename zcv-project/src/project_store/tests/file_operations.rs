use std::{cell::RefCell, fs, rc::Rc};

use gpui::{AppContext, Entity, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::super::{
    fs_ops::{copy_entry_overwrite, sibling_tmp_path},
    *,
};
use crate::test_support::test_project;

const TINY_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;

fn temp_project(cx: &mut TestAppContext) -> (tempfile::TempDir, PathBuf, Entity<Project>) {
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    let project = test_project(root.clone(), cx);
    (dir, root, project)
}

#[gpui::test]
fn rename_root_files_languages_and_mixed_directories_preserve_open_documents(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 根重命名保持 root id、更新标签并发出 WorktreeRootChanged 事件
    let dir = tempfile::tempdir().unwrap();
    let old_root = dir.path().join("old-root");
    fs::create_dir_all(&old_root).unwrap();
    fs::write(old_root.join("same.txt"), "needle\n").unwrap();
    let old_root = AbsolutePathBuf::canonicalize(&old_root)
        .unwrap()
        .into_path_buf();
    let project = test_project(old_root.clone(), cx);
    let root_id = cx.read_entity(&project, |p, _| {
        p.display_path_for_path(&old_root.join("same.txt"))
            .unwrap()
            .root()
            .id
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&project, move |_, event: &ProjectEvent, _| {
            if let ProjectEvent::WorktreeRootChanged { id, .. } = event {
                sink.borrow_mut().push(*id);
            }
        })
    });
    let new_root = old_root.with_file_name("new-root");
    project
        .update(cx, |p, cx| p.rename_path(&old_root, &new_root, cx))
        .unwrap();
    assert!(!old_root.exists() && new_root.join("same.txt").exists());
    cx.read_entity(&project, |p, _| {
        let dp = p.display_path_for_path(&new_root.join("same.txt")).unwrap();
        assert_eq!(
            (dp.root().id, dp.relative().as_str(), dp.root().label()),
            (root_id, "same.txt", "new-root")
        );
    });
    assert_eq!(events.borrow().as_slice(), &[root_id]);

    // 2. 重命名文件保持已打开 buffer 索引，跨扩展名更新语言且不标脏
    let (_dir, root, project) = temp_project(cx);
    let (old_rs, new_py) = (root.join("old.rs"), root.join("new.py"));
    fs::write(&old_rs, "hello\n").unwrap();
    let source = project
        .update(cx, |p, cx| p.open_buffer(&old_rs, cx))
        .unwrap();
    let ver = source.read_with(cx, |b, _| b.version());
    project
        .update(cx, |p, cx| p.rename_path(&old_rs, &new_py, cx))
        .unwrap();
    assert!(!old_rs.exists() && new_py.exists());
    assert_eq!(
        project
            .update(cx, |p, cx| p.open_buffer(&new_py, cx))
            .unwrap(),
        source
    );
    source.read_with(cx, |b, _| {
        assert_eq!(
            (b.file_path(), b.version(), b.is_dirty(), b.language_name()),
            (Some(new_py), ver, false, Some("Python"))
        );
    });

    // 3. 混合目录重命名同时迁移文本与图像索引、保留脏编辑
    let (_dir, root, project) = temp_project(cx);
    let (old, new) = (root.join("old"), root.join("new"));
    fs::create_dir(&old).unwrap();
    fs::write(old.join("note.txt"), "原文\n").unwrap();
    fs::write(old.join("image.svg"), TINY_SVG).unwrap();
    let text = project
        .update(cx, |p, cx| p.open_buffer(&old.join("note.txt"), cx))
        .unwrap();
    let image = project
        .update(cx, |p, cx| p.open_image(&old.join("image.svg"), cx))
        .unwrap();
    text.update(cx, |t, cx| {
        t.edit(
            [Edit::insert(ByteOffset::ZERO, "未保存\n").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
    })
    .unwrap();
    let ver = text.read_with(cx, |t, _| t.text_snapshot().version());
    project
        .update(cx, |p, cx| p.rename_path(&old, &new, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        project
            .update(cx, |p, cx| p.open_buffer(&new.join("note.txt"), cx))
            .unwrap(),
        text
    );
    assert_eq!(
        project
            .update(cx, |p, cx| p.open_image(&new.join("image.svg"), cx))
            .unwrap(),
        image
    );
    text.read_with(cx, |t, _| {
        assert_eq!(t.text_snapshot().version(), ver);
        assert!(t.is_dirty() && t.file_path() == Some(new.join("note.txt")));
    });
    image.read_with(cx, |i, _| {
        assert!(i.path() == new.join("image.svg") && i.image().is_some())
    });
    project.read_with(cx, |p, _| {
        assert!(
            p.buffer_store.buffers_under_path(&old).is_empty()
                && p.image_store.images_under_path(&old).is_empty()
        );
    });
}

#[gpui::test]
fn create_directory_primitives_and_trash_path_validation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, project) = temp_project(cx);

    // create_path 拒绝已有文件/目录冲突与父目录逃逸
    let (file, folder) = (
        root.join("src/components/new.txt"),
        root.join("assets/icons/new-folder"),
    );
    project
        .update(cx, |p, cx| p.create_path(&file, false, cx))
        .unwrap();
    project
        .update(cx, |p, cx| p.create_path(&folder, true, cx))
        .unwrap();
    fs::write(&file, "existing content").unwrap();
    for (path, is_dir) in [
        (&file, false),
        (&file, true),
        (&folder, false),
        (&folder, true),
    ] {
        assert!(
            project
                .update(cx, |p, cx| p.create_path(path, is_dir, cx))
                .is_err()
        );
    }
    assert!(fs::read_to_string(&file).unwrap() == "existing content" && folder.is_dir());
    assert!(
        project
            .update(cx, |p, cx| p.create_path(
                &root.join("../outside.txt"),
                false,
                cx
            ))
            .is_err()
    );

    // trash_path 拒绝根目录与项目外路径
    for path in [root.clone(), PathBuf::from("/outside/file.txt")] {
        assert!(project.update(cx, |p, cx| p.trash_path(&path, cx)).is_err());
    }

    // missing_parent_dirs / create_dir_if_missing / remove_empty_dir
    let existing = root.join("existing");
    fs::create_dir(&existing).unwrap();
    let missing = cx.read_entity(&project, |p, _| {
        p.missing_parent_dirs(&existing.join("a/b/c.rs"))
    });
    assert_eq!(
        missing,
        vec![
            AbsolutePathBuf::new(existing.join("a")).unwrap(),
            AbsolutePathBuf::new(existing.join("a/b")).unwrap()
        ]
    );

    let (dir_a, dir_b, blocker) = (
        existing.join("a"),
        existing.join("a/b"),
        existing.join("blocker.txt"),
    );
    project
        .update(cx, |p, cx| p.create_dir_if_missing(&dir_b, cx))
        .unwrap();
    project
        .update(cx, |p, cx| p.create_dir_if_missing(&dir_b, cx))
        .unwrap();
    fs::write(&blocker, "file").unwrap();
    assert!(
        project
            .update(cx, |p, cx| p.create_dir_if_missing(&blocker, cx))
            .is_err()
    );

    let keep = dir_a.join("keep.txt");
    fs::write(&keep, "keep").unwrap();
    project
        .update(cx, |p, cx| p.remove_empty_dir(&dir_b, cx))
        .unwrap();
    assert!(!dir_b.exists());
    project
        .update(cx, |p, cx| p.remove_empty_dir(&dir_a, cx))
        .unwrap();
    assert!(dir_a.is_dir() && keep.is_file());
    project
        .update(cx, |p, cx| p.remove_empty_dir(&dir_b, cx))
        .unwrap();
    assert!(
        project
            .update(cx, |p, cx| p.remove_empty_dir(&root, cx))
            .is_err()
    );
}

#[gpui::test]
fn move_path_files_directories_overwrites_and_safety_guards(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 跨目录移动保留已打开 buffer 索引
    let (_dir, root, project) = temp_project(cx);
    fs::create_dir(root.join("sub")).unwrap();
    let (old_path, new_path) = (root.join("old.txt"), root.join("sub/new.txt"));
    fs::write(&old_path, "content").unwrap();
    let orig = project
        .update(cx, |p, cx| p.open_buffer(&old_path, cx))
        .unwrap();
    project
        .update(cx, |p, cx| p.move_path(&old_path, &new_path, false, cx))
        .unwrap();
    assert_eq!(
        project
            .update(cx, |p, cx| p.open_buffer(&new_path, cx))
            .unwrap(),
        orig
    );
    assert!(!old_path.exists() && new_path.exists());

    // 2. 文件移动冲突拒绝与 overwrite 替换
    let (src, dst) = (root.join("source.txt"), root.join("target.txt"));
    fs::write(&src, "源内容").unwrap();
    fs::write(&dst, "目标内容").unwrap();
    assert!(
        project
            .update(cx, |p, cx| p.move_path(&src, &dst, false, cx))
            .is_err()
    );
    assert_eq!(fs::read_to_string(&dst).unwrap(), "目标内容");
    project
        .update(cx, |p, cx| p.move_path(&src, &dst, true, cx))
        .unwrap();
    assert!(!src.exists() && fs::read_to_string(&dst).unwrap() == "源内容");

    // 3. 目录移动（无冲突与 overwrite 替换已有目录）
    let (src_dir, dst_dir) = (root.join("src"), root.join("dest"));
    fs::create_dir_all(src_dir.join("nested")).unwrap();
    fs::write(src_dir.join("nested/file.txt"), "内容").unwrap();
    project
        .update(cx, |p, cx| p.move_path(&src_dir, &dst_dir, false, cx))
        .unwrap();
    assert!(
        !src_dir.exists() && fs::read_to_string(dst_dir.join("nested/file.txt")).unwrap() == "内容"
    );

    let (src2, dst2) = (root.join("src2"), root.join("dest2"));
    fs::create_dir_all(src2.join("nested")).unwrap();
    fs::write(src2.join("nested/file.txt"), "新内容").unwrap();
    fs::create_dir_all(dst2.join("old")).unwrap();
    fs::write(dst2.join("old/legacy.txt"), "旧内容").unwrap();
    project
        .update(cx, |p, cx| p.move_path(&src2, &dst2, true, cx))
        .unwrap();
    assert!(
        !src2.exists()
            && fs::read_to_string(dst2.join("nested/file.txt")).unwrap() == "新内容"
            && !dst2.join("old/legacy.txt").exists()
    );

    // 4. 拒绝移动到自身内部或自身祖先（即使 overwrite = true）
    let guard = root.join("guard");
    fs::create_dir_all(guard.join("sub")).unwrap();
    fs::write(guard.join("file.txt"), "原有内容").unwrap();
    fs::write(guard.join("sub/file.txt"), "源内容").unwrap();
    let inside = guard.join("sub/x");
    assert!(
        project
            .update(cx, |p, cx| p.move_path(&guard, &inside, false, cx))
            .is_err()
    );
    assert!(guard.is_dir() && guard.join("file.txt").is_file() && !inside.exists());
    assert!(
        project
            .update(cx, |p, cx| p.move_path(
                &guard.join("sub"),
                &guard,
                true,
                cx
            ))
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(guard.join("sub/file.txt")).unwrap(),
        "源内容"
    );
    assert_eq!(
        fs::read_to_string(guard.join("file.txt")).unwrap(),
        "原有内容"
    );

    // 5. 覆盖已打开文本或图像目标在触碰磁盘前被拒绝
    let (from_txt, to_txt) = (root.join("from.txt"), root.join("to.txt"));
    fs::write(&from_txt, "source").unwrap();
    fs::write(&to_txt, "target").unwrap();
    let open_txt = project
        .update(cx, |p, cx| p.open_buffer(&to_txt, cx))
        .unwrap();
    assert!(
        project
            .update(cx, |p, cx| p.move_path(&from_txt, &to_txt, true, cx))
            .is_err()
    );
    assert_eq!(
        (
            fs::read_to_string(&from_txt).unwrap(),
            fs::read_to_string(&to_txt).unwrap()
        ),
        ("source".to_owned(), "target".to_owned())
    );
    assert_eq!(open_txt.read_with(cx, |b, _| b.file_path()), Some(to_txt));

    let (from_svg, to_svg) = (root.join("from.svg"), root.join("to.svg"));
    fs::write(&from_svg, TINY_SVG).unwrap();
    fs::write(&to_svg, TINY_SVG).unwrap();
    let open_img = project
        .update(cx, |p, cx| p.open_image(&to_svg, cx))
        .unwrap();
    assert!(
        project
            .update(cx, |p, cx| p.move_path(&from_svg, &to_svg, true, cx))
            .is_err()
    );
    assert!(fs::read(&from_svg).unwrap() == TINY_SVG && fs::read(&to_svg).unwrap() == TINY_SVG);
    assert_eq!(
        open_img.read_with(cx, |i, _| i.path().to_path_buf()),
        to_svg
    );
}

#[gpui::test]
async fn trashing_path_moves_file_to_system_trash_and_restores(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, project) = temp_project(cx);
    let file = root.join("to-trash-and-restore.txt");
    fs::write(&file, "recoverable content").unwrap();
    let expected = AbsolutePathBuf::canonicalize(&file).unwrap();
    let trash_id = project
        .update(cx, |p, cx| p.trash_path(&file, cx))
        .unwrap()
        .await
        .unwrap();
    assert!(!file.exists());
    assert_eq!(
        cx.read_entity(&project, |p, _| p.original_path_for_trash_id(trash_id)),
        Some(expected.clone())
    );

    fs::write(&file, "collision content").unwrap();
    let collision = project
        .update(cx, |p, cx| p.restore_trashed_entry(trash_id, cx))
        .await;
    assert!(matches!(
        collision,
        Err(TrashRestoreError::Collision { .. })
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "collision content");

    fs::remove_file(&file).unwrap();
    let restored = project
        .update(cx, |p, cx| p.restore_trashed_entry(trash_id, cx))
        .await
        .unwrap();
    assert_eq!(restored, expected);
    assert_eq!(fs::read_to_string(&file).unwrap(), "recoverable content");
    assert!(
        cx.read_entity(&project, |p, _| p.original_path_for_trash_id(trash_id))
            .is_none()
    );
    let repeat = project
        .update(cx, |p, cx| p.restore_trashed_entry(trash_id, cx))
        .await;
    assert!(matches!(repeat, Err(TrashRestoreError::AlreadyRestored)));
}

#[gpui::test]
async fn pending_file_load_follows_a_project_rename(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, project) = temp_project(cx);
    let (old, new) = (root.join("old.txt"), root.join("new.txt"));
    fs::write(&old, "hello\n").unwrap();
    let loaded = project.update(cx, |p, cx| p.open_buffer_async(old.clone(), cx));
    project
        .update(cx, |p, cx| p.rename_path(&old, &new, cx))
        .unwrap();
    let source = loaded.await.unwrap();
    assert_eq!(
        source.read_with(cx, |b, _| b.file_path()),
        Some(new.clone())
    );
    assert_eq!(
        project.update(cx, |p, cx| p.open_buffer(&new, cx)).unwrap(),
        source
    );
}

#[gpui::test]
async fn copy_path_background_tasks_overwrites_external_imports_and_guards(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, project) = temp_project(cx);

    // 1. 后台复制单文件与递归目录
    let (src_f, dst_f) = (root.join("single.txt"), root.join("single-copy.txt"));
    fs::write(&src_f, "内容").unwrap();
    project
        .update(cx, |p, cx| p.copy_path(&src_f, &dst_f, false, cx))
        .unwrap()
        .await
        .unwrap();
    assert!(src_f.is_file() && fs::read_to_string(&dst_f).unwrap() == "内容");

    let (src_d, dst_d) = (root.join("src"), root.join("copy"));
    fs::create_dir_all(src_d.join("嵌套")).unwrap();
    fs::write(src_d.join("顶层.md"), "顶层内容").unwrap();
    fs::write(src_d.join("嵌套/中文文件.txt"), "嵌套内容").unwrap();
    project
        .update(cx, |p, cx| p.copy_path(&src_d, &dst_d, false, cx))
        .unwrap()
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(dst_d.join("顶层.md")).unwrap(),
        "顶层内容"
    );
    assert_eq!(
        fs::read_to_string(dst_d.join("嵌套/中文文件.txt")).unwrap(),
        "嵌套内容"
    );
    assert!(src_d.join("嵌套/中文文件.txt").is_file());

    // 2. 拒绝复制到自身子树、自身祖先及无 overwrite 冲突；overwrite 替换目标
    assert!(
        project
            .update(cx, |p, cx| p.copy_path(
                &src_d,
                &src_d.join("copy"),
                false,
                cx
            ))
            .is_err()
    );
    assert!(!src_d.join("copy").exists());
    assert!(
        project
            .update(cx, |p, cx| p.copy_path(&src_d, &root, true, cx))
            .is_err()
    );
    assert!(src_d.join("顶层.md").is_file());

    let (ov_src, ov_dst) = (root.join("ov-src.txt"), root.join("ov-dst.txt"));
    fs::write(&ov_src, "新内容").unwrap();
    fs::write(&ov_dst, "旧内容").unwrap();
    assert!(
        project
            .update(cx, |p, cx| p.copy_path(&ov_src, &ov_dst, false, cx))
            .is_err()
    );
    assert!(ov_src.is_file() && fs::read_to_string(&ov_dst).unwrap() == "旧内容");
    project
        .update(cx, |p, cx| p.copy_path(&ov_src, &ov_dst, true, cx))
        .unwrap()
        .await
        .unwrap();
    assert!(ov_src.is_file() && fs::read_to_string(&ov_dst).unwrap() == "新内容");

    // 3. 外部目录导入（项目内入口拒绝项目外源；外部入口拒绝项目外目标）
    let ext = tempfile::tempdir().unwrap();
    let ext_dir = ext.path().join("源目录");
    fs::create_dir(&ext_dir).unwrap();
    fs::write(ext_dir.join("内容.txt"), "外部内容").unwrap();
    let imported = root.join("源目录");
    assert!(
        project
            .update(cx, |p, cx| p.copy_path(&ext_dir, &imported, false, cx))
            .is_err()
    );
    project
        .update(cx, |p, cx| {
            p.copy_external_path(&ext_dir, &imported, false, cx)
        })
        .unwrap()
        .await
        .unwrap();
    assert!(
        ext_dir.join("内容.txt").exists()
            && fs::read_to_string(imported.join("内容.txt")).unwrap() == "外部内容"
    );

    let ext_file = ext.path().join("source.txt");
    let ext_dst = ext.path().join("destination.txt");
    fs::write(&ext_file, "内容").unwrap();
    assert!(
        project
            .update(cx, |p, cx| p
                .copy_external_path(&ext_file, &ext_dst, false, cx))
            .is_err()
    );
    assert!(!ext_dst.exists());
}

#[test]
fn copy_entry_overwrite_replaces_entries_and_preserves_target_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("destination.txt");
    fs::write(&dst, "目标内容").unwrap();
    assert!(copy_entry_overwrite(&dir.path().join("missing.txt"), &dst).is_err());
    assert_eq!(fs::read_to_string(&dst).unwrap(), "目标内容");
    assert!(!sibling_tmp_path(&dst).exists());

    let src_f = dir.path().join("source.txt");
    fs::write(&src_f, "新内容").unwrap();
    copy_entry_overwrite(&src_f, &dst).unwrap();
    assert_eq!(fs::read_to_string(&dst).unwrap(), "新内容");

    let (src_d, dst_d) = (
        dir.path().join("source-dir"),
        dir.path().join("destination-dir"),
    );
    fs::create_dir_all(&src_d).unwrap();
    fs::write(src_d.join("new.txt"), "新目录内容").unwrap();
    fs::create_dir_all(&dst_d).unwrap();
    fs::write(dst_d.join("old.txt"), "旧目录内容").unwrap();
    copy_entry_overwrite(&src_d, &dst_d).unwrap();
    assert_eq!(
        fs::read_to_string(dst_d.join("new.txt")).unwrap(),
        "新目录内容"
    );
    assert!(!dst_d.join("old.txt").exists() && src_d.join("new.txt").is_file());
}

#[cfg(unix)]
#[test]
fn copying_directory_with_ancestor_symlink_does_not_hang() {
    use super::super::fs_ops::copy_entry_recursive;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("dir");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("real.txt"), "内容").unwrap();
    std::os::unix::fs::symlink(dir.path(), src.join("loop")).unwrap();
    let dst = dir.path().join("copy");
    copy_entry_recursive(&src, &dst).unwrap();
    assert_eq!(fs::read_to_string(dst.join("real.txt")).unwrap(), "内容");
    let link = dst.join("loop");
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), dir.path().to_path_buf());
}
