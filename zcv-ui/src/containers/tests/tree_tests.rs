use super::*;
use gpui::{Context, Modifiers, MouseButton, Render, TestAppContext};
use std::{cell::Cell, rc::Rc};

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
                            .child(crate::TreeDisclosure::new(
                                "tree-disclosure",
                                true,
                                move |_| {
                                    toggles.set(toggles.get() + 1);
                                },
                            )),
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
    let expected_hit = cx.update(|window, cx| crate::ButtonSize::Compact.square_size(window, cx));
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
