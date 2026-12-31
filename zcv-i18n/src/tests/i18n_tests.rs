use gpui::TestAppContext;

use super::*;

#[test]
fn locale_tag_normalization_maps_zh_to_zh_cn_and_others_to_en_us() {
    for tag in [
        "zh",
        "zh-CN",
        "zh-Hans-CN",
        "zh-Hant-TW",
        "ZH_cn.UTF-8",
        " zh-HK ",
    ] {
        assert_eq!(Locale::from_tag(tag), Locale::ZhCn, "tag={tag}");
    }

    for tag in ["en", "en-US", "en-GB", "ja-JP", "de-DE", "C", ""] {
        assert_eq!(Locale::from_tag(tag), Locale::EnUs, "tag={tag}");
    }
}

#[test]
fn system_tags_uses_first_non_empty_tag_and_falls_back_to_en_us() {
    assert_eq!(
        Locale::from_system_tags(["", "  ", "zh-Hans-CN", "en-US"]),
        Locale::ZhCn
    );
    assert_eq!(Locale::from_system_tags(["en-GB", "zh-CN"]), Locale::EnUs);
    assert_eq!(Locale::from_system_tags(["", "   "]), Locale::EnUs);
    assert_eq!(Locale::from_system_tags(Vec::<&str>::new()), Locale::EnUs);
}

#[test]
fn locale_metadata_is_stable() {
    assert_eq!(Locale::ZhCn.id(), "zh-CN");
    assert_eq!(Locale::ZhCn.native_name(), "简体中文");
    assert_eq!(Locale::EnUs.id(), "en-US");
    assert_eq!(Locale::EnUs.native_name(), "English");
}

#[test]
fn builtin_locale_catalogs_load_all_generated_keys() {
    let zh = catalog(Locale::ZhCn);
    let en = catalog(Locale::EnUs);
    assert_eq!(zh.len(), KEY_COUNT);
    assert_eq!(en.len(), KEY_COUNT);
    const { assert!(KEY_COUNT > 0) };
}

#[test]
fn template_formatting_replaces_named_placeholders() {
    assert_eq!(
        fmt::workspace::go_to_line_column(&Locale::ZhCn, 12, 4),
        "跳转到第 12 行，第 4 列"
    );
    assert_eq!(
        fmt::workspace::go_to_line_column(&Locale::EnUs, 12, 4),
        "Go to line 12, column 4"
    );
}

#[gpui::test]
fn app_global_locale_defaults_to_zh_cn_and_isolates_apps(
    cx_a: &mut TestAppContext,
    cx_b: &mut TestAppContext,
) {
    cx_a.update(|cx| {
        assert_eq!(current(cx), Locale::ZhCn);
        assert_eq!(t(cx, key::common::SETTINGS), "设置");
        assert_eq!(fmt::menu::version(cx, "1.0.0"), "版本 1.0.0");

        set_locale(Locale::EnUs, cx);
        assert_eq!(current(cx), Locale::EnUs);
        assert_eq!(t(cx, key::common::SETTINGS), "Settings");
        assert_eq!(fmt::menu::version(cx, "1.0.0"), "Version 1.0.0");
    });

    cx_b.update(|cx| {
        assert_eq!(current(cx), Locale::ZhCn);
        assert_eq!(t(cx, key::common::SETTINGS), "设置");
    });
}
