use std::sync::Arc;

use gpui::{TestAppContext, px};

use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};

use super::super::*;

/// 只有空文本且设置了 placeholder 时才返回提示快照；判空走当前快照，不在渲染帧物化整份文本。
#[gpui::test]
fn placeholder_snapshot_requires_empty_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    cx.update_entity(&editor, |editor, cx| {
        editor.set_placeholder_text("输入内容", cx);
    });
    assert!(
        cx.read_entity(&editor, |editor, cx| editor
            .placeholder_snapshot_if_empty(cx))
            .is_some(),
        "空文本应返回 placeholder 快照"
    );
    cx.update_entity(&editor, |editor, cx| {
        editor.set_text("内容", cx);
    });
    assert!(
        cx.read_entity(&editor, |editor, cx| editor
            .placeholder_snapshot_if_empty(cx))
            .is_none(),
        "非空文本不得返回 placeholder 快照"
    );
}

/// 开启软换行时，placeholder 必须与主显示映射共用换行配置并折行。
#[gpui::test]
fn placeholder_follows_soft_wrap_width(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    cx.update_entity(&editor, |editor, cx| {
        editor.set_placeholder_text("这是一段足够长的提示文本，用于触发软换行折行。", cx);
        editor.set_wrap_width(Some(px(80.)), gpui::font("Helvetica"), px(16.), cx);
    });
    cx.run_until_parked();
    let rows = cx.read_entity(&editor, |editor, cx| {
        editor
            .placeholder_snapshot_if_empty(cx)
            .expect("空文本应返回 placeholder 快照")
            .line_count()
    });
    assert!(rows > 1, "开启软换行后 placeholder 应折成多行，实际 {rows}");
}
