use super::*;
use gpui::TestAppContext;

/// UI 行高（=墨迹）必须容纳 UI 字体（含 CJK 回退）的真实墨迹：行盒 ⊇ 墨迹是裁剪容器不切字的前提。
#[gpui::test]
fn ui_line_covers_shaped_ink(cx: &mut TestAppContext) {
    cx.update(|cx| {
        set_base_typography(cx, None, Some(13.), None);
        let line = ui_line(cx);
        assert!(
            line > ui_size(cx),
            "行高应大于字号：ui_line={line}，ui_size={}",
            ui_size(cx)
        );
        for probe in ["Ag中", "gpqyj_j", "汉字徽章"] {
            let probe_ink = shaped_ink(cx, ui_font(), ui_size(cx), probe);
            assert!(
                line >= probe_ink,
                "行盒应容纳墨迹：probe={probe}，ui_line={line}，墨迹={probe_ink}"
            );
        }
    });
}

/// 内容行高同理容纳内容字体墨迹；且不低于墨迹下限（倍数调小也不裁剪的不变式）。
#[gpui::test]
fn content_line_covers_shaped_ink(cx: &mut TestAppContext) {
    cx.update(|cx| {
        // 故意把行高倍数调到小于墨迹比：content_line 的墨迹下限应兜底。
        set_base_typography(cx, Some(16.), None, Some(1.1));
        let line = content_line(cx);
        assert!(
            line > content_size(cx),
            "行高应大于字号：content_line={line}，content_size={}",
            content_size(cx)
        );
        for probe in ["Ag中", "gpqyj_j", "汉字徽章"] {
            let probe_ink = shaped_ink(cx, content_font(), content_size(cx), probe);
            assert!(
                line >= probe_ink,
                "行盒应容纳墨迹：probe={probe}，content_line={line}，墨迹={probe_ink}"
            );
        }
    });
}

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

/// 结构刻度的基准字号由 build.rs 从内置设置生成，必须与运行时解析结果一致。
#[test]
fn default_ui_size_matches_settings_file() {
    assert_eq!(
        crate::scale::DEFAULT_UI_SIZE,
        defaults().ui_size,
        "构建期生成的默认字号必须与设置文件解析结果一致"
    );
}

/// UI 排版阶梯保持整像素单调递增，并随基准字号缩放。
#[test]
fn ui_typography_scale_is_monotonic_and_integer() {
    let base = px(crate::scale::DEFAULT_UI_SIZE);
    let xs = ui_xs(base);
    let sm = ui_sm(base);
    let lg = ui_lg(base);
    assert_eq!(xs, px(11.0));
    assert_eq!(sm, px(12.0));
    assert_eq!(lg, px(16.0));
    assert!(xs < sm && sm < base && base < lg);

    let zoomed = px(crate::scale::DEFAULT_UI_SIZE * 2.0);
    assert!(ui_xs(zoomed) > xs);
    assert!(ui_sm(zoomed) > sm);
    assert!(ui_lg(zoomed) > lg);
}
