use gpui::TestAppContext;

use super::*;

/// probe 文本塑形后的墨迹高度（ascent + |descent|）；descent 符号跨平台不一致，取绝对值。
fn shaped_ink(cx: &App, font: Font, font_size: Pixels, probe: &str) -> Pixels {
    let text: SharedString = probe.into();
    let run = TextRun {
        len: text.len(),
        font,
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped =
        WindowTextSystem::new(cx.text_system().clone()).shape_line(text, font_size, &[run], None);
    shaped.ascent + shaped.descent.abs()
}

/// UI 与内容行高必须容纳字体（含 CJK 回退）的真实墨迹；内容行高倍数调小时由墨迹下限兜底。
#[gpui::test]
fn line_heights_cover_shaped_ink(cx: &mut TestAppContext) {
    cx.update(|cx| {
        set_base_typography(cx, Some(16.), Some(13.), Some(1.1));
        for (label, line, size, font) in [
            ("ui", current(cx).ui_line(), ui_size(cx), ui_font()),
            (
                "content",
                content_line(cx),
                content_size(cx),
                content_font(),
            ),
        ] {
            assert!(line > size, "{label} 行高应大于字号：{line} vs {size}");
            for probe in ["Ag中", "gpqyj_j", "汉字徽章"] {
                let ink = shaped_ink(cx, font.clone(), size, probe);
                assert!(
                    line >= ink,
                    "{label} 行盒应容纳墨迹：probe={probe}，line={line}，ink={ink}"
                );
            }
        }
    });
}

/// 构建期基准字号与设置文件一致，UI 排版阶梯保持整像素单调递增并随基准字号缩放。
#[test]
fn ui_typography_scale_matches_defaults_and_scales_monotonically() {
    assert_eq!(crate::scale::DEFAULT_UI_SIZE, defaults().ui_size);

    let base = px(crate::scale::DEFAULT_UI_SIZE);
    let (xs, sm, lg) = (ui_xs(base), ui_sm(base), ui_lg(base));
    assert_eq!((xs, sm, lg), (px(11.0), px(12.0), px(16.0)));
    assert!(xs < sm && sm < base && base < lg);

    let zoomed = px(crate::scale::DEFAULT_UI_SIZE * 2.0);
    assert!(ui_xs(zoomed) > xs && ui_sm(zoomed) > sm && ui_lg(zoomed) > lg);
}
