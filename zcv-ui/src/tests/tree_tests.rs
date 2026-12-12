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
                    .tree_depth(0, window, cx)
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
                    .tree_depth(0, window, cx)
                    .content(tree_row_label(
                        div().debug_selector(|| "leaf-label".into()).child("叶子"),
                    ))
                    .render(window, cx),
            )
            .child(
                TreeRowFrame::default()
                    .tree_depth(1, window, cx)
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

#[test]
fn row_click_action_toggles_directory_on_every_click() {
    // 目录：每次点击都切换（click_count 连续递增，2+ 次点击不能吞）。
    assert_eq!(row_click_action(true, 1), RowClickAction::Toggle);
    assert_eq!(row_click_action(true, 2), RowClickAction::Toggle);
    assert_eq!(row_click_action(true, 3), RowClickAction::Toggle);
    // 文件：单击预览、双击（及更多次连点）激活。
    assert_eq!(row_click_action(false, 1), RowClickAction::Preview);
    assert_eq!(row_click_action(false, 2), RowClickAction::Activate);
    assert_eq!(row_click_action(false, 3), RowClickAction::Activate);
}

/// 自动折叠测试节点：`has_file` 模拟该目录还含文件，从而不再是单目录链。
struct FoldDir {
    name: &'static str,
    has_file: bool,
    expanded: bool,
    child: Option<Box<FoldDir>>,
}

impl AutoFoldDir for FoldDir {
    fn dir_name(&self) -> &str {
        self.name
    }

    fn single_dir_child(&self) -> Option<&Self> {
        if self.has_file {
            None
        } else {
            self.child.as_deref()
        }
    }
}

fn dir(name: &'static str, expanded: bool, has_file: bool, child: Option<Box<FoldDir>>) -> FoldDir {
    FoldDir {
        name,
        has_file,
        expanded,
        child,
    }
}

#[test]
fn auto_fold_merges_single_dir_chain_until_file_or_child_dir() {
    let node = dir(
        "a",
        true,
        false,
        Some(Box::new(dir(
            "b",
            true,
            false,
            Some(Box::new(dir("c", true, true, None))),
        ))),
    );
    let (deepest, name) = auto_fold_dirs(&node, |node| node.expanded);
    assert_eq!(name, "a/b/c", "连续单子目录应合并为一行显示名");
    assert_eq!(deepest.dir_name(), "c", "最深节点应是链条末端目录");
}

#[test]
fn auto_fold_stops_at_collapsed_directory() {
    let node = dir(
        "a",
        false,
        false,
        Some(Box::new(dir("b", true, true, None))),
    );
    let (deepest, name) = auto_fold_dirs(&node, |node| node.expanded);
    assert_eq!(name, "a", "已折叠目录是折叠边界，不再向下合并");
    assert_eq!(deepest.dir_name(), "a");
}
