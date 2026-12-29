//! 选择领域测试：稳定坐标投影、手势状态机、命中几何与公式占位映射。

use gpui::{
    Bounds, IntoElement, ParentElement, Render, Styled, StyledText, TestAppContext, Window, div,
    point, px, size,
};
use zcv_settings::{SettingsStore, UserSettings};

use super::{PlaceholderMap, RenderSelection, SelectableText, SelectionLayout, SelectionModel};
use crate::markdown::document::{Block, BlockKind, Inline, InlineStyle, parse};

struct TestWindow;

impl Render for TestWindow {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

fn plain(text: &str) -> Inline {
    Inline {
        text: text.into(),
        style: InlineStyle::default(),
    }
}

fn math_inline(source: &str) -> Inline {
    Inline {
        text: source.into(),
        style: InlineStyle {
            math: true,
            ..Default::default()
        },
    }
}

fn paragraph(content: Vec<Inline>) -> Block {
    Block {
        source: 0..0,
        kind: BlockKind::Paragraph(content),
    }
}

fn paragraphs(texts: &[&str]) -> SelectableText {
    let blocks: Vec<_> = texts.iter().map(|t| paragraph(vec![plain(t)])).collect();
    SelectableText::from_blocks(&blocks)
}

#[test]
fn projection_and_grapheme_navigation() {
    let blocks = parse(
        "para one\n\n```rust\nfn a() {}\n\nlet x = 1;\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n",
    );
    let selectable = SelectableText::from_blocks(&blocks);
    assert_eq!(
        selectable.text(),
        "para one\nfn a() {}\n\nlet x = 1;\nA\tB\n1\t2"
    );
    assert_eq!(
        selectable.segments(),
        &[0..8, 9..18, 20..30, 31..32, 33..34, 35..36, 37..38]
    );
    // 块区间含尾部换行：三击复制整块时保持块边界。
    for (offset, expected) in [(5, 0..9), (25, 9..31), (32, 31..38)] {
        assert_eq!(selectable.block_range(offset), Some(expected));
    }

    // 公式源码直接进入选择坐标空间。
    let math_sel = SelectableText::from_blocks(&[paragraph(vec![
        plain("a "),
        math_inline("x^2"),
        plain(" b"),
    ])]);
    assert_eq!(math_sel.text(), "a x^2 b");

    // 列表项内三击命中段落而非整个列表。
    let list_sel = SelectableText::from_blocks(&parse("- 项目一\n\n  项目二段落\n"));
    let item_two = list_sel.text().find("项目二").expect("应包含列表项");
    let range = list_sel.block_range(item_two).expect("应命中段落块");
    assert_eq!(&list_sel.text()[range], "项目二段落");

    // 多字节字素步进与越界钳制。
    let multi = paragraphs(&["世界 foo"]);
    assert_eq!(multi.next_grapheme_offset(0), 3);
    assert_eq!(multi.next_grapheme_offset(3), 6);
    assert_eq!(multi.prev_grapheme_offset(6), 3);
    assert_eq!(multi.prev_grapheme_offset(3), 0);
    assert_eq!(multi.next_grapheme_offset(multi.len()), multi.len());
    assert_eq!(multi.prev_grapheme_offset(0), 0);
}

#[test]
fn pointer_selection_gestures() {
    // 单击落定光标，释放清除。
    let sel = paragraphs(&["hello world"]);
    let mut model = SelectionModel::default();
    model.begin_selection(&sel, 5, 1, false);
    assert_eq!(model.range(), Some(5..5));
    model.end_selection();
    assert_eq!(model.range(), None);

    // 双击按 Unicode 词边界选中。
    let unicode = paragraphs(&["hello 世界 foo"]);
    model.begin_selection(&unicode, 2, 2, false);
    assert_eq!(model.range(), Some(0..5));
    model.begin_selection(&unicode, 6, 2, false);
    assert_eq!(model.range(), Some(6..12));
    model.end_selection();

    // 跨块字符拖拽与反向拖拽。
    let two = paragraphs(&["aaa", "bbb"]);
    model.begin_selection(&two, 1, 1, false);
    model.update_selection(&two, 5);
    assert_eq!(model.range(), Some(1..5));
    model.update_selection(&two, 0);
    assert_eq!(model.range(), Some(0..1));
    model.end_selection();
    assert_eq!(model.range(), Some(0..1));

    // 双击拖拽吸附词边界。
    let words = paragraphs(&["one two three"]);
    model.begin_selection(&words, 4, 2, false);
    model.update_selection(&words, 10);
    assert_eq!(model.range(), Some(4..13));
    model.update_selection(&words, 1);
    assert_eq!(model.range(), Some(0..7));

    // 三击拖拽吸附块边界。
    let three = paragraphs(&["first", "second", "third"]);
    model.begin_selection(&three, 8, 3, false);
    assert_eq!(model.range(), Some(6..13));
    model.update_selection(&three, 16);
    assert_eq!(model.range(), Some(6..18));
    model.update_selection(&three, 2);
    assert_eq!(model.range(), Some(0..13));
}

#[test]
fn shift_click_select_all_reset_and_keyboard_extend() {
    let sel = paragraphs(&["hello world"]);
    let mut model = SelectionModel::default();

    // Shift+点击从上次锚点扩展、反向收缩，以及 Shift+双击提升粒度。
    model.begin_selection(&sel, 2, 1, false);
    model.end_selection();
    model.begin_selection(&sel, 8, 1, true);
    assert_eq!(model.range(), Some(2..8));
    model.begin_selection(&sel, 1, 1, true);
    assert_eq!(model.range(), Some(1..2));
    model.end_selection();
    model.begin_selection(&sel, 2, 1, false);
    model.end_selection();
    model.begin_selection(&sel, 4, 2, true);
    assert_eq!(model.range(), Some(0..5));

    // 全选复制保留公式源码。
    let math = SelectableText::from_blocks(&[paragraph(vec![
        plain("a "),
        math_inline("x^2"),
        plain(" b"),
    ])]);
    model.select_all(&math);
    assert_eq!(model.range(), Some(0..7));
    assert_eq!(model.selected_text(&math).as_deref(), Some("a x^2 b"));

    // reset 清除选区与锚点，后续 Shift+点击退化为普通定位。
    let short = paragraphs(&["hello"]);
    model.begin_selection(&short, 1, 1, false);
    model.update_selection(&short, 4);
    model.reset();
    assert_eq!(model.range(), None);
    model.begin_selection(&short, 3, 1, true);
    assert_eq!(model.range(), Some(3..3));

    // 键盘扩展：单击后移动活动端、回到锚点清除、越过锚点反向。
    model.begin_selection(&sel, 5, 1, false);
    model.end_selection();
    model.extend_to(6);
    model.extend_to(7);
    assert_eq!((model.range(), model.head()), (Some(5..7), 7));
    model.extend_to(6);
    assert_eq!(model.range(), Some(5..6));
    model.extend_to(5);
    assert_eq!(model.range(), None);
    model.extend_to(3);
    assert_eq!(model.range(), Some(3..5));

    // 拖拽后键盘扩展沿用手势活动端。
    model.begin_selection(&sel, 2, 1, false);
    model.update_selection(&sel, 8);
    model.end_selection();
    model.extend_to(9);
    assert_eq!(model.range(), Some(2..9));
    model.extend_to(1);
    assert_eq!(model.range(), Some(1..2));

    // 全选后 Shift+左从末端收缩。
    model.select_all(&short);
    assert_eq!(model.range(), Some(0..5));
    model.extend_to(4);
    assert_eq!(model.range(), Some(0..4));
}

#[test]
fn selection_layout_render_mapping() {
    // 公式占位映射：渲染 "a ⎵⎵⎵ b" <-> 选择 "a x^2 b"。
    let mut layout = SelectionLayout::default();
    layout.begin_frame(std::slice::from_ref(&(0..7)));
    let run = layout.register_next_run(
        10,
        vec![PlaceholderMap {
            render: 2..8,
            selectable: 2..5,
        }],
        gpui::TextLayout::default(),
    );
    for (sel_range, expected) in [
        (0..7, Some(0..10)),
        (5..7, Some(8..10)),
        (0..2, Some(0..2)),
        (2..5, Some(2..8)),
        (7..9, None),
    ] {
        assert_eq!(
            layout.render_range_for(run, &sel_range),
            expected.map(|range| RenderSelection {
                range,
                ends_here: true,
            })
        );
    }

    // 相邻片段：render_offset_for 与 ends_here 标记。
    let mut multi = SelectionLayout::default();
    multi.begin_frame(&[0..5, 6..12]);
    let run_a = multi.register_next_run(5, Vec::new(), gpui::TextLayout::default());
    let run_b = multi.register_next_run(6, Vec::new(), gpui::TextLayout::default());

    for (r, offset, expected) in [
        (run_a, 2, Some(2)),
        (run_b, 9, Some(3)),
        (run_a, 5, Some(5)),
        (run_b, 5, None),
        (run_a, 6, None),
        (run_b, 12, Some(6)),
    ] {
        assert_eq!(multi.render_offset_for(r, offset), expected);
    }

    for (r, sel_range, expected_range, ends_here) in [
        (run_a, 1..5, 1..5, true),
        (run_a, 0..5, 0..5, true),
        (run_a, 2..9, 2..5, false),
        (run_b, 2..9, 0..3, true),
    ] {
        assert_eq!(
            multi.render_range_for(r, &sel_range),
            Some(RenderSelection {
                range: expected_range,
                ends_here,
            })
        );
    }
}

fn shape_two_runs_with_gap(
    cx: &mut gpui::VisualTestContext,
) -> (SelectionLayout, Bounds<gpui::Pixels>, Bounds<gpui::Pixels>) {
    let first = StyledText::new("first");
    let second = StyledText::new("second");
    let first_layout = first.layout().clone();
    let second_layout = second.layout().clone();
    cx.draw(Default::default(), size(px(200.), px(100.)), |_, _| {
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(first.into_any_element())
            .child(second.into_any_element())
    });
    let first_bounds = first_layout.bounds();
    let second_bounds = second_layout.bounds();
    let mut layout = SelectionLayout::default();
    layout.begin_frame(&[0..5, 6..12]);
    let run_a = layout.register_next_run(5, Vec::new(), first_layout);
    let run_b = layout.register_next_run(6, Vec::new(), second_layout);
    layout.set_run_bounds(run_a, first_bounds);
    layout.set_run_bounds(run_b, second_bounds);
    (layout, first_bounds, second_bounds)
}

#[gpui::test]
fn hit_testing_vertical_move_and_math_placeholder(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_, cx) = cx.add_window_view(|_, _| TestWindow);

    // 1. 块间隙分界、边界钳制与跨块垂直移动。
    let (layout, first_bounds, second_bounds) = shape_two_runs_with_gap(cx);
    let middle = (first_bounds.bottom() + second_bounds.origin.y) / 2.;
    for (pos, expected) in [
        (point(px(100.), first_bounds.top() - px(50.)), Some(0)),
        (point(px(100.), first_bounds.bottom() + px(1.)), Some(5)),
        (point(px(100.), middle + px(1.)), Some(6)),
        (point(px(100.), second_bounds.bottom() + px(50.)), Some(12)),
        (
            point(
                first_bounds.right() + px(50.),
                first_bounds.origin.y + px(5.),
            ),
            Some(5),
        ),
    ] {
        assert_eq!(layout.index_for_position(pos), expected);
    }

    for (offset, up, expected) in [
        (6, true, Some(5)),
        (11, true, Some(5)),
        (0, true, None),
        (12, false, Some(12)),
        (5, false, Some(6)),
    ] {
        assert_eq!(layout.vertical_move(offset, up), expected);
    }

    // 2. 公式占位区域命中映射回源码边界。
    let rendered = "a \u{00A0}\u{00A0}\u{00A0} b";
    let text = StyledText::new(rendered);
    let text_layout = text.layout().clone();
    cx.draw(Default::default(), size(px(200.), px(100.)), |_, _| {
        div().child(text.into_any_element())
    });
    let bounds = text_layout.bounds();
    let mut math_layout = SelectionLayout::default();
    math_layout.begin_frame(std::slice::from_ref(&(0..7)));
    let run = math_layout.register_next_run(
        rendered.len(),
        vec![PlaceholderMap {
            render: 2..8,
            selectable: 2..5,
        }],
        text_layout.clone(),
    );
    math_layout.set_run_bounds(run, bounds);

    let line_y = bounds.origin.y + px(5.);
    let front = text_layout.position_for_index(2).expect("占位起点应可定位");
    assert_eq!(
        math_layout.index_for_position(point(front.x, line_y)),
        Some(2)
    );
    let after = text_layout
        .position_for_index(9)
        .expect("占位后字符应可定位");
    assert_eq!(
        math_layout.index_for_position(point(after.x, line_y)),
        Some(6)
    );
}
