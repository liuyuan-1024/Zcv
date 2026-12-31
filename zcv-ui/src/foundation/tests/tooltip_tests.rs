use gpui::{KeyBinding, TestAppContext};
use zcv_actions::OpenSettings;

use super::*;
use zcv_i18n::t;

#[test]
fn tooltip_lines_are_structured_without_embedded_separators() {
    let spec = TooltipSpec::from_lines(["完整值", "右键复制该列信息", "第三行提示"]);

    assert_eq!(
        spec.lines,
        vec![
            "完整值".to_string(),
            "右键复制该列信息".to_string(),
            "第三行提示".to_string(),
        ]
    );
}

#[gpui::test]
fn tooltip_action_populates_default_title_and_keeps_shortcut_when_label_overrides(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.bind_keys([KeyBinding::new("cmd-,", OpenSettings, None)]);

        let default_spec = TooltipSpec::default().with_action(Rc::new(OpenSettings));
        assert!(default_spec.lines.is_empty());
        assert_eq!(
            default_spec.fallback_title_key().map(|key| t(cx, key)),
            Some("打开设置")
        );
        zcv_i18n::set_locale(zcv_i18n::Locale::EnUs, cx);
        assert_eq!(
            default_spec.fallback_title_key().map(|key| t(cx, key)),
            Some("Open Settings")
        );
        assert!(default_spec.has_content(cx));

        let custom_spec = default_spec.with_lines(["设置"]);
        assert_eq!(custom_spec.lines, vec!["设置".to_string()]);
        assert!(custom_spec.fallback_title_key().is_none());
        assert!(custom_spec.shortcut_action.is_some());
    });
}
