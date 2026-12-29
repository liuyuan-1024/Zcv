use std::{
    fs, slice,
    sync::atomic::{AtomicBool, Ordering},
};

use gpui::{AppContext, Entity, TestAppContext};
use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkStaging};
use zcv_git::RealGitRepository;
use zcv_language::{FileDiskState, FileHandle};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

fn init_store(root: PathBuf, cx: &mut TestAppContext) -> Entity<GitStore> {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    scanned_store(vec![root], cx)
}

fn load_revisions(
    store: &Entity<GitStore>,
    revisions: &[GitRevision],
    path: &Path,
    cx: &mut TestAppContext,
) {
    for &rev in revisions {
        store
            .update(cx, |store, cx| store.load_revision_document(rev, path, cx))
            .detach();
    }
    cx.run_until_parked();
}

fn working_buffer(path: &Path, text: &str, cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
    let path = path.to_path_buf();
    let text = text.to_owned();
    cx.new(|cx| {
        let buffer = Buffer::from_text(text, BufferConfig::default()).unwrap();
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(path, FileDiskState::Historic)),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    })
}

fn read_index_text(root: &Path, spec: &str) -> String {
    let repo = RealGitRepository::open(&root.join(".git")).unwrap();
    let bytes = repo
        .load_revisions(&[spec])
        .unwrap()
        .pop()
        .flatten()
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

#[gpui::test]
fn load_revision_text_returns_head_and_index_and_refreshes_in_place(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let unchanged = root.join("unchanged.txt");
    fs::write(&unchanged, "未变更内容\n").unwrap();
    run_git(&root, &["add", "unchanged.txt"]);
    run_git(&root, &["commit", "-q", "-m", "add unchanged"]);

    let path = root.join("tracked.txt");
    fs::write(&path, "已暂存内容\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(&path, "工作区内容\n").unwrap();

    let store = init_store(root.clone(), cx);
    load_revisions(&store, &[GitRevision::Head, GitRevision::Index], &path, cx);
    load_revisions(&store, &[GitRevision::Index], &unchanged, cx);

    store.read_with(cx, |s, cx| {
        assert_eq!(
            s.revision_text(GitRevision::Head, &path, cx).as_deref(),
            Some("第一行\n第二行\n")
        );
        assert_eq!(
            s.revision_text(GitRevision::Index, &path, cx).as_deref(),
            Some("已暂存内容\n")
        );
    });

    // 状态类型与行数不变时，index 内容变化仍须就地重读，且不影响其他文件缓存。
    fs::write(&path, "第二版暂存\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(&path, "第二版工作区\n").unwrap();
    refresh_paths(&store, slice::from_ref(&path), cx);

    store.read_with(cx, |s, cx| {
        assert_eq!(
            s.revision_text(GitRevision::Index, &path, cx).as_deref(),
            Some("第二版暂存\n")
        );
        assert_eq!(
            s.revision_text(GitRevision::Index, &unchanged, cx)
                .as_deref(),
            Some("未变更内容\n")
        );
    });
    load_revisions(&store, &[GitRevision::Index], &path, cx);
    assert_eq!(
        store
            .read_with(cx, |s, cx| s.revision_text(GitRevision::Index, &path, cx))
            .as_deref(),
        Some("第二版暂存\n")
    );
}

#[gpui::test]
fn revision_refresh_covers_git_metadata_and_same_status_rescan(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, "第一行\n暂存甲\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    let store = init_store(root.clone(), cx);
    load_revisions(&store, &[GitRevision::Index], &path, cx);
    let initial_status = store.read_with(cx, |s, _| s.status_for_path(&path).cloned());
    let doc_id = store.read_with(cx, |s, _| {
        s.revision_document(GitRevision::Index, &path)
            .unwrap()
            .entity_id()
    });

    for (text, metadata_event) in [("第一行\n暂存乙\n", true), ("第一行\n暂存丙\n", false)]
    {
        fs::write(&path, text).unwrap();
        run_git(&root, &["add", "tracked.txt"]);
        store.update(cx, |s, cx| {
            if metadata_event {
                s.refresh_statuses_for_paths(&[root.join(".git/index")], cx);
            } else {
                s.schedule_scan(cx);
            }
        });
        cx.run_until_parked();
        store.read_with(cx, |s, cx| {
            assert_eq!(s.status_for_path(&path), initial_status.as_ref());
            assert_eq!(
                s.revision_text(GitRevision::Index, &path, cx).as_deref(),
                Some(text)
            );
            assert_eq!(
                s.revision_document(GitRevision::Index, &path)
                    .unwrap()
                    .entity_id(),
                doc_id
            );
        });
    }
}

#[gpui::test]
fn refreshing_one_revision_path_does_not_discard_another_initial_load(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let other = root.join("other.txt");
    fs::write(&other, "另一文件\n").unwrap();
    run_git(&root, &["add", "other.txt"]);
    let store = init_store(root, cx);
    load_revisions(&store, &[GitRevision::Index], &path, cx);

    store
        .update(cx, |s, cx| {
            s.load_revision_document(GitRevision::Index, &other, cx)
        })
        .detach();
    store.update(cx, |s, cx| {
        s.refresh_revision_documents(GitRevision::Index, &[absolute(path)], cx);
    });
    cx.run_until_parked();
    store.read_with(cx, |s, cx| {
        assert!(s.revision_document_loaded(GitRevision::Index, &other));
        assert_eq!(
            s.revision_text(GitRevision::Index, &other, cx).as_deref(),
            Some("另一文件\n")
        );
    });
}

#[gpui::test]
fn superseded_initial_revision_load_waits_for_the_current_read(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = init_store(root.clone(), cx);
    let load = store.update(cx, |s, cx| {
        s.load_revision_document(GitRevision::Index, &path, cx)
    });
    fs::write(&path, "最新暂存\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    store.update(cx, |s, cx| {
        s.refresh_revision_documents(GitRevision::Index, &[absolute(path)], cx)
    });

    let completed = Arc::new(AtomicBool::new(false));
    let observed = completed.clone();
    cx.spawn(async move |cx| {
        let doc = load.await.unwrap().unwrap();
        cx.update(|cx| assert_eq!(snapshot_text(&doc.read(cx).text_snapshot()), "最新暂存\n"));
        observed.store(true, Ordering::SeqCst);
    })
    .detach();
    cx.run_until_parked();
    assert!(completed.load(Ordering::SeqCst));
}

#[gpui::test]
fn failed_revision_read_preserves_cached_text_and_does_not_cache_missing(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = init_store(root.clone(), cx);
    load_revisions(&store, &[GitRevision::Index], &path, cx);
    let original = store.read_with(cx, |s, cx| s.revision_text(GitRevision::Index, &path, cx));

    fs::rename(root.join(".git"), root.join("unavailable-git")).unwrap();
    for rev in [GitRevision::Index, GitRevision::Head] {
        let load = store.update(cx, |s, cx| s.load_revision_document(rev, &path, cx));
        cx.spawn(async move |_| assert!(load.await.is_err()))
            .detach();
    }
    cx.run_until_parked();
    store.read_with(cx, |s, cx| {
        assert_eq!(s.revision_text(GitRevision::Index, &path, cx), original);
        assert!(!s.revision_document_loaded(GitRevision::Head, &path));
    });

    fs::rename(root.join("unavailable-git"), root.join(".git")).unwrap();
    load_revisions(&store, &[GitRevision::Index, GitRevision::Head], &path, cx);
    assert_eq!(
        store.read_with(cx, |s, cx| s.revision_text(GitRevision::Head, &path, cx)),
        original
    );
}

#[gpui::test]
fn revision_diff_source_survives_missing_and_present_transitions(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = init_store(root.clone(), cx);
    load_revisions(&store, &[GitRevision::Index], &path, cx);
    let source = store.update(cx, |s, cx| {
        s.revision_diff_document(GitRevision::Index, &path, cx)
            .unwrap()
    });

    for text in [None, Some("重新暂存\n")] {
        match text {
            None => run_git(&root, &["rm", "-q", "--cached", "tracked.txt"]),
            Some(text) => {
                fs::write(&path, text).unwrap();
                run_git(&root, &["add", "tracked.txt"]);
            }
        }
        refresh_paths(&store, slice::from_ref(&path), cx);
        store.update(cx, |s, cx| {
            assert_eq!(
                s.revision_text(GitRevision::Index, &path, cx).as_deref(),
                text
            );
            assert_eq!(
                s.revision_diff_document(GitRevision::Index, &path, cx)
                    .unwrap()
                    .entity_id(),
                source.entity_id()
            );
            assert_eq!(
                snapshot_text(&source.read(cx).text_snapshot()),
                text.unwrap_or_default()
            );
        });
    }
}

#[gpui::test]
fn binary_revision_is_not_installed_as_text_and_recovers_after_restage(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, b"binary\0content").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    let store = init_store(root.clone(), cx);
    load_revisions(&store, &[GitRevision::Index], &path, cx);

    store.update(cx, |s, cx| {
        assert!(s.revision_document_loaded(GitRevision::Index, &path));
        assert_eq!(
            s.revision_unsupported_reason(GitRevision::Index, &path),
            Some(UnsupportedTextReason::Binary)
        );
        assert!(s.revision_text(GitRevision::Index, &path, cx).is_none());
        assert!(
            s.revision_diff_document(GitRevision::Index, &path, cx)
                .is_none()
        );
    });

    fs::write(&path, "文本修订\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    refresh_paths(&store, slice::from_ref(&path), cx);
    store.read_with(cx, |s, cx| {
        assert!(
            s.revision_unsupported_reason(GitRevision::Index, &path)
                .is_none()
        );
        assert_eq!(
            s.revision_text(GitRevision::Index, &path, cx).as_deref(),
            Some("文本修订\n")
        );
    });
}

/// 同一 (working, base, index) 的 diff 实体按路径共享，index 变更时就地更新。
#[gpui::test]
fn file_diff_is_shared_by_working_base_and_index(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").unwrap();
    let store = init_store(root.clone(), cx);
    let path = normalize_for_comparison(&root.join("tracked.txt")).unwrap();
    let native_path = path.clone().into_path_buf();
    load_revisions(&store, &[GitRevision::Head, GitRevision::Index], &path, cx);
    let working = working_buffer(&native_path, "第一行\n已修改\n", cx);

    let open_diff = |cx: &mut TestAppContext| {
        store.update(cx, |s, cx| {
            let input = BufferDiffInput {
                working: working.clone(),
                path: native_path.clone(),
                base_text: s.revision_text(GitRevision::Head, &path, cx).map(Arc::from),
                index_text: s
                    .revision_text(GitRevision::Index, &path, cx)
                    .map(Arc::from),
                language_registry: s.language_registry(),
                key: 0,
                operations: None,
            };
            s.file_diff(&input, GitRevision::Head, cx)
        })
    };
    let first = open_diff(cx);
    assert_eq!(first.entity_id(), open_diff(cx).entity_id());

    run_git(&root, &["add", "tracked.txt"]);
    refresh_paths(&store, slice::from_ref(&native_path), cx);
    assert_eq!(first.entity_id(), open_diff(cx).entity_id());
    assert!(first.read_with(cx, |diff, cx| {
        diff.is_current_version_calculated(cx)
            && diff.snapshot().hunk_count() > 0
            && diff
                .snapshot()
                .hunks()
                .all(|h| h.staging == DiffHunkStaging::Staged)
    }));
}

/// 变更块暂存立即隐藏源视图 hunk 并标记完整 diff 为 StagingPending，后台写入完成后就地刷新 index。
#[gpui::test]
fn diff_operations_stage_hunk_suppresses_source_and_marks_uncommitted_diff_pending(
    cx: &mut TestAppContext,
) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").unwrap();
    fs::write(root.join("other.txt"), "无关文件\n").unwrap();
    run_git(&root, &["add", "other.txt"]);
    run_git(&root, &["commit", "-q", "-m", "add other"]);

    let store = init_store(root.clone(), cx);
    let path = normalize_for_comparison(&root.join("tracked.txt")).unwrap();
    let native_path = path.clone().into_path_buf();
    let other_path = normalize_for_comparison(&root.join("other.txt")).unwrap();
    load_revisions(&store, &[GitRevision::Head, GitRevision::Index], &path, cx);
    load_revisions(&store, &[GitRevision::Index], &other_path, cx);

    let working = working_buffer(&native_path, "第一行\n已修改\n", cx);
    let uncommitted = store.update(cx, |s, cx| s.open_uncommitted_diff(working.clone(), cx));
    cx.run_until_parked();
    let uncommitted_diff = uncommitted.now_or_never().unwrap().unwrap().unwrap();
    let diff = store.update(cx, |s, cx| {
        s.file_diff(
            &BufferDiffInput {
                working: working.clone(),
                path: native_path.clone(),
                base_text: s
                    .revision_text(GitRevision::Index, &path, cx)
                    .map(Arc::from),
                index_text: s
                    .revision_text(GitRevision::Index, &path, cx)
                    .map(Arc::from),
                language_registry: s.language_registry(),
                key: 1,
                operations: Some(s.diff_operations(GitRevision::Index)),
            },
            GitRevision::Index,
            cx,
        )
    });
    cx.run_until_parked();

    let range = diff.read_with(cx, |diff, _| {
        assert_eq!(diff.snapshot().hunk_count(), 1);
        diff.snapshot().hunks().next().unwrap().buffer_range.clone()
    });

    cx.update(|cx| {
        diff.read(cx)
            .operations()
            .unwrap()
            .stage(diff.clone(), vec![range], cx)
    });
    diff.read_with(cx, |diff, cx| {
        let w = diff.working().read(cx).text_snapshot();
        assert!(diff.snapshot().visible_hunks(&w).is_empty());
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
    });
    uncommitted_diff.read_with(cx, |diff, cx| {
        let w = diff.working().read(cx).text_snapshot();
        let hunks = diff.snapshot().visible_hunks(&w);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].staging, DiffHunkStaging::StagingPending);
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
    });
    // 权威扫描完成前不提前改写 index 文本。
    assert_eq!(
        store
            .read_with(cx, |s, cx| s.revision_text(GitRevision::Index, &path, cx))
            .as_deref(),
        Some("第一行\n第二行\n")
    );

    cx.run_until_parked();
    diff.read_with(cx, |diff, _| {
        assert!(diff.snapshot().pending_hunks().is_empty());
        assert!(diff.snapshot().hunks().next().is_none());
    });
    uncommitted_diff.read_with(cx, |diff, cx| {
        let w = diff.working().read(cx).text_snapshot();
        assert!(diff.snapshot().pending_hunks().is_empty());
        assert_eq!(
            diff.snapshot().visible_hunks(&w)[0].staging,
            DiffHunkStaging::Staged
        );
    });
    assert_eq!(
        store
            .read_with(cx, |s, cx| s.revision_text(GitRevision::Index, &path, cx))
            .as_deref(),
        Some("第一行\n已修改\n")
    );
    assert_eq!(read_index_text(&root, ":tracked.txt"), "第一行\n已修改\n");
    assert!(store.read_with(cx, |s, _| {
        s.revision_document_loaded(GitRevision::Index, &other_path)
    }));
}

/// 落后锚点在当前工作区快照重新解析，且连续暂存两笔 hunk 合并进同一乐观批次。
#[gpui::test]
fn staging_resolves_stale_anchors_and_merges_concurrent_hunks(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").unwrap();
    fs::write(root.join("two.txt"), "a0\na1\na2\na3\na4\na5\n").unwrap();
    run_git(&root, &["add", "two.txt"]);
    run_git(&root, &["commit", "-q", "-m", "two"]);
    fs::write(root.join("two.txt"), "A0\na1\na2\na3\nA4\na5\n").unwrap();

    let store = init_store(root.clone(), cx);
    let make_diff = |file: &str, base: &str, current: &str, cx: &mut TestAppContext| {
        let path = normalize_for_comparison(&root.join(file)).unwrap();
        let native_path = path.clone().into_path_buf();
        load_revisions(&store, &[GitRevision::Index], &path, cx);
        let working = working_buffer(&native_path, current, cx);
        let operations = store.read_with(cx, |s, _| s.diff_operations(GitRevision::Index));
        let diff = cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    working: working.clone(),
                    path: native_path,
                    base_text: Some(Arc::from(base)),
                    index_text: None,
                    language_registry: Arc::new(LanguageRegistry::new()),
                    key: 0,
                    operations: Some(operations),
                },
                cx,
            )
        });
        cx.run_until_parked();
        (working, diff)
    };

    // 1. 工作区版本前进后，落后锚点仍在当前快照重新解析并落盘。
    let (working, diff) = make_diff("tracked.txt", "第一行\n第二行\n", "第一行\n已修改\n", cx);
    let range = diff.read_with(cx, |d, _| {
        d.snapshot().hunks().next().unwrap().buffer_range.clone()
    });
    working.update(cx, |w, cx| {
        w.replace_text("第一行\n已修改\n新增行\n".to_owned(), cx)
            .unwrap()
    });
    assert_ne!(
        range.start.version(),
        working.read_with(cx, |w, _| w.text_snapshot().version())
    );
    cx.update(|cx| {
        diff.read(cx)
            .operations()
            .unwrap()
            .stage(diff.clone(), vec![range], cx)
    });
    assert_eq!(
        diff.read_with(cx, |d, _| d.snapshot().pending_hunks().len()),
        1
    );
    cx.run_until_parked();
    assert_eq!(read_index_text(&root, ":tracked.txt"), "第一行\n已修改\n");

    // 2. 同文件连续发起两笔暂存，不等待后台完成，全部写入 pending 并合并落盘。
    let (_working2, diff2) = make_diff(
        "two.txt",
        "a0\na1\na2\na3\na4\na5\n",
        "A0\na1\na2\na3\nA4\na5\n",
        cx,
    );
    let ranges: Vec<_> = diff2.read_with(cx, |d, _| {
        d.snapshot()
            .hunks()
            .map(|h| h.buffer_range.clone())
            .collect()
    });
    assert_eq!(ranges.len(), 2);
    cx.update(|cx| {
        let ops = diff2.read(cx).operations().unwrap();
        ops.stage(diff2.clone(), vec![ranges[0].clone()], cx);
        ops.stage(diff2.clone(), vec![ranges[1].clone()], cx);
    });
    assert_eq!(
        diff2.read_with(cx, |d, _| d.snapshot().pending_hunks().len()),
        2
    );
    cx.run_until_parked();
    assert_eq!(
        read_index_text(&root, ":two.txt"),
        "A0\na1\na2\na3\nA4\na5\n"
    );
}
