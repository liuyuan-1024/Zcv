use std::{cell::Cell, rc::Rc};

use gpui::{Context, Modifiers, MouseButton, Render, TestAppContext};

use super::*;
use crate::TreeDisclosure;

struct TreeRowHost {
    toggles: Rc<Cell<usize>>,
    row_clicks: Rc<Cell<usize>>,
}

impl Render for TreeRowHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggles = self.toggles.clone();
        let row_clicks = self.row_clicks.clone();
        div()
            .flex()
            .flex_col()
            .child(
                TreeRowFrame::default()
                    .tree_depth(0)
                    .leading_control(
                        div()
                            .flex_none()
                            .debug_selector(|| "disclosure".into())
                            .child(TreeDisclosure::new("tree-disclosure", true, move |_| {
                                toggles.set(toggles.get() + 1);
                            })),
                    )
                    .content(tree_row_label(
                        div()
                            .debug_selector(|| "branch-label".into())
                            .child("父节点"),
                    ))
                    .interactive("branch-row", window, cx)
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        row_clicks.set(row_clicks.get() + 1);
                    }),
            )
            .child(
                TreeRowFrame::default()
                    .tree_depth(0)
                    .content(tree_row_label(
                        div().debug_selector(|| "leaf-label".into()).child("叶子"),
                    ))
                    .render(window, cx),
            )
            .child(
                TreeRowFrame::default()
                    .tree_depth(1)
                    .content(tree_row_label(
                        div()
                            .debug_selector(|| "child-label".into())
                            .child("子节点"),
                    ))
                    .render(window, cx),
            )
    }
}

#[gpui::test]
fn tree_rows_align_labels_and_isolate_disclosure_clicks(cx: &mut TestAppContext) {
    let toggles = Rc::new(Cell::new(0));
    let row_clicks = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view(|_, _| TreeRowHost {
        toggles: toggles.clone(),
        row_clicks: row_clicks.clone(),
    });

    let branch = cx
        .debug_bounds("branch-label")
        .expect("父节点标题应参与布局");
    let leaf = cx.debug_bounds("leaf-label").expect("叶子标题应参与布局");
    let child = cx
        .debug_bounds("child-label")
        .expect("子节点标题应参与布局");
    assert_eq!(branch.left(), leaf.left(), "同层级标题不受折叠控件影响");
    assert!(child.left() > branch.left(), "子节点标题应进一步缩进");

    let disclosure = cx.debug_bounds("disclosure").expect("折叠控件应参与布局");
    let expected_hit = cx.update(|window, cx| ButtonSize::Compact.square_size(window, cx));
    assert!(
        (f32::from(disclosure.size.width) - f32::from(expected_hit)).abs() <= 1.0
            && (f32::from(disclosure.size.height) - f32::from(expected_hit)).abs() <= 1.0,
        "折叠控件热区应与紧凑热区一致：实际 {:?}，期望 {:?}",
        disclosure.size,
        expected_hit,
    );
    cx.simulate_click(disclosure.center(), Modifiers::default());
    assert_eq!(toggles.get(), 1);
    assert_eq!(row_clicks.get(), 0, "点击折叠控件不能触发行导航");

    cx.simulate_click(branch.center(), Modifiers::default());
    assert_eq!(row_clicks.get(), 1);
}

#[gpui::test]
fn tree_depth_disclosure_matches_flat_header_spacing_and_center(cx: &mut TestAppContext) {
    struct HeaderAlignmentHost;

    impl Render for HeaderAlignmentHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let disclosure = |id: &'static str, selector: &'static str| {
                div()
                    .flex_none()
                    .debug_selector(move || selector.into())
                    .child(TreeDisclosure::new(id, true, |_| {}))
            };
            div()
                .flex()
                .flex_col()
                .child(
                    TreeRowFrame::default()
                        .leading_control(disclosure("flat-toggle", "flat-disclosure"))
                        .content(tree_row_label(
                            div().debug_selector(|| "flat-label".into()).child("已暂存"),
                        ))
                        .render(window, cx),
                )
                .child(
                    TreeRowFrame::default()
                        .tree_depth(0)
                        .leading_control(disclosure("d0-toggle", "d0-disclosure"))
                        .content(tree_row_label(
                            div().debug_selector(|| "d0-label".into()).child("零级"),
                        ))
                        .render(window, cx),
                )
                .child(
                    TreeRowFrame::default()
                        .tree_depth(1)
                        .leading_control(disclosure("d1-toggle", "d1-disclosure"))
                        .content(tree_row_label(
                            div().debug_selector(|| "d1-label".into()).child("核心源码"),
                        ))
                        .render(window, cx),
                )
                .child(
                    TreeRowFrame::default()
                        .tree_depth(0)
                        .leading_icon(
                            div()
                                .flex_none()
                                .debug_selector(|| "icon-leading".into())
                                .child(SvgIcon::new("icons/file.svg")),
                        )
                        .content(tree_row_label(
                            div().debug_selector(|| "icon-label".into()).child("文件"),
                        ))
                        .render(window, cx),
                )
        }
    }

    let (_, cx) = cx.add_window_view(|_, _| HeaderAlignmentHost);
    let (ui_size, expected_control_gap, expected_icon_gap, expected_label_delta) =
        cx.update(|window, cx| {
            let ui_size = window.rem_size();
            let target = scale::to_pixels(scale::S4, window);
            let optical = (ButtonSize::Compact.square_size(window, cx) - ui_size) / 2.0;
            (
                ui_size,
                window.pixel_snap((target - optical).max(Pixels::ZERO)),
                window.pixel_snap(target),
                (optical - target).max(Pixels::ZERO),
            )
        });

    let flat_d = cx.debug_bounds("flat-disclosure").unwrap();
    let flat_l = cx.debug_bounds("flat-label").unwrap();
    let d0_d = cx.debug_bounds("d0-disclosure").unwrap();
    let d0_l = cx.debug_bounds("d0-label").unwrap();
    let d1_d = cx.debug_bounds("d1-disclosure").unwrap();
    let d1_l = cx.debug_bounds("d1-label").unwrap();
    let icon_d = cx.debug_bounds("icon-leading").unwrap();
    let icon_l = cx.debug_bounds("icon-label").unwrap();

    let flat_gap = flat_l.left() - flat_d.right();
    let d0_gap = d0_l.left() - d0_d.right();
    let d1_gap = d1_l.left() - d1_d.right();
    let icon_gap = icon_l.left() - icon_d.right();

    assert_eq!(
        flat_gap, expected_control_gap,
        "顶层分组行折叠控件到文字间距应抵消热区右侧光学留白"
    );
    assert_eq!(d0_gap, flat_gap, "depth=0 箭头到文字间距应与顶层分组行一致");
    assert_eq!(d1_gap, flat_gap, "depth=1 箭头到文字间距应与顶层分组行一致");
    assert_eq!(icon_gap, expected_icon_gap, "图标行图形到文字间距应保持 S4");
    assert!(
        (f32::from(d0_l.left() - icon_l.left()) - f32::from(expected_label_delta)).abs() <= 1.0,
        "同层级折叠按钮行 ({:?}) 与图标行 ({:?}) 的文字左缘差应仅来自热区防重叠下限 ({:?})",
        d0_l.left(),
        icon_l.left(),
        expected_label_delta
    );
    assert_eq!(
        d0_d.center().x,
        flat_d.center().x,
        "depth=0 折叠控件圆心应与顶层分组行一致"
    );
    assert_eq!(
        d1_d.center().x,
        flat_d.center().x + ui_size,
        "depth=1 折叠控件圆心应严格右移一个 ui_size"
    );
}
