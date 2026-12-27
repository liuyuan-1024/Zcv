use super::*;
use crate::test_support::test_project;
use gpui::TestAppContext;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

fn setup(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    PathBuf,
    Entity<Project>,
    Entity<LanguageBuffer>,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    let path = root.join("a.rs");
    fs::write(&path, "first\nsecond\nthird").unwrap();
    let p = test_project(root, cx);
    let b = p.update(cx, |p, cx| p.open_buffer(&path, cx).unwrap());
    (dir, path, p, b)
}
fn range(a: usize, b: usize) -> TextRange {
    TextRange::new(ByteOffset::new(a), ByteOffset::new(b)).unwrap()
}
#[gpui::test]
fn lifecycle_and_move(cx: &mut TestAppContext) {
    let (_dir, path, p, _b) = setup(cx);
    let file = path.with_file_name(".zcv").join("annotations.json");
    assert!(!file.parent().unwrap().exists());
    let (first, second) = p.update(cx, |p, cx| {
        let second = p
            .create_annotation(&path, range(6, 12), "后".into(), cx)
            .unwrap();
        let first = p
            .create_annotation(&path, range(0, 5), "前".into(), cx)
            .unwrap();
        assert!(p.update_annotation_body(&path, &first, "更改".into(), cx));
        assert!(p.set_annotation_status(&path, &first, AnnotationStatus::Note, cx));
        (first, second)
    });
    let items = parse(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(items[0].body, "更改");
    assert_eq!(items[0].status, AnnotationStatus::Note);
    assert_eq!(items[1].status, AnnotationStatus::Pending);
    let new = path.with_file_name("b.rs");
    p.update(cx, |p, cx| p.rename_path(&path, &new, cx).unwrap());
    assert_eq!(parse(&fs::read(&file).unwrap()).unwrap()[0].file, "b.rs");
    p.update(cx, |p, cx| {
        assert!(p.delete_annotation(&new, &first, cx));
        assert!(p.delete_annotation(&new, &second, cx));
    });
    assert!(!file.parent().unwrap().exists());
}
#[gpui::test]
fn external_reload_preserves_last_valid_state(cx: &mut TestAppContext) {
    let (_dir, path, p, _b) = setup(cx);
    let file = path.with_file_name(".zcv").join("annotations.json");
    fs::create_dir(file.parent().unwrap()).unwrap();
    let reload = |cx: &mut TestAppContext| {
        p.update(cx, |p, cx| {
            p.process_fs_events(
                vec![
                    PathEvent::new(file.clone(), Some(zcv_fs_watch::PathEventKind::Changed))
                        .unwrap(),
                ],
                cx,
            )
        })
    };
    fs::write(
        &file,
        r#"{"version":1,"annotations":[{"file":"a.rs","body":"说明","anchor":{"start_line":2}}]}"#,
    )
    .unwrap();
    reload(cx);
    fs::write(&file, "{").unwrap();
    reload(cx);
    p.update(cx, |p, cx| {
        let id = {
            let a = p.annotations_for_path(&path).next().unwrap();
            assert!(a.author.is_none());
            assert_eq!(a.status, AnnotationStatus::Note);
            assert_eq!(a.anchor.quote.as_deref(), Some("second"));
            a.id.clone()
        };
        assert!(!p.delete_annotation(&path, &id, cx));
    });
    assert_eq!(fs::read_to_string(file).unwrap(), "{");
}
#[gpui::test]
fn follow_review_accept_and_reopen(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    let id = p.update(cx, |p, cx| {
        p.create_annotation(&path, range(6, 12), "检查".into(), cx)
            .unwrap()
    });
    let insert = |pos, cx: &mut TestAppContext| {
        b.update(cx, |b, cx| {
            b.edit(
                [Edit::insert(ByteOffset::new(pos), "X").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap()
        })
    };
    insert(6, cx);
    p.update(cx, |p, cx| {
        let a = p.annotations_for_path(&path).next().unwrap();
        assert_eq!(
            a.range(b.entity_id(), &b.read(cx).text_snapshot()),
            Some(range(7, 13))
        );
        assert_eq!(a.attachment, Attachment::Attached);
    });
    insert(8, cx);
    p.update(cx, |p, cx| {
        assert_eq!(
            p.annotations_for_path(&path).next().unwrap().attachment,
            Attachment::NeedsReview
        );
        assert!(p.accept_updated_code(&path, &id, cx));
    });
    for (text, state) in [
        ("extra\nfirst\nsXecond\nthird", Attachment::Attached),
        ("lost", Attachment::Detached),
    ] {
        fs::write(&path, text).unwrap();
        let project = test_project(path.parent().unwrap().to_owned(), cx);
        project.update(cx, |p, cx| {
            let b = p.open_buffer(&path, cx).unwrap();
            let a = p.annotations_for_path(&path).next().unwrap();
            assert_eq!(a.attachment, state);
            assert_eq!(a.anchor.quote.as_deref(), Some("sXecond"));
            if state == Attachment::Attached {
                assert_eq!(
                    a.range(b.entity_id(), &b.read(cx).text_snapshot()),
                    Some(range(12, 19))
                );
            }
        });
    }
}

#[gpui::test]
fn roots_are_independent_and_deletion_detaches(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    let second = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(second.path())
        .unwrap()
        .into_path_buf();
    let other = root.join("a.rs");
    fs::write(&other, "other").unwrap();
    let _other_buffer = p.update(cx, |p, cx| {
        p.add_worktree(root.clone(), cx).unwrap();
        p.open_buffer(&other, cx).unwrap()
    });
    p.update(cx, |p, cx| {
        p.create_annotation(&path, range(0, 5), "一".into(), cx)
            .unwrap();
        p.create_annotation(&other, range(0, 5), "二".into(), cx)
            .unwrap();
    });
    b.update(cx, |b, cx| {
        b.edit(
            [Edit::delete(range(0, 5))],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap()
    });
    p.update(cx, |p, _| {
        let a = p.annotations_for_path(&path).next().unwrap();
        assert_eq!(a.attachment, Attachment::Detached);
        assert_eq!(a.anchor.quote.as_deref(), Some("first"));
        assert_eq!(
            p.annotations_for_path(&other).next().unwrap().attachment,
            Attachment::Attached
        );
        assert_eq!(
            parse(&fs::read(root.join(FILE)).unwrap()).unwrap()[0].body,
            "二"
        );
    });
}
#[gpui::test]
fn ambiguous_quote_and_invalid_startup_file(cx: &mut TestAppContext) {
    let (_dir, path, _p, _b) = setup(cx);
    let root = path.parent().unwrap();
    fs::create_dir(root.join(".zcv")).unwrap();
    let file = root.join(FILE);
    fs::write(&file, "{").unwrap();
    let p = test_project(root.to_owned(), cx);
    p.update(cx, |p, _| {
        assert_eq!(p.take_annotation_startup_errors().len(), 1)
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), "{");
    fs::write(&file,r#"{"version":1,"annotations":[{"file":"a.rs","body":"核对","anchor":{"start_line":7,"quote":"x"}}]}"#).unwrap();
    fs::write(&path, "x\na\nx").unwrap();
    let p = test_project(root.to_owned(), cx);
    p.update(cx, |p, cx| {
        let _b = p.open_buffer(&path, cx).unwrap();
        assert_eq!(
            p.annotations_for_path(&path).next().unwrap().attachment,
            Attachment::Detached
        );
    });
}

#[gpui::test]
fn replacing_target_requires_review_and_keeps_original(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    p.update(cx, |p, cx| {
        p.create_annotation(&path, range(6, 12), "检查替换".into(), cx)
            .unwrap()
    });
    b.update(cx, |b, cx| {
        b.edit(
            [Edit::replace(range(6, 12), "new")],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap()
    });
    p.update(cx, |p, cx| {
        let a = p.annotations_for_path(&path).next().unwrap();
        assert_eq!(a.attachment, Attachment::NeedsReview);
        assert_eq!(a.anchor.quote.as_deref(), Some("second"));
        assert_eq!(
            a.range(b.entity_id(), &b.read(cx).text_snapshot()),
            Some(range(6, 9))
        );
    });
}

#[gpui::test]
fn two_lines_of_context_disambiguate_moved_code(cx: &mut TestAppContext) {
    let (_dir, path, p, _b) = setup(cx);
    let root = path.parent().unwrap();
    fs::create_dir(root.join(".zcv")).unwrap();
    fs::write(root.join(FILE),r#"{"version":1,"annotations":[{"file":"a.rs","body":"核对","anchor":{"start_line":50,"quote":"x","before":"second\ncommon"}}]}"#).unwrap();
    fs::write(&path, "first\ncommon\nx\nsecond\ncommon\nx").unwrap();
    drop(p);
    let p = test_project(root.to_owned(), cx);
    p.update(cx, |p, cx| {
        let _b = p.open_buffer(&path, cx).unwrap();
        let a = p.annotations_for_path(&path).next().unwrap();
        assert_eq!(a.attachment, Attachment::Attached);
        assert_eq!(a.anchor.start_line, 6);
    });
}

#[gpui::test]
fn create_annotation_uses_git_user_name(cx: &mut TestAppContext) {
    let (_dir, path, p, _b) = setup(cx);
    let root = path.parent().unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Zcv Reviewer"][..],
    ] {
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .expect("git 命令应可执行");
        assert!(status.success(), "git {:?} 失败", args);
    }
    p.update(cx, |p, cx| {
        p.create_annotation(&path, range(0, 5), "核对".into(), cx)
            .unwrap();
        let a = p.annotations_for_path(&path).next().unwrap();
        assert_eq!(a.author.as_deref(), Some("Zcv Reviewer"));
    });
}
