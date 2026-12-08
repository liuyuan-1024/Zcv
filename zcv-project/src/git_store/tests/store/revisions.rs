use std::{fs, slice};

use gpui::{AppContext, TestAppContext};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput};
use zcv_git::RealGitRepository;
use zcv_language::{FileDiskState, FileHandle};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

#[gpui::test]
fn load_revision_text_returns_head_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 修改工作区文件，HEAD 内容应仍是初始版本。
    fs::write(root.join("tracked.txt"), "已修改\n").expect("应修改文件");
    let path = root.join("tracked.txt");
    // 前台任务由测试调度器驱动（block 只跑后台任务，无法推进）。
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Head, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    // 加载结果已由 GitStore 自行回填缓存。
    let text = cx.read_entity(&git_store, |store, cx| {
        store.revision_text(GitRevision::Head, &path, cx)
    });
    assert_eq!(text.as_deref(), Some("第一行\n第二行\n"));
}

#[gpui::test]
fn load_revision_text_returns_index_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let unchanged_path = root.join("unchanged.txt");
    fs::write(&unchanged_path, "未变更内容\n").expect("应写入未变更文件");
    run_git(&root, &["add", "unchanged.txt"]);
    run_git(&root, &["commit", "-q", "-m", "add unchanged"]);
    fs::write(root.join("tracked.txt"), "已暂存内容\n").expect("应写入暂存版本");
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "工作区内容\n").expect("应写入工作区版本");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let path = root.join("tracked.txt");
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &unchanged_path, cx)
    })
    .detach();
    cx.run_until_parked();

    let text = cx.read_entity(&git_store, |store, cx| {
        store.revision_text(GitRevision::Index, &path, cx)
    });
    assert_eq!(text.as_deref(), Some("已暂存内容\n"));

    // 状态类型与增删行统计保持不变时，index 内容变化仍必须被就地重读。
    fs::write(&path, "第二版暂存\n").expect("应更新暂存版本");
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(&path, "第二版工作区\n").expect("应更新工作区版本");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| store.revision_text(
            GitRevision::Index,
            &path,
            cx
        ))
        .as_deref(),
        Some("第二版暂存\n"),
        "即使状态枚举与行数未变，刷新路径也必须就地重读 index 文本"
    );
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| store.revision_text(
            GitRevision::Index,
            &unchanged_path,
            cx
        ))
        .as_deref(),
        Some("未变更内容\n"),
        "单路径刷新不应使其他文件的 index 文本失效"
    );

    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    let text = cx.read_entity(&git_store, |store, cx| {
        store.revision_text(GitRevision::Index, &path, cx)
    });
    assert_eq!(text.as_deref(), Some("第二版暂存\n"));
}

#[gpui::test]
fn revision_refresh_covers_git_metadata_and_same_status_rescan(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, "第一行\n暂存甲\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    let initial_status = store.read_with(cx, |store, _| store.status_for_path(&path).cloned());
    let document = store.read_with(cx, |store, _| {
        store.revision_document(GitRevision::Index, &path).unwrap()
    });

    for (text, metadata_event) in [("第一行\n暂存乙\n", true), ("第一行\n暂存丙\n", false)]
    {
        fs::write(&path, text).unwrap();
        run_git(&root, &["add", "tracked.txt"]);
        store.update(cx, |store, cx| {
            if metadata_event {
                store.refresh_statuses_for_paths(&[root.join(".git/index")], cx);
            } else {
                store.schedule_scan(cx);
            }
        });
        cx.run_until_parked();
        store.read_with(cx, |store, cx| {
            assert_eq!(
                store.status_for_path(&path),
                initial_status.as_ref(),
                "用例必须保持状态和行数不变"
            );
            assert_eq!(
                store
                    .revision_text(GitRevision::Index, &path, cx)
                    .as_deref(),
                Some(text),
                "修订刷新不能依赖状态枚举或行数变化"
            );
            assert_eq!(
                store
                    .revision_document(GitRevision::Index, &path)
                    .unwrap()
                    .entity_id(),
                document.entity_id()
            );
        });
    }
}

#[gpui::test]
fn refreshing_one_revision_path_does_not_discard_another_initial_load(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let other = root.join("other.txt");
    fs::write(&other, "另一文件\n").unwrap();
    run_git(&root, &["add", "other.txt"]);
    let store = cx.new(|cx| GitStore::new(vec![root], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &other, cx)
        })
        .detach();
    store.update(cx, |store, cx| {
        store.refresh_revision_documents(GitRevision::Index, &[absolute(path)], cx);
    });
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert!(
            store.revision_document_loaded(GitRevision::Index, &other),
            "无关文件刷新不能让首次加载永久丢失"
        );
        assert_eq!(
            store
                .revision_text(GitRevision::Index, &other, cx)
                .as_deref(),
            Some("另一文件\n")
        );
    });
}

#[gpui::test]
fn superseded_initial_revision_load_waits_for_the_current_read(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let load = store.update(cx, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    });
    fs::write(&path, "最新暂存\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_revision_documents(GitRevision::Index, &[absolute(path)], cx)
    });
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = completed.clone();
    cx.spawn(async move |cx| {
        let document = load
            .await
            .expect("修订读取应成功")
            .expect("首次加载被刷新取代时仍须等待当前文档就绪");
        cx.update(|cx| {
            assert_eq!(
                snapshot_text(&document.read(cx).text_snapshot()),
                "最新暂存\n"
            )
        });
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
    })
    .detach();
    cx.run_until_parked();
    assert!(completed.load(std::sync::atomic::Ordering::SeqCst));
}

#[gpui::test]
fn failed_revision_read_preserves_cached_text_and_does_not_cache_missing(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    let original = store.read_with(cx, |store, cx| {
        store.revision_text(GitRevision::Index, &path, cx)
    });
    fs::rename(root.join(".git"), root.join("unavailable-git")).unwrap();
    for revision in [GitRevision::Index, GitRevision::Head] {
        let load = store.update(cx, |store, cx| {
            store.load_revision_document(revision, &path, cx)
        });
        cx.spawn(async move |_| {
            assert!(load.await.is_err(), "Git 读取错误必须与修订缺失明确区分");
        })
        .detach();
    }
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert_eq!(
            store.revision_text(GitRevision::Index, &path, cx),
            original,
            "读取失败保留上一批已确认文本"
        );
        assert!(
            !store.revision_document_loaded(GitRevision::Head, &path),
            "首次读取失败不能永久缓存为修订缺失"
        );
    });
    fs::rename(root.join("unavailable-git"), root.join(".git")).unwrap();
    for revision in [GitRevision::Index, GitRevision::Head] {
        store
            .update(cx, |store, cx| {
                store.load_revision_document(revision, &path, cx)
            })
            .detach();
    }
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert_eq!(
            store.revision_text(GitRevision::Head, &path, cx),
            original,
            "下一次显式读取应能恢复"
        );
    });
}

#[gpui::test]
fn revision_diff_source_survives_missing_and_present_transitions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    let source = store.update(cx, |store, cx| {
        store
            .revision_diff_document(GitRevision::Index, &path, cx)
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
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
        });
        cx.run_until_parked();
        store.update(cx, |store, cx| {
            assert_eq!(
                store
                    .revision_text(GitRevision::Index, &path, cx)
                    .as_deref(),
                text
            );
            assert_eq!(
                store
                    .revision_diff_document(GitRevision::Index, &path, cx)
                    .unwrap()
                    .entity_id(),
                source.entity_id(),
                "缺失状态变化必须复用已被组合文档引用的源"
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
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, b"binary\0content").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    store.update(cx, |store, cx| {
        assert!(store.revision_document_loaded(GitRevision::Index, &path));
        assert_eq!(
            store.revision_unsupported_reason(GitRevision::Index, &path),
            Some(UnsupportedTextReason::Binary)
        );
        assert!(store.revision_text(GitRevision::Index, &path, cx).is_none());
        assert!(
            store
                .revision_diff_document(GitRevision::Index, &path, cx)
                .is_none()
        );
    });

    fs::write(&path, "文本修订\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert!(
            store
                .revision_unsupported_reason(GitRevision::Index, &path)
                .is_none()
        );
        assert_eq!(
            store
                .revision_text(GitRevision::Index, &path, cx)
                .as_deref(),
            Some("文本修订\n")
        );
    });
}

/// 同一 (working, base, index) 的 diff 实体在 GitStore 中按路径共享，缓存失效后才重建。
#[gpui::test]
fn file_diff_is_shared_by_working_base_and_index(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").expect("应修改工作区文件");
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let path = normalize_for_comparison(&root.join("tracked.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    for revision in [GitRevision::Head, GitRevision::Index] {
        cx.update_entity(&git_store, |store, cx| {
            store.load_revision_document(revision, &path, cx)
        })
        .detach();
    }
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text("第一行\n已修改\n".to_owned(), BufferConfig::default())
            .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let spec = |store: &GitStore, cx: &gpui::App| BufferDiffInput {
        working: working.clone(),
        path: native_path.clone(),
        base_text: store
            .revision_text(GitRevision::Head, &path, cx)
            .map(Arc::from),
        index_text: store
            .revision_text(GitRevision::Index, &path, cx)
            .map(Arc::from),
        language_registry: store.language_registry(),
        key: 0,
        operations: None,
    };
    let first = git_store.update(cx, |store, cx| {
        let input = spec(store, cx);
        store.file_diff(&input, GitRevision::Head, cx)
    });
    let second = git_store.update(cx, |store, cx| {
        let input = spec(store, cx);
        store.file_diff(&input, GitRevision::Head, cx)
    });
    assert_eq!(
        first.entity_id(),
        second.entity_id(),
        "同一 (working, base, index) 应复用同一 diff 实体"
    );

    // index 文本变化：必须在同一实体上增量安装，而不是丢弃缓存另建实体。
    run_git(&root, &["add", "tracked.txt"]);
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&native_path), cx)
    });
    cx.run_until_parked();
    let third = git_store.update(cx, |store, cx| {
        let input = spec(store, cx);
        store.file_diff(&input, GitRevision::Head, cx)
    });
    assert_eq!(
        first.entity_id(),
        third.entity_id(),
        "修订文本变化必须复用同一 diff 实体"
    );
    assert!(
        first.read_with(cx, |diff, cx| {
            diff.is_current_version_calculated(cx)
                && diff.snapshot().hunk_count() > 0
                && diff
                    .snapshot()
                    .hunks()
                    .all(|hunk| hunk.staging == zcv_buffer_diff::DiffHunkStaging::Staged)
        }),
        "index 参照文本更新后应就地在原实体上推进 hunk 暂存状态"
    );
}

/// 变更块操作：界面线程从 diff 快照生成确定编辑并立即写入 optimistic pending，后台只应用该编辑写入 index。
#[gpui::test]
fn diff_operations_stage_hunk_suppresses_source_and_marks_uncommitted_diff_pending(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").expect("应修改工作区文件");
    // 无关文件用于验证：暂存一个路径不得让其他路径的 index 文本整体失效。
    fs::write(root.join("other.txt"), "无关文件\n").expect("应写入无关文件");
    run_git(&root, &["add", "other.txt"]);
    run_git(&root, &["commit", "-q", "-m", "add other"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let path = normalize_for_comparison(&root.join("tracked.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    let other_path =
        normalize_for_comparison(&root.join("other.txt")).expect("测试路径必须可归一化");
    for revision in [GitRevision::Head, GitRevision::Index] {
        cx.update_entity(&git_store, |store, cx| {
            store.load_revision_document(revision, &path, cx)
        })
        .detach();
    }
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &other_path, cx)
    })
    .detach();
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text("第一行\n已修改\n".to_owned(), BufferConfig::default())
            .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let uncommitted = git_store.update(cx, |store, cx| {
        store.open_uncommitted_diff(working.clone(), cx)
    });
    cx.run_until_parked();
    let uncommitted_diff = uncommitted.now_or_never().unwrap().unwrap().unwrap();
    let diff = git_store.update(cx, |store, cx| {
        let language_registry = store.language_registry();
        store.file_diff(
            &BufferDiffInput {
                working: working.clone(),
                path: native_path.clone(),
                base_text: store
                    .revision_text(GitRevision::Index, &path, cx)
                    .map(Arc::from),
                index_text: store
                    .revision_text(GitRevision::Index, &path, cx)
                    .map(Arc::from),
                language_registry,
                key: 1,
                operations: Some(store.diff_operations(GitRevision::Index)),
            },
            GitRevision::Index,
            cx,
        )
    });
    cx.run_until_parked();

    let range = diff.read_with(cx, |diff, _| {
        let hunk = diff.snapshot().hunks().next().expect("必须有一个 hunk");
        assert_eq!(diff.snapshot().hunk_count(), 1);
        hunk.buffer_range.clone()
    });

    // 操作所在的未暂存 diff 立即隐藏该 hunk；完整 HEAD→working diff 显示暂存中状态。
    cx.update(|cx| {
        let operations = diff.read(cx).operations().expect("应有操作实现");
        operations.stage(diff.clone(), vec![range], cx);
    });
    diff.read_with(cx, |diff, cx| {
        let working = diff.working().read(cx).text_snapshot();
        let hunks = diff.snapshot().visible_hunks(&working);
        assert!(hunks.is_empty(), "暂存期间操作视图必须立即隐藏 hunk");
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
    });
    uncommitted_diff.read_with(cx, |diff, cx| {
        let working = diff.working().read(cx).text_snapshot();
        let hunks = diff.snapshot().visible_hunks(&working);
        assert_eq!(hunks.len(), 1, "完整差异应继续显示工作区 hunk");
        assert_eq!(
            hunks[0].staging,
            zcv_buffer_diff::DiffHunkStaging::StagingPending
        );
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
    });
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| {
            store.revision_text(GitRevision::Index, &path, cx)
        })
        .as_deref(),
        Some("第一行\n第二行\n"),
        "暂存结果只在权威扫描确认后前进，不提前改写 index 文本"
    );

    cx.run_until_parked();
    // 权威扫描就地重读 index 文本；写入结果不提前，也不靠丢弃文档来触发重载。
    diff.read_with(cx, |diff, _| {
        assert!(diff.snapshot().pending_hunks().is_empty());
        assert!(diff.snapshot().hunks().next().is_none());
    });
    uncommitted_diff.read_with(cx, |diff, cx| {
        let working = diff.working().read(cx).text_snapshot();
        assert!(diff.snapshot().pending_hunks().is_empty());
        assert_eq!(
            diff.snapshot().visible_hunks(&working)[0].staging,
            zcv_buffer_diff::DiffHunkStaging::Staged
        );
    });
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| store.revision_text(
            GitRevision::Index,
            &path,
            cx
        ))
        .as_deref(),
        Some("第一行\n已修改\n"),
        "权威扫描必须就地刷新 index 文本"
    );
    let repository = RealGitRepository::open(&root.join(".git")).expect("应打开工作仓库");
    let index = repository
        .load_revisions(&[":tracked.txt"])
        .expect("应读取 index")
        .pop()
        .flatten()
        .expect("index 应包含文件");
    assert_eq!(
        String::from_utf8(index).expect("index 应为 UTF-8"),
        "第一行\n已修改\n",
        "后台必须应用确定的编辑结果"
    );
    assert!(
        cx.read_entity(&git_store, |store, _| store
            .revision_document_loaded(GitRevision::Index, &other_path)),
        "未变化路径的 index 文本不得因另一路径暂存而被整体失效"
    );
}

/// 工作区版本在 diff 快照之后前进时，操作锚点必须在当前快照上重新解析，
/// 而不是因版本不相等丢弃并提示用户刷新。
#[gpui::test]
fn staging_resolves_hunk_anchors_on_the_current_working_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").expect("应修改工作区文件");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let path = normalize_for_comparison(&root.join("tracked.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text("第一行\n已修改\n".to_owned(), BufferConfig::default())
            .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let operations = git_store.read_with(cx, |store, _| store.diff_operations(GitRevision::Index));
    let diff = cx.update(|cx| {
        cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    working: working.clone(),
                    path: native_path.clone(),
                    base_text: Some(Arc::from("第一行\n第二行\n")),
                    index_text: None,
                    language_registry: Arc::new(LanguageRegistry::new()),
                    key: 0,
                    operations: Some(operations),
                },
                cx,
            )
        })
    });
    cx.run_until_parked();
    let range = diff.read_with(cx, |diff, _| {
        let hunk = diff.snapshot().hunks().next().expect("必须有一个 hunk");
        assert_eq!(diff.snapshot().hunk_count(), 1);
        hunk.buffer_range.clone()
    });

    // 快照之后工作区版本前进：hunk 之后追加一行。
    working.update(cx, |working, cx| {
        working
            .replace_text("第一行\n已修改\n新增行\n".to_owned(), cx)
            .expect("应推进工作区文本版本");
    });
    let working_version = working.read_with(cx, |working, _| working.text_snapshot().version());
    assert_ne!(
        range.start.version(),
        working_version,
        "测试前提：操作锚点版本已落后于工作区"
    );
    cx.update(|cx| {
        let operations = diff.read(cx).operations().expect("应有操作实现");
        operations.stage(diff.clone(), vec![range], cx);
    });
    diff.read_with(cx, |diff, _| {
        assert_eq!(
            diff.snapshot().pending_hunks().len(),
            1,
            "锚点落后必须在当前快照重新解析，不得丢弃操作"
        );
    });
    cx.run_until_parked();
    let repository = RealGitRepository::open(&root.join(".git")).expect("应打开工作仓库");
    let index = repository
        .load_revisions(&[":tracked.txt"])
        .expect("应读取 index")
        .pop()
        .flatten()
        .expect("index 应包含文件");
    assert_eq!(
        String::from_utf8(index).expect("index 应为 UTF-8"),
        "第一行\n已修改\n",
        "落后锚点必须按当前快照生成编辑"
    );
}

/// 同文件连续暂存两个 hunk：不等待后台写入完成，编辑必须合并进同一乐观批次，
/// 而不是被在途互斥拒绝。
#[gpui::test]
fn staging_two_hunks_without_waiting_merges_pending_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("two.txt"), "a0\na1\na2\na3\na4\na5\n").expect("应写入初始文件");
    run_git(&root, &["add", "two.txt"]);
    run_git(&root, &["commit", "-q", "-m", "two"]);
    fs::write(root.join("two.txt"), "A0\na1\na2\na3\nA4\na5\n").expect("应修改两处");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let path = normalize_for_comparison(&root.join("two.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text(
            "A0\na1\na2\na3\nA4\na5\n".to_owned(),
            BufferConfig::default(),
        )
        .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let operations = git_store.read_with(cx, |store, _| store.diff_operations(GitRevision::Index));
    let diff = cx.update(|cx| {
        cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    working: working.clone(),
                    path: native_path.clone(),
                    base_text: Some(Arc::from("a0\na1\na2\na3\na4\na5\n")),
                    index_text: None,
                    language_registry: Arc::new(LanguageRegistry::new()),
                    key: 0,
                    operations: Some(operations),
                },
                cx,
            )
        })
    });
    cx.run_until_parked();
    let ranges = diff.read_with(cx, |diff, _| {
        let hunks = diff.snapshot().hunks().cloned().collect::<Vec<_>>();
        assert_eq!(hunks.len(), 2, "应有两个 hunk");
        hunks
            .iter()
            .map(|hunk| hunk.buffer_range.clone())
            .collect::<Vec<_>>()
    });

    // 两笔连续发起，不等待第一笔后台写入。
    cx.update(|cx| {
        let operations = diff.read(cx).operations().expect("应有操作实现");
        operations.stage(diff.clone(), vec![ranges[0].clone()], cx);
        operations.stage(diff.clone(), vec![ranges[1].clone()], cx);
    });
    diff.read_with(cx, |diff, _| {
        assert_eq!(
            diff.snapshot().pending_hunks().len(),
            2,
            "同文件两笔操作都必须写入 pending，不因在途而被拒绝"
        );
    });
    cx.run_until_parked();
    let repository = RealGitRepository::open(&root.join(".git")).expect("应打开工作仓库");
    let index = repository
        .load_revisions(&[":two.txt"])
        .expect("应读取 index")
        .pop()
        .flatten()
        .expect("index 应包含文件");
    assert_eq!(
        String::from_utf8(index).expect("index 应为 UTF-8"),
        "A0\na1\na2\na3\nA4\na5\n",
        "两笔编辑必须合并落盘"
    );
}
