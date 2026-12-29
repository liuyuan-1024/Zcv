use std::{cell::Cell, rc::Rc};

use gpui::{Context, Modifiers, MouseButton, Render, TestAppContext};

use super::*;
use crate::TreeDisclosure;

fn label_node(selector: &'static str, text: &'static str) -> impl IntoElement {
    tree_row_label(div().debug_selector(move || selector.into()).child(text))
}

#[gpui::test]
fn tree_rows_align_labels_and_isolate_disclosure_clicks(cx: &mut TestAppContext) {
    struct TreeRowHost {
        toggles: Rc<Cell<usize>>,
        row_clicks: Rc<Cell<usize>>,
    }
    impl Render for TreeRowHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (toggles, row_clicks) = (self.toggles.clone(), self.row_clicks.clone());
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
                        .content(label_node("branch-label", "父节点"))
                        .interactive("branch-row", window, cx)
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            row_clicks.set(row_clicks.get() + 1);
                        }),
                )
                .child(
                    TreeRowFrame::default()
                        .tree_depth(0)
                        .content(label_node("leaf-label", "叶子"))
                        .render(window, cx),
                )
                .child(
                    TreeRowFrame::default()
                        .tree_depth(1)
                        .content(label_node("child-label", "子节点"))
                        .render(window, cx),
                )
        }
    }

    let (toggles, row_clicks) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (_, cx) = cx.add_window_view(|_, _| TreeRowHost {
        toggles: toggles.clone(),
        row_clicks: row_clicks.clone(),
    });
    let [branch, leaf, child, disclosure] =
        ["branch-label", "leaf-label", "child-label", "disclosure"]
            .map(|id| cx.debug_bounds(id).unwrap());

    assert_eq!(branch.left(), leaf.left(), "同层级标题不受折叠控件影响");
    assert!(child.left() > branch.left(), "子节点标题应进一步缩进");

    let expected_hit = cx.update(|window, cx| ButtonSize::Compact.square_size(window, cx));
    assert!(
        (f32::from(disclosure.size.width) - f32::from(expected_hit)).abs() <= 1.0
            && (f32::from(disclosure.size.height) - f32::from(expected_hit)).abs() <= 1.0,
        "折叠控件热区应与紧凑热区一致"
    );
    cx.simulate_click(disclosure.center(), Modifiers::default());
    assert_eq!(
        (toggles.get(), row_clicks.get()),
        (1, 0),
        "点击折叠控件不触发行导航"
    );
    cx.simulate_click(branch.center(), Modifiers::default());
    assert_eq!(row_clicks.get(), 1);
}

#[gpui::test]
fn tree_depth_disclosure_matches_flat_header_spacing_and_center(cx: &mut TestAppContext) {
    struct HeaderAlignmentHost;
    impl Render for HeaderAlignmentHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let disclosure_row = |depth: Option<usize>,
                                  id: &'static str,
                                  d_sel: &'static str,
                                  l_sel: &'static str,
                                  text: &'static str| {
                let frame = match depth {
                    Some(d) => TreeRowFrame::default().tree_depth(d),
                    None => TreeRowFrame::default(),
                };
                frame
                    .leading_control(
                        div()
                            .flex_none()
                            .debug_selector(move || d_sel.into())
                            .child(TreeDisclosure::new(id, true, |_| {})),
                    )
                    .content(label_node(l_sel, text))
                    .render(window, cx)
            };
            div()
                .flex()
                .flex_col()
                .child(disclosure_row(
                    None,
                    "flat-toggle",
                    "flat-disclosure",
                    "flat-label",
                    "已暂存",
                ))
                .child(disclosure_row(
                    Some(0),
                    "d0-toggle",
                    "d0-disclosure",
                    "d0-label",
                    "零级",
                ))
                .child(disclosure_row(
                    Some(1),
                    "d1-toggle",
                    "d1-disclosure",
                    "d1-label",
                    "核心源码",
                ))
                .child(
                    TreeRowFrame::default()
                        .tree_depth(0)
                        .leading_icon(
                            div()
                                .flex_none()
                                .debug_selector(|| "icon-leading".into())
                                .child(SvgIcon::new("icons/file.svg")),
                        )
                        .content(label_node("icon-label", "文件"))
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

    let [flat_d, flat_l, d0_d, d0_l, d1_d, d1_l, icon_d, icon_l] = [
        "flat-disclosure",
        "flat-label",
        "d0-disclosure",
        "d0-label",
        "d1-disclosure",
        "d1-label",
        "icon-leading",
        "icon-label",
    ]
    .map(|id| cx.debug_bounds(id).unwrap());

    let flat_gap = flat_l.left() - flat_d.right();
    assert_eq!(
        flat_gap, expected_control_gap,
        "顶层分组行折叠控件到文字间距应抵消热区留白"
    );
    assert_eq!(d0_l.left() - d0_d.right(), flat_gap);
    assert_eq!(d1_l.left() - d1_d.right(), flat_gap);
    assert_eq!(icon_l.left() - icon_d.right(), expected_icon_gap);
    assert!(
        (f32::from(d0_l.left() - icon_l.left()) - f32::from(expected_label_delta)).abs() <= 1.0,
        "同层级折叠按钮行与图标行的文字左缘差应仅来自热区防重叠下限"
    );
    assert_eq!(d0_d.center().x, flat_d.center().x);
    assert_eq!(d1_d.center().x, flat_d.center().x + ui_size);
}
