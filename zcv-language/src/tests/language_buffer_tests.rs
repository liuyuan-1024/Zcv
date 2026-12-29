use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{BorrowAppContext, Entity, Subscription, TestAppContext};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{BufferConfig, ByteOffset, Edit, TextEncoding, TextRange, TransactionMetadata};

use super::*;
use crate::{FileDiskState, FileHandle};

fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ))
}

fn test_buffer(text: &str) -> Buffer {
    Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建测试 Buffer")
}

fn new_language_buffer(
    cx: &mut TestAppContext,
    text: &str,
    path: Option<&str>,
) -> Entity<LanguageBuffer> {
    if !cx.update(|cx| cx.has_global::<SettingsStore>()) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    }
    let file = path.map(|p| FileHandle::new(PathBuf::from(p), FileDiskState::Historic));
    cx.new(|cx| LanguageBuffer::new(test_buffer(text), file, test_registry(), cx))
}

fn insert_text(
    buffer: &Entity<LanguageBuffer>,
    offset: usize,
    text: &str,
    cx: &mut TestAppContext,
) {
    buffer.update(cx, |buffer, cx| {
        buffer
            .edit(
                [Edit::insert(ByteOffset::new(offset), text).unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("测试编辑应成功");
    });
}

fn delete_range(buffer: &Entity<LanguageBuffer>, range: Range<usize>, cx: &mut TestAppContext) {
    buffer.update(cx, |buffer, cx| {
        buffer
            .edit(
                [Edit::delete(
                    TextRange::new(ByteOffset::new(range.start), ByteOffset::new(range.end))
                        .unwrap(),
                )],
                TransactionMetadata::default(),
                cx,
            )
            .expect("测试编辑应成功");
    });
}

fn collect_events(
    buffer: &Entity<LanguageBuffer>,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<Vec<&'static str>>>, Subscription) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&events);
    let subscription = cx.update(|cx| {
        cx.subscribe(buffer, move |_, event, _| {
            observed.borrow_mut().push(match event {
                LanguageBufferEvent::TextChanged => "text",
                LanguageBufferEvent::Reparsed => "reparsed",
                LanguageBufferEvent::MetadataChanged => "metadata",
                LanguageBufferEvent::FileChanged => "file",
                LanguageBufferEvent::FileDeleted => "deleted",
                LanguageBufferEvent::ReloadNeeded => "reload",
            });
        })
    });
    (events, subscription)
}

#[test]
fn foreground_parse_obeys_budget_and_can_complete() {
    let registry = test_registry();
    let text = test_buffer("fn main() {}\n").snapshot();
    let mut syntax = SyntaxMap::new(Arc::clone(&registry), &text);
    assert!(syntax.set_language_for_file(std::path::Path::new("main.rs"), None, &text));
    let syntax = syntax.snapshot();

    let expired = ParseCancellation::with_timeout(Duration::ZERO);
    assert!(syntax.clone().reparse(&text, &registry, &expired).is_none());
    assert!(expired.was_timed_out(), "超时必须明确标记，供后台路径判断");

    let available = ParseCancellation::with_timeout(Duration::from_secs(1));
    let parsed = syntax
        .reparse(&text, &registry, &available)
        .expect("预算充足时应直接完成解析");
    assert_eq!(parsed.version(), text.version());
    assert!(parsed.root_tree().is_some());
}

/// 覆盖同实体编辑后版本同步、文本事件唤醒与版本化增量拉取。
#[gpui::test]
fn edits_sync_syntax_version_and_expose_incremental_batch(cx: &mut TestAppContext) {
    let buffer = new_language_buffer(cx, "fn main() {}\n", Some("main.rs"));
    cx.run_until_parked();

    let direct_subscription = buffer.read_with(cx, |buffer, _| buffer.subscribe());
    let old_version = buffer.read_with(cx, |buffer, _| buffer.version());
    let (events, _sub) = collect_events(&buffer, cx);

    insert_text(&buffer, 3, "async ", cx);
    cx.run_until_parked();

    let direct = direct_subscription.consume();
    assert!(!direct.is_empty(), "应能拉取到版本化增量");
    assert_eq!(direct.old_version(), Some(old_version));
    assert!(direct.transaction_id().is_some());
    assert_eq!(events.borrow().as_slice(), ["text", "reparsed"]);

    buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.snapshot();
        assert_eq!(snapshot.text.version(), buffer.version());
        assert_eq!(snapshot.text.version(), direct.new_version().unwrap());
        assert_eq!(snapshot.syntax.version(), snapshot.text.version());
    });

    events.borrow_mut().clear();
    buffer.update(cx, |buffer, cx| {
        buffer.did_save(&buffer.text_snapshot(), cx)
    });
    cx.run_until_parked();
    assert_eq!(events.borrow().as_slice(), ["metadata"]);
}

#[gpui::test]
fn disk_conflict_survives_brief_return_to_saved_text(cx: &mut TestAppContext) {
    let buffer = new_language_buffer(cx, "磁盘旧内容", Some("open.txt"));
    buffer.update(cx, |buffer, cx| {
        buffer
            .edit(
                [Edit::insert(buffer.len_bytes(), " 本地编辑").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        buffer.file_changed_on_disk(cx);
        assert!(buffer.has_disk_conflict());
        buffer.undo(cx).unwrap();
        assert!(!buffer.has_disk_conflict());
        buffer.redo(cx).unwrap();
        assert!(buffer.has_disk_conflict());
    });
}

#[gpui::test]
fn language_name_and_syntax_follow_first_line_changes(cx: &mut TestAppContext) {
    let buffer = new_language_buffer(cx, "", Some("script"));
    buffer.read_with(cx, |buffer, _| {
        assert_eq!(buffer.language_name(), Some("纯文本"));
        assert!(
            buffer.snapshot().syntax.root_tree().is_none(),
            "纯文本兜底不应有语法树"
        );
        assert!(
            buffer.parse_task.is_none(),
            "纯文本不应启动无意义的后台解析任务"
        );
    });

    insert_text(&buffer, 0, "#!/usr/bin/env python\nprint('ok')\n", cx);
    cx.run_until_parked();
    buffer.read_with(cx, |buffer, _| {
        assert_eq!(buffer.language_name(), Some("Python"));
    });
}

#[gpui::test]
fn rapid_edits_install_only_the_latest_parse(cx: &mut TestAppContext) {
    let buffer = new_language_buffer(cx, "fn main() {}\n", Some("main.rs"));
    cx.run_until_parked();
    let (events, _sub) = collect_events(&buffer, cx);

    buffer.update(cx, |buffer, cx| buffer.start_reparse(false, cx));
    let in_flight = buffer.read_with(cx, |buffer, _| {
        buffer
            .parse_task
            .as_ref()
            .expect("应在后台运行")
            .cancellation
            .clone()
    });

    for text in ["a", "b", "c"] {
        let offset = buffer.read_with(cx, |buffer, _| buffer.len_bytes().get());
        insert_text(&buffer, offset, text, cx);
    }
    assert!(
        !in_flight.is_cancelled(),
        "连续编辑应合并到在途任务之后，不能逐次取消并重启"
    );
    let latest_version = buffer.read_with(cx, |buffer, _| buffer.version());
    cx.run_until_parked();

    buffer.read_with(cx, |buffer, _| {
        assert_eq!(buffer.snapshot().syntax.version(), latest_version);
    });
    assert_eq!(
        events.borrow().iter().filter(|e| **e == "reparsed").count(),
        1
    );
}

#[gpui::test]
fn language_switch_during_parse_installs_the_new_grammar(cx: &mut TestAppContext) {
    let buffer = new_language_buffer(cx, "print('ok')\n", Some("script.rs"));
    cx.run_until_parked();

    buffer.update(cx, |buffer, cx| {
        buffer.start_reparse(false, cx);
        buffer.file_updated(
            FileHandle::new(PathBuf::from("script.py"), FileDiskState::Historic),
            cx,
        );
        assert!(buffer.parse_task.is_some());
    });
    cx.run_until_parked();

    buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.snapshot();
        assert_eq!(buffer.language_name(), Some("Python"));
        assert_eq!(snapshot.syntax.version(), snapshot.text.version());
        assert_eq!(
            snapshot.syntax.root_tree().unwrap().root_node().kind(),
            "module"
        );
    });
}

#[gpui::test]
fn is_dirty_tracks_visible_content_across_edits_and_undo(cx: &mut TestAppContext) {
    let buffer = new_language_buffer(cx, "hello", None);
    buffer.update(cx, |buffer, cx| {
        buffer.did_save(&buffer.text_snapshot(), cx)
    });

    insert_text(&buffer, 5, "!", cx);
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));
    delete_range(&buffer, 5..6, cx);
    assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));

    delete_range(&buffer, 1..3, cx);
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));
    buffer.update(cx, |buffer, cx| buffer.undo(cx).expect("撤销应成功"));
    assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
}

/// 回归：snapshot_with_text 后台计算 diff 期间主文档若前进版本，必须以 VersionMismatch 拒绝。
#[gpui::test]
async fn snapshot_with_text_rejects_stale_base_version(cx: &mut TestAppContext) {
    let buffer = new_language_buffer(cx, "fn main() {}\n", Some("main.rs"));
    let base_version = buffer.read_with(cx, |b, _| b.version());
    let task = buffer.update(cx, |b, cx| {
        b.snapshot_with_text("fn main() { let x = 1; }\n".to_string(), cx)
    });

    insert_text(&buffer, 3, "async ", cx);
    let current_version = buffer.read_with(cx, |b, _| b.version());

    match task.await {
        Err(zcv_text::TextError::Transaction(zcv_text::TransactionError::VersionMismatch {
            expected,
            actual,
        })) => {
            assert_eq!(expected, current_version);
            assert_eq!(actual, base_version);
        }
        Ok(_) => panic!("预期 VersionMismatch，实际却成功返回"),
        Err(other) => panic!("预期 VersionMismatch，实际得到: {other:?}"),
    }
}

#[gpui::test]
fn tab_override_is_document_owned_and_survives_settings_refresh(cx: &mut TestAppContext) {
    let source = new_language_buffer(cx, "\tx\n", None);
    let other = new_language_buffer(cx, "x", None);
    let tab = TabConfig {
        tab_size: std::num::NonZeroUsize::new(2).unwrap(),
        insert_spaces: false,
    };
    source.update(cx, |s, cx| s.set_tab_override(Some(tab), cx));
    cx.update(|cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.set_user_settings(r#"{"tab_size":8}"#).unwrap();
        })
    });
    cx.run_until_parked();

    source.read_with(cx, |s, _| {
        assert_eq!(s.snapshot().settings.tab, tab);
        assert!(!s.is_dirty(), "修改输入策略不应改写正文或产生未保存状态");
    });
    other.read_with(cx, |o, _| {
        assert_eq!(o.snapshot().settings.tab.tab_size(), 8)
    });
    source.update(cx, |s, cx| s.set_tab_override(None, cx));
    source.read_with(cx, |s, _| {
        assert_eq!(s.snapshot().settings.tab.tab_size(), 8)
    });
}

#[gpui::test]
async fn line_ending_dirty_state_and_fast_forward_track_saved_snapshot(cx: &mut TestAppContext) {
    let source = new_language_buffer(cx, "a\r\nb\r\n", None);
    source.update(cx, |s, cx| {
        let saved = s.text_snapshot();
        assert_eq!(s.line_ending(), LineEnding::Crlf);
        s.set_line_ending(LineEnding::Lf, cx).unwrap();
        assert!(s.is_dirty());
        assert_eq!(s.text_snapshot().version(), saved.version());
        assert!(!s.can_undo(), "换行元数据不应制造正文编辑历史");
        s.did_save(&saved, cx);
        assert!(s.is_dirty(), "写入旧快照不能清除其后的换行格式修改");
        s.set_line_ending(LineEnding::Crlf, cx).unwrap();
        assert!(!s.is_dirty());
        s.replace_text("a\nb\n".into(), cx).unwrap();
        assert_eq!(s.line_ending(), LineEnding::Lf);
        assert!(
            !s.is_dirty(),
            "相同正文的外部重载也必须更新换行格式及保存点"
        );
    });

    let version = source.read_with(cx, |s, _| s.version());
    let edited = source
        .update(cx, |s, cx| s.snapshot_with_text("a\r\nb\r\n".into(), cx))
        .await
        .unwrap();
    source.update(cx, |s, cx| {
        s.fast_forward(edited, cx).unwrap();
        assert_eq!(s.version(), version);
        assert_eq!(s.line_ending(), LineEnding::Crlf);
        assert!(s.is_dirty());
        s.did_save(&s.text_snapshot(), cx);
        assert!(!s.is_dirty());
    });
}

#[gpui::test]
async fn encoding_dirty_state_and_decoded_reload_track_saved_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            Buffer::from_text_with_encoding(
                "中文\n".into(),
                TextEncoding::Gb18030,
                BufferConfig::default(),
            )
            .unwrap(),
            None,
            test_registry(),
            cx,
        )
    });
    source.update(cx, |s, cx| {
        let saved = s.text_snapshot();
        assert_eq!(s.encoding(), TextEncoding::Gb18030);
        s.set_encoding(TextEncoding::Utf8, cx).unwrap();
        assert!(s.is_dirty());
        s.did_save(&saved, cx);
        assert!(s.is_dirty(), "写入旧快照不能清除其后的编码修改");
        s.set_encoding(TextEncoding::Gb18030, cx).unwrap();
        assert!(!s.is_dirty());
    });
    let edited = source
        .update(cx, |s, cx| {
            s.snapshot_with_decoded_text("中文\n".into(), TextEncoding::Utf8Bom, cx)
        })
        .await
        .unwrap();
    source.update(cx, |s, cx| {
        s.fast_forward(edited, cx).unwrap();
        assert_eq!(s.encoding(), TextEncoding::Utf8Bom);
        assert!(s.is_dirty());
        s.did_save(&s.text_snapshot(), cx);
        assert!(!s.is_dirty());
    });
}
