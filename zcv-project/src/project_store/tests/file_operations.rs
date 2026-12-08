use std::fs;

use gpui::{AppContext, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::super::{
    fs_ops::{copy_entry_overwrite, sibling_tmp_path},
    *,
};
use crate::test_support::test_project;

#[gpui::test]
fn renaming_root_preserves_id_and_updates_display_label(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let old_root = directory.path().join("old-root");
    fs::create_dir_all(&old_root).expect("应创建根目录");
    let old_file = old_root.join("same.txt");
    fs::write(&old_file, "needle\n").expect("应创建文件");
    let old_root = AbsolutePathBuf::canonicalize(&old_root)
        .expect("旧根应可规范化")
        .into_path_buf();
    let old_file = old_root.join("same.txt");
    let project = test_project(old_root.clone(), cx);
    let root_id = cx.read_entity(&project, |project, _| {
        project
            .display_path_for_path(&old_file)
            .expect("文件应属于根")
            .root()
            .id
    });
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = events.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&project, move |_, event: &ProjectEvent, _| {
            if let ProjectEvent::WorktreeRootChanged { id, .. } = event {
                sink.borrow_mut().push(*id);
            }
        })
    });

    let new_root = old_root.with_file_name("new-root");
    project
        .update(cx, |project, cx| {
            project.rename_path(&old_root, &new_root, cx)
        })
        .expect("根重命名应成功");
    assert!(!old_root.exists());
    let new_file = new_root.join("same.txt");
    assert!(new_file.exists());
    cx.read_entity(&project, |project, _| {
        let display_path = project
            .display_path_for_path(&new_file)
            .expect("重命名后文件仍应属于根");
        assert_eq!(display_path.root().id, root_id);
        assert_eq!(display_path.relative().as_str(), "same.txt");
        assert_eq!(display_path.root().label(), "new-root");
    });
    assert_eq!(events.borrow().as_slice(), &[root_id]);
}

#[gpui::test]
fn renaming_file_keeps_open_buffer_indexed_by_new_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let old_path = directory.path().join("old.txt");
    let new_path = directory.path().join("new.txt");
    fs::write(&old_path, "content").expect("应创建测试文件");

    let project = test_project(directory.path().to_path_buf(), cx);
    let original = project.update(cx, |project, cx| {
        project.open_buffer(&old_path, cx).expect("应打开测试文件")
    });
    project
        .update(cx, |project, cx| {
            project.rename_path(&old_path, &new_path, cx)
        })
        .expect("应重命名测试文件");
    let reopened = project.update(cx, |project, cx| {
        project
            .open_buffer(&new_path, cx)
            .expect("应从新路径打开文件")
    });

    assert_eq!(original, reopened);
    assert!(!old_path.exists());
    assert!(new_path.exists());
}

#[gpui::test]
fn creating_path_rejects_existing_file_and_directory_collisions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let file = directory.path().join("src/components/new.txt");
    let folder = directory.path().join("assets/icons/new-folder");
    let project = test_project(directory.path().to_path_buf(), cx);

    project
        .update(cx, |project, cx| project.create_path(&file, false, cx))
        .expect("应创建文件");
    project
        .update(cx, |project, cx| project.create_path(&folder, true, cx))
        .expect("应创建目录");
    fs::write(&file, "existing content").expect("应写入已有文件内容");

    for (path, is_dir) in [
        (&file, false),
        (&file, true),
        (&folder, false),
        (&folder, true),
    ] {
        assert!(
            project
                .update(cx, |project, cx| project.create_path(path, is_dir, cx))
                .is_err(),
            "不应覆盖已有条目：{}",
            path.display()
        );
    }
    assert_eq!(
        fs::read_to_string(&file).expect("应读取已有文件"),
        "existing content",
        "创建冲突不应改动已有文件内容"
    );
    assert!(folder.is_dir(), "创建冲突不应替换已有目录");

    let unsafe_path = directory.path().join("../outside.txt");
    assert!(
        project
            .update(cx, |project, cx| {
                project.create_path(&unsafe_path, false, cx)
            })
            .is_err(),
        "不应允许父目录逃逸"
    );
}

#[gpui::test]
fn trashing_path_rejects_project_root_and_outside_entries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = test_project(directory.path().to_path_buf(), cx);

    for path in [
        directory.path().to_path_buf(),
        PathBuf::from("/outside/file.txt"),
    ] {
        assert!(
            project
                .update(cx, |project, cx| project.trash_path(&path, cx))
                .is_err(),
            "不应允许删除 {}",
            path.display()
        );
    }
}

#[gpui::test]
async fn trashing_path_moves_file_to_system_trash_and_restores(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let file = directory.path().join("to-trash-and-restore.txt");
    fs::write(&file, "recoverable content").expect("应创建测试文件");
    let expected_path = AbsolutePathBuf::canonicalize(&file).expect("测试文件路径应可规范化");
    let project = test_project(directory.path().to_path_buf(), cx);

    let task = project
        .update(cx, |project, cx| project.trash_path(&file, cx))
        .expect("校验应通过");
    let trash_id = task.await.expect("应移到系统废纸篓并返回 TrashId");

    assert!(!file.exists(), "被删除文件应不再位于原路径");
    assert_eq!(
        cx.read_entity(&project, |project, _| project
            .original_path_for_trash_id(trash_id)),
        Some(expected_path.clone()),
        "应能按 TrashId 查询原路径"
    );

    // 原位置存在冲突时拒绝覆盖，并保留 TrashId 供后续重试。
    fs::write(&file, "collision content").expect("应创建冲突文件");
    let collision = project
        .update(cx, |project, cx| {
            project.restore_trashed_entry(trash_id, cx)
        })
        .await;
    assert!(
        matches!(collision, Err(TrashRestoreError::Collision { .. })),
        "原位置被占用时应返回 Collision，实际：{collision:?}"
    );
    assert_eq!(
        fs::read_to_string(&file).expect("应保留冲突文件"),
        "collision content"
    );

    // 移除冲突文件后重试恢复应成功，并消费 TrashId。
    fs::remove_file(&file).expect("应移除冲突文件");
    let restored = project
        .update(cx, |project, cx| {
            project.restore_trashed_entry(trash_id, cx)
        })
        .await
        .expect("移除冲突后应能从回收站恢复");
    assert_eq!(restored, expected_path);
    assert_eq!(
        fs::read_to_string(&file).expect("应读取恢复后的文件"),
        "recoverable content"
    );
    assert!(
        cx.read_entity(&project, |project, _| project
            .original_path_for_trash_id(trash_id))
            .is_none(),
        "恢复成功后应清除 TrashId 登记"
    );

    // 同一 TrashId 不可重复恢复。
    let repeat = project
        .update(cx, |project, cx| {
            project.restore_trashed_entry(trash_id, cx)
        })
        .await;
    assert!(
        matches!(repeat, Err(TrashRestoreError::AlreadyRestored)),
        "已消费的 TrashId 再次恢复应返回 AlreadyRestored，实际：{repeat:?}"
    );
}

#[gpui::test]
fn directory_primitives_support_idempotent_create_empty_remove_and_missing_parents(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("根路径应可规范化")
        .into_path_buf();
    let existing = root.join("existing");
    fs::create_dir(&existing).expect("应创建已有目录");
    let project = test_project(root.clone(), cx);

    // missing_parent_dirs 只返回尚不存在的祖先目录，按从浅到深排序。
    let target_file = existing.join("a").join("b").join("c.rs");
    let missing = cx.read_entity(&project, |project, _| {
        project.missing_parent_dirs(&target_file)
    });
    assert_eq!(
        missing,
        vec![
            AbsolutePathBuf::new(existing.join("a")).expect("绝对路径"),
            AbsolutePathBuf::new(existing.join("a").join("b")).expect("绝对路径"),
        ]
    );

    // create_dir_if_missing 幂等创建目录，遇到同名文件则报错。
    let dir_a = existing.join("a");
    let dir_b = dir_a.join("b");
    project
        .update(cx, |project, cx| project.create_dir_if_missing(&dir_b, cx))
        .expect("应创建缺失目录");
    project
        .update(cx, |project, cx| project.create_dir_if_missing(&dir_b, cx))
        .expect("目录已存在时应幂等成功");
    let blocker = existing.join("blocker.txt");
    fs::write(&blocker, "file").expect("应创建同名文件");
    assert!(
        project
            .update(cx, |project, cx| {
                project.create_dir_if_missing(&blocker, cx)
            })
            .is_err(),
        "同名位置存在非目录条目时应拒绝"
    );

    // remove_empty_dir 仅在目录为空时删除；非空目录与不存在路径静默保留，根目录拒绝。
    let keep = dir_a.join("keep.txt");
    fs::write(&keep, "keep").expect("应创建保留文件");
    project
        .update(cx, |project, cx| project.remove_empty_dir(&dir_b, cx))
        .expect("空目录应成功删除");
    assert!(!dir_b.exists(), "空目录 b 应已删除");
    project
        .update(cx, |project, cx| project.remove_empty_dir(&dir_a, cx))
        .expect("非空目录应静默保留");
    assert!(dir_a.is_dir(), "非空目录 a 不应被删除");
    assert!(keep.is_file(), "目录内的用户文件不应被误删");
    project
        .update(cx, |project, cx| project.remove_empty_dir(&dir_b, cx))
        .expect("不存在路径应静默成功");
    assert!(
        project
            .update(cx, |project, cx| project.remove_empty_dir(&root, cx))
            .is_err(),
        "不能删除项目根目录"
    );
}

#[gpui::test]
fn moving_file_across_directories_keeps_open_buffer_indexed_by_new_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let old_path = directory.path().join("old.txt");
    let new_path = directory.path().join("sub").join("new.txt");
    fs::create_dir(directory.path().join("sub")).expect("应创建子目录");
    fs::write(&old_path, "content").expect("应创建测试文件");

    let project = test_project(directory.path().to_path_buf(), cx);
    let original = project.update(cx, |project, cx| {
        project.open_buffer(&old_path, cx).expect("应打开测试文件")
    });
    project
        .update(cx, |project, cx| {
            project.move_path(&old_path, &new_path, false, cx)
        })
        .expect("应跨目录移动测试文件");
    let reopened = project.update(cx, |project, cx| {
        project
            .open_buffer(&new_path, cx)
            .expect("应从新路径打开文件")
    });

    assert_eq!(original, reopened);
    assert!(!old_path.exists());
    assert!(new_path.exists());
}

#[gpui::test]
fn moving_directory_into_itself_is_rejected(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let dir = directory.path().join("dir");
    fs::create_dir_all(dir.join("sub")).expect("应创建嵌套目录");
    fs::write(dir.join("file.txt"), "内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    let destination = dir.join("sub").join("x");
    assert!(
        project
            .update(cx, |project, cx| {
                project.move_path(&dir, &destination, false, cx)
            })
            .is_err(),
        "不应允许把目录移动到自身内部"
    );
    assert!(dir.is_dir(), "原目录应完好");
    assert!(dir.join("file.txt").is_file(), "原目录内文件应完好");
    assert!(!destination.exists(), "目标不应被创建");
}

#[gpui::test]
fn moving_file_overwrites_or_rejects_existing_destination(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source = directory.path().join("source.txt");
    let target = directory.path().join("target.txt");
    fs::write(&source, "源内容").expect("应创建源文件");
    fs::write(&target, "目标内容").expect("应创建目标文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    assert!(
        project
            .update(cx, |project, cx| {
                project.move_path(&source, &target, false, cx)
            })
            .is_err(),
        "无 overwrite 时冲突应被拒绝"
    );
    assert_eq!(
        fs::read_to_string(&target).expect("应读取目标文件"),
        "目标内容",
        "冲突被拒后目标内容不应变化"
    );

    project
        .update(cx, |project, cx| {
            project.move_path(&source, &target, true, cx)
        })
        .expect("overwrite 时应替换目标文件");
    assert_eq!(
        fs::read_to_string(&target).expect("应读取目标文件"),
        "源内容",
        "替换后目标内容应为源内容"
    );
    assert!(!source.exists(), "源文件应已移走");
}

#[gpui::test]
fn moving_directory_moves_nested_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source_dir = directory.path().join("src");
    let target_dir = directory.path().join("dest");
    fs::create_dir_all(source_dir.join("nested")).expect("应创建嵌套目录");
    fs::write(source_dir.join("nested").join("file.txt"), "内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    project
        .update(cx, |project, cx| {
            project.move_path(&source_dir, &target_dir, false, cx)
        })
        .expect("应移动目录");

    assert!(!source_dir.exists(), "旧目录不应再存在");
    assert_eq!(
        fs::read_to_string(target_dir.join("nested").join("file.txt")).expect("应读取迁移后的文件"),
        "内容"
    );
}

#[gpui::test]
fn moving_directory_with_overwrite_replaces_existing_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source_dir = directory.path().join("src");
    let target_dir = directory.path().join("dest");
    fs::create_dir_all(source_dir.join("nested")).expect("应创建源目录");
    fs::write(source_dir.join("nested").join("file.txt"), "新内容").expect("应创建测试文件");
    fs::create_dir_all(target_dir.join("old")).expect("应创建目标目录");
    fs::write(target_dir.join("old").join("legacy.txt"), "旧内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    project
        .update(cx, |project, cx| {
            project.move_path(&source_dir, &target_dir, true, cx)
        })
        .expect("overwrite 时应替换目标目录");

    assert!(!source_dir.exists(), "源目录应已移走");
    assert_eq!(
        fs::read_to_string(target_dir.join("nested").join("file.txt")).expect("应读取替换后的文件"),
        "新内容"
    );
    assert!(
        !target_dir.join("old").join("legacy.txt").exists(),
        "目标目录原有内容应被移除"
    );
}

#[gpui::test]
async fn copying_directory_recursively_replicates_contents(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source_dir = directory.path().join("src");
    fs::create_dir_all(source_dir.join("嵌套")).expect("应创建嵌套目录");
    fs::write(source_dir.join("顶层.md"), "顶层内容").expect("应创建测试文件");
    fs::write(source_dir.join("嵌套").join("中文文件.txt"), "嵌套内容").expect("应创建测试文件");
    let destination_dir = directory.path().join("copy");
    let project = test_project(directory.path().to_path_buf(), cx);

    let task = project
        .update(cx, |project, cx| {
            project.copy_path(&source_dir, &destination_dir, false, cx)
        })
        .expect("应复制目录");
    // 复制本体在后台线程执行，await 任务后新路径才存在。
    task.await.expect("复制任务应成功");

    assert_eq!(
        fs::read_to_string(destination_dir.join("顶层.md")).expect("应读取复制出的文件"),
        "顶层内容"
    );
    assert_eq!(
        fs::read_to_string(destination_dir.join("嵌套").join("中文文件.txt"))
            .expect("应读取复制出的文件"),
        "嵌套内容"
    );
    // 复制不改动源目录。
    assert!(source_dir.join("嵌套").join("中文文件.txt").is_file());
}

#[gpui::test]
fn copying_into_own_subtree_is_rejected(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source_dir = directory.path().join("src");
    fs::create_dir_all(&source_dir).expect("应创建源目录");
    fs::write(source_dir.join("file.txt"), "内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    let destination = source_dir.join("copy");
    assert!(
        project
            .update(cx, |project, cx| {
                project.copy_path(&source_dir, &destination, false, cx)
            })
            .is_err(),
        "不应允许把目录复制到自身内部"
    );
    assert!(!destination.exists(), "目标不应被创建");
}

#[gpui::test]
fn copying_without_overwrite_rejects_existing_destination(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source = directory.path().join("source.txt");
    let destination = directory.path().join("destination.txt");
    fs::write(&source, "源内容").expect("应创建源文件");
    fs::write(&destination, "目标内容").expect("应创建目标文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    assert!(
        project
            .update(cx, |project, cx| {
                project.copy_path(&source, &destination, false, cx)
            })
            .is_err(),
        "无 overwrite 时冲突应被拒绝"
    );
    assert_eq!(
        fs::read_to_string(&destination).expect("应读取目标文件"),
        "目标内容",
        "冲突被拒后目标内容不应变化"
    );
    assert!(source.is_file(), "源文件不应被删除");
}

#[gpui::test]
async fn copying_file_completes_in_background(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source = directory.path().join("source.txt");
    let destination = directory.path().join("destination.txt");
    fs::write(&source, "内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    let task = project
        .update(cx, |project, cx| {
            project.copy_path(&source, &destination, false, cx)
        })
        .expect("应复制文件");
    // 复制本体在后台线程执行，await 任务后新路径才存在。
    task.await.expect("复制任务应成功");

    assert_eq!(
        fs::read_to_string(&destination).expect("应读取复制出的文件"),
        "内容"
    );
    assert!(source.is_file(), "复制不删除源文件");
}

#[gpui::test]
async fn copying_external_directory_into_project(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let project_dir = tempfile::tempdir().expect("应创建项目目录");
    let external_dir = tempfile::tempdir().expect("应创建外部目录");
    let source = external_dir.path().join("源目录");
    fs::create_dir(&source).expect("应创建源目录");
    fs::write(source.join("内容.txt"), "外部内容").expect("应创建外部文件");
    let destination = project_dir.path().join("源目录");
    let project = test_project(project_dir.path().to_path_buf(), cx);

    assert!(
        project
            .update(cx, |project, cx| project.copy_path(
                &source,
                &destination,
                false,
                cx
            ))
            .is_err(),
        "项目内复制入口仍应要求项目内源路径"
    );
    let task = project
        .update(cx, |project, cx| {
            project.copy_external_path(&source, &destination, false, cx)
        })
        .expect("外部复制入口应接收项目外源路径");
    task.await.expect("应完成外部目录复制");

    assert_eq!(
        fs::read_to_string(destination.join("内容.txt")).expect("应读取导入文件"),
        "外部内容"
    );
    assert!(source.join("内容.txt").exists(), "导入不移动源目录");
}

#[gpui::test]
fn copying_external_path_rejects_target_outside_project(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let project_dir = tempfile::tempdir().expect("应创建项目目录");
    let external_dir = tempfile::tempdir().expect("应创建外部目录");
    let source = external_dir.path().join("source.txt");
    fs::write(&source, "内容").expect("应创建外部文件");
    let destination = external_dir.path().join("destination.txt");
    let project = test_project(project_dir.path().to_path_buf(), cx);

    assert!(
        project
            .update(cx, |project, cx| {
                project.copy_external_path(&source, &destination, false, cx)
            })
            .is_err(),
        "目标必须位于项目内"
    );
    assert!(!destination.exists());
}

#[gpui::test]
async fn copying_with_overwrite_replaces_existing_destination(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source = directory.path().join("source.txt");
    let destination = directory.path().join("destination.txt");
    fs::write(&source, "新内容").expect("应创建源文件");
    fs::write(&destination, "旧内容").expect("应创建目标文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    let task = project
        .update(cx, |project, cx| {
            project.copy_path(&source, &destination, true, cx)
        })
        .expect("overwrite 时应替换目标文件");
    task.await.expect("复制任务应成功");

    assert_eq!(
        fs::read_to_string(&destination).expect("应读取目标文件"),
        "新内容",
        "复制后目标内容应为源内容"
    );
    assert!(source.is_file(), "复制不删除源文件");
}

#[gpui::test]
fn moving_directory_into_own_ancestor_is_rejected_even_with_overwrite(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let ancestor = directory.path().join("dir");
    let source = ancestor.join("sub");
    fs::create_dir_all(&source).expect("应创建源目录");
    fs::write(source.join("file.txt"), "源内容").expect("应创建测试文件");
    fs::write(ancestor.join("keep.txt"), "原有内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    // 目标是源的祖先目录；若不拦截，覆盖路径的「先删目标」会把源一起递归删掉。
    let result = project.update(cx, |project, cx| {
        project.move_path(&source, &ancestor, true, cx)
    });
    assert!(result.is_err(), "不应允许把条目移动到自身的祖先目录");
    assert!(source.is_dir(), "源目录应完好");
    assert_eq!(
        fs::read_to_string(source.join("file.txt")).expect("应读取源目录内文件"),
        "源内容",
        "源目录内容不应被破坏"
    );
    assert_eq!(
        fs::read_to_string(ancestor.join("keep.txt")).expect("应读取祖先目录原有文件"),
        "原有内容",
        "祖先目录原有内容不应被破坏"
    );
}

#[gpui::test]
fn copying_directory_into_own_ancestor_is_rejected(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source = directory.path().join("src");
    fs::create_dir_all(&source).expect("应创建源目录");
    fs::write(source.join("file.txt"), "内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);

    // 目标是项目根（源的祖先）：即便允许覆盖也必须拒绝。
    let destination = directory.path().to_path_buf();
    let result = project.update(cx, |project, cx| {
        project.copy_path(&source, &destination, true, cx)
    });
    assert!(result.is_err(), "不应允许把条目复制到自身的祖先目录");
    assert!(source.join("file.txt").is_file(), "源目录内容应完好");
}

/// 复制失败的注入点选在同步入口（源不存在）：直接调内部函数验证失败路径。
/// （copy_path 后台任务的失败同样从 `copy_entry_overwrite` 起源，覆盖同一条失败链。）
#[test]
fn failed_copy_preserves_existing_destination_and_leaves_no_tmp() {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source = directory.path().join("missing.txt");
    let destination = directory.path().join("destination.txt");
    fs::write(&destination, "目标内容").expect("应创建目标文件");

    assert!(
        copy_entry_overwrite(&source, &destination).is_err(),
        "源不存在时复制应失败"
    );
    assert_eq!(
        fs::read_to_string(&destination).expect("应读取目标文件"),
        "目标内容",
        "复制失败不应破坏原目标"
    );
    assert!(
        !sibling_tmp_path(&destination).exists(),
        "失败后不应残留临时文件"
    );
}

#[test]
fn overwrite_copy_replaces_existing_file_and_directory() {
    // 文件覆盖文件：目标内容被替换，源不动。
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source_file = directory.path().join("source.txt");
    let dest_file = directory.path().join("destination.txt");
    fs::write(&source_file, "新内容").expect("应创建源文件");
    fs::write(&dest_file, "旧内容").expect("应创建目标文件");
    copy_entry_overwrite(&source_file, &dest_file).expect("应覆盖文件");
    assert_eq!(
        fs::read_to_string(&dest_file).expect("应读取目标文件"),
        "新内容"
    );

    // 目录覆盖目录：旧内容被移除，新内容入位。
    let source_dir = directory.path().join("source-dir");
    let dest_dir = directory.path().join("destination-dir");
    fs::create_dir_all(&source_dir).expect("应创建源目录");
    fs::write(source_dir.join("new.txt"), "新目录内容").expect("应创建测试文件");
    fs::create_dir_all(&dest_dir).expect("应创建目标目录");
    fs::write(dest_dir.join("old.txt"), "旧目录内容").expect("应创建测试文件");
    copy_entry_overwrite(&source_dir, &dest_dir).expect("应覆盖目录");
    assert_eq!(
        fs::read_to_string(dest_dir.join("new.txt")).expect("应读取替换后的文件"),
        "新目录内容"
    );
    assert!(!dest_dir.join("old.txt").exists(), "目标目录旧内容应被移除");
    assert!(source_dir.join("new.txt").is_file(), "源目录不应被删除");
}

#[cfg(unix)]
#[test]
fn copying_directory_with_ancestor_symlink_does_not_hang() {
    use super::super::fs_ops::copy_entry_recursive;

    // 链接指向自身祖先目录（链接环）：按链接本身复制，不跟随目标、不挂死。
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let source_dir = directory.path().join("dir");
    fs::create_dir_all(&source_dir).expect("应创建源目录");
    fs::write(source_dir.join("real.txt"), "内容").expect("应创建测试文件");
    std::os::unix::fs::symlink(directory.path(), source_dir.join("loop"))
        .expect("应创建指向祖先目录的符号链接");
    let destination = directory.path().join("copy");

    copy_entry_recursive(&source_dir, &destination).expect("应完成含链接环的复制");

    assert_eq!(
        fs::read_to_string(destination.join("real.txt")).expect("应读取复制出的文件"),
        "内容"
    );
    let link = destination.join("loop");
    assert!(
        link.symlink_metadata()
            .expect("应读取链接元信息")
            .file_type()
            .is_symlink(),
        "链接应按链接本身复制"
    );
    assert_eq!(
        fs::read_link(&link).expect("应读取链接目标"),
        directory.path().to_path_buf(),
        "链接目标应保持原样"
    );
}

#[gpui::test]
fn rename_updates_source_document_without_a_workspace(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let old = root.join("old.rs");
    let new = root.join("new.py");
    fs::write(&old, "hello\n").unwrap();
    let project = test_project(root, cx);
    let source = project
        .update(cx, |project, cx| project.open_buffer(&old, cx))
        .unwrap();
    let version = source.read_with(cx, |buffer, _| buffer.version());
    project
        .update(cx, |project, cx| project.rename_path(&old, &new, cx))
        .unwrap();
    source.read_with(cx, |buffer, _| {
        assert_eq!(buffer.file_path(), Some(new));
        assert_eq!(buffer.version(), version);
        assert!(!buffer.is_dirty());
        assert_eq!(buffer.language_name(), Some("Python"));
    });
}

#[gpui::test]
async fn pending_file_load_follows_a_project_rename(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let old = root.join("old.txt");
    let new = root.join("new.txt");
    fs::write(&old, "hello\n").unwrap();
    let project = test_project(root, cx);
    let loaded = project.update(cx, |project, cx| project.open_buffer_async(old.clone(), cx));
    project
        .update(cx, |project, cx| project.rename_path(&old, &new, cx))
        .unwrap();
    let source = loaded.await.unwrap();
    assert_eq!(
        source.read_with(cx, |buffer, _| buffer.file_path()),
        Some(new.clone())
    );
    let reopened = project
        .update(cx, |project, cx| project.open_buffer(&new, cx))
        .unwrap();
    assert_eq!(source, reopened);
}

#[gpui::test]
fn moving_over_a_living_target_rejects_before_touching_disk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let from = root.join("source.txt");
    let to = root.join("target.txt");
    fs::write(&from, "source").unwrap();
    fs::write(&to, "target").unwrap();
    let project = test_project(root, cx);
    let target = project
        .update(cx, |project, cx| project.open_buffer(&to, cx))
        .unwrap();
    assert!(
        project
            .update(cx, |project, cx| project.move_path(&from, &to, true, cx))
            .is_err()
    );
    assert_eq!(fs::read_to_string(&from).unwrap(), "source");
    assert_eq!(fs::read_to_string(&to).unwrap(), "target");
    assert_eq!(
        target.read_with(cx, |buffer, _| buffer.file_path()),
        Some(to)
    );
}

#[gpui::test]
fn mixed_directory_rename_preserves_documents_and_replaces_both_indexes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let old = root.join("old");
    let new = root.join("new");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("note.txt"), "原文\n").unwrap();
    fs::write(
        old.join("image.svg"),
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#,
    )
    .unwrap();
    let project = test_project(root, cx);
    let text = project
        .update(cx, |project, cx| {
            project.open_buffer(&old.join("note.txt"), cx)
        })
        .unwrap();
    let image = project
        .update(cx, |project, cx| {
            project.open_image(&old.join("image.svg"), cx)
        })
        .unwrap();
    text.update(cx, |text, cx| {
        text.edit(
            [Edit::insert(ByteOffset::ZERO, "未保存\n").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
    })
    .unwrap();
    let version = text.read_with(cx, |text, _| text.text_snapshot().version());
    project
        .update(cx, |project, cx| project.rename_path(&old, &new, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        project
            .update(cx, |project, cx| project
                .open_buffer(&new.join("note.txt"), cx))
            .unwrap(),
        text
    );
    assert_eq!(
        project
            .update(cx, |project, cx| project
                .open_image(&new.join("image.svg"), cx))
            .unwrap(),
        image
    );
    text.read_with(cx, |text, _| {
        assert_eq!(text.text_snapshot().version(), version);
        assert!(text.is_dirty());
        assert_eq!(text.file_path(), Some(new.join("note.txt")));
    });
    image.read_with(cx, |image, _| {
        assert_eq!(image.path(), new.join("image.svg"));
        assert!(image.image().is_some());
    });
    project.read_with(cx, |project, _| {
        assert!(project.buffer_store.buffers_under_path(&old).is_empty());
        assert!(project.image_store.images_under_path(&old).is_empty());
    });
}

#[gpui::test]
fn moving_over_a_living_image_rejects_before_touching_disk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let from = root.join("source.svg");
    let to = root.join("target.svg");
    let original = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    fs::write(&from, original).unwrap();
    fs::write(&to, original).unwrap();
    let project = test_project(root, cx);
    let target = project
        .update(cx, |project, cx| project.open_image(&to, cx))
        .unwrap();
    assert!(
        project
            .update(cx, |project, cx| project.move_path(&from, &to, true, cx))
            .is_err()
    );
    assert_eq!(fs::read(&from).unwrap(), original);
    assert_eq!(fs::read(&to).unwrap(), original);
    assert_eq!(
        target.read_with(cx, |image, _| image.path().to_path_buf()),
        to
    );
}
