//! 树行渲染辅助函数。

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Div, ElementId, IntoElement, Pixels, RenderOnce, Role, Window, div, prelude::*,
};
use zcv_theme::{FileIcons, color, fixed, scale, typography};

use crate::{
    ButtonSize, Clickable, INNER_RADIUS, OUTER_INSET, SvgIcon, TooltipSpec, compact_optical_inset,
    content_inset, control_inset, row_height,
};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum LeadingKind {
    #[default]
    None,
    Icon,
    Control,
}

/// 通用树列表行框架。
///
/// 负责所有行共有的排版与几何：字号、行高、层级缩进、行首列、内容槽与行尾槽。
/// 纯文本行与 `depth = 0` 树根统一从 [`content_inset`] 起步；
/// 行首放置交互控件（[`Self::leading_control`]）或行尾放置操作控件时自动切至 [`control_inset`]，使所有图形与文字对齐在同一视觉基准线上。
#[derive(Default)]
pub struct TreeRowFrame {
    depth: Option<usize>,
    content: Vec<AnyElement>,
    leading: Option<AnyElement>,
    leading_kind: LeadingKind,
    selected: bool,
    trailing: Vec<AnyElement>,
}

impl TreeRowFrame {
    /// 按树深度设置缩进、行首列，并添加层级引导线。
    ///
    /// 树形行始终保留一个图标宽的行首列，同层级标题不因折叠控件有无而移动。
    /// 深度只描述几何，不决定行首图标或点击行为。
    pub fn tree_depth(mut self, depth: usize) -> Self {
        self.depth = Some(depth);
        self
    }

    /// 添加内容槽；多个内容槽由框架统一排列。
    pub fn content(mut self, element: impl IntoElement) -> Self {
        self.content.push(element.into_any_element());
        self
    }

    /// 添加行首交互控件（如 `TreeDisclosure`）；行首边距自动切换为 [`control_inset`]。
    pub fn leading_control(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self.leading_kind = LeadingKind::Control;
        self
    }

    /// 添加行首纯展示图标（用于 `TreeNodeRow`、大纲文件/目录行等树节点图标）。
    pub fn leading_icon(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self.leading_kind = LeadingKind::Icon;
        self
    }

    /// 添加一个行尾插槽；多个插槽由框架统一按间距排列。
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    /// 标记当前行是否处于选中态；选中行使用 `element_selected` 且不被悬停态覆盖变淡。
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 渲染可交互树行的公共外壳。
    ///
    /// 选择框、拖拽和具体点击动作仍由树形消费方叠加；
    /// 这里统一行身份、指针、选中与悬停背景。
    pub fn interactive(
        self,
        id: impl Into<ElementId>,
        window: &Window,
        cx: &App,
    ) -> gpui::Stateful<Div> {
        let selected = self.selected;
        let colors = *color::current(cx);
        self.render(window, cx).id(id).cursor_pointer().when_else(
            selected,
            |row| row.bg(colors.element_selected),
            |row| row.hover(move |style| style.bg(colors.element_hover)),
        )
    }

    pub fn render(self, window: &Window, cx: &App) -> Div {
        let ui_size = window.rem_size();
        let content_left = content_inset(window, cx);
        let row_inset = scale::to_pixels(OUTER_INSET, window);
        let colors = color::current(cx);
        let left_padding = match (self.depth, self.leading_kind) {
            (Some(depth), LeadingKind::Icon) => content_left + ui_size * depth as f32,
            (Some(depth), LeadingKind::Control | LeadingKind::None) => {
                control_inset(window, cx) + ui_size * depth as f32
            }
            (None, LeadingKind::Control) => control_inset(window, cx),
            (None, LeadingKind::Icon | LeadingKind::None) => content_left,
        };
        let right_padding = if self.trailing.is_empty() {
            content_left
        } else {
            control_inset(window, cx)
        };
        let target_leading_gap = scale::to_pixels(scale::S4, window);
        // 折叠按钮紧凑热区右侧自带 compact_optical_inset 透明留白，与左侧 control_inset 对称抵消，避免和图标行出现双重间距；
        // trailing 槽另行使用 S6，不与行首间距耦合。
        let leading_gap = match (self.depth, self.leading_kind) {
            (_, LeadingKind::Control) | (Some(_), LeadingKind::None) => {
                (target_leading_gap - compact_optical_inset(window, cx)).max(Pixels::ZERO)
            }
            (_, LeadingKind::Icon) | (None, LeadingKind::None) => target_leading_gap,
        };
        let mut row = div()
            .w_full()
            .h(row_height(window, cx))
            .rounded(INNER_RADIUS)
            .flex()
            .items_center()
            .relative()
            .pl((left_padding - row_inset).max(Pixels::ZERO))
            .pr((right_padding - row_inset).max(Pixels::ZERO))
            .text_size(ui_size)
            .line_height(typography::ui_line_at(ui_size, cx))
            .text_color(if self.selected {
                colors.text
            } else {
                colors.text_muted
            })
            .flex_row();

        if let Some(depth) = self.depth {
            let first_guide = content_left - row_inset + (ui_size - fixed::HAIRLINE) / 2.0;
            let slot_width = if self.leading_kind == LeadingKind::Icon {
                ui_size
            } else {
                ButtonSize::Compact.square_size(window, cx)
            };
            row = row
                .children((0..depth).map(|level| {
                    div()
                        .absolute()
                        .left(first_guide + ui_size * level as f32)
                        .top(Pixels::ZERO)
                        .w(fixed::HAIRLINE)
                        .h_full()
                        .bg(colors.border)
                }))
                .child(
                    div()
                        .w(slot_width)
                        .mr(leading_gap)
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when_some(self.leading, |slot, leading| slot.child(leading)),
                );
        } else if let Some(leading) = self.leading {
            row = row.child(
                div()
                    .mr(leading_gap)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(leading),
            );
        }

        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .flex()
                .items_center()
                .gap(scale::S6)
                .children(self.content),
        );

        if !self.trailing.is_empty() {
            row = row.child(
                div()
                    .ml(scale::S6)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(scale::S6)
                    .children(self.trailing),
            );
        }

        row
    }
}

/// 树行主文本：占用剩余宽度，并在空间不足时以省略号截断。
///
/// 截断必须设置在直接承载文本的元素上；
/// 仅限制外层树行的溢出不会为内部文本生成省略号。
pub fn tree_row_label(element: impl IntoElement) -> Div {
    div().flex_1().min_w_0().truncate().child(element)
}

/// 树节点行：在通用行框架中组合层级引导线、文件图标和节点内容。
pub struct TreeNodeRow {
    depth: usize,
    path: PathBuf,
    is_dir: bool,
    expanded: bool,
    content: AnyElement,
    trailing: Vec<AnyElement>,
}

impl TreeNodeRow {
    pub fn new(
        depth: usize,
        path: &Path,
        is_dir: bool,
        expanded: bool,
        content: impl IntoElement,
    ) -> Self {
        Self {
            depth,
            path: path.to_path_buf(),
            is_dir,
            expanded,
            content: content.into_any_element(),
            trailing: Vec::new(),
        }
    }

    /// 添加一个行尾插槽；多个插槽由通用行框架统一按间距排列。
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    /// 将文件树节点组装为通用树行框架。
    pub fn frame(self) -> TreeRowFrame {
        let path = if self.is_dir {
            FileIcons::get_folder_icon(self.expanded, &self.path)
        } else {
            FileIcons::get_icon(&self.path)
        };
        let mut frame = TreeRowFrame::default()
            .tree_depth(self.depth)
            .content(self.content)
            .leading_icon(div().child(SvgIcon::new(path)));
        for trailing in self.trailing {
            frame = frame.trailing(trailing);
        }
        frame
    }
}

/// 选中框——absolute 覆盖整行，与内缩圆角行保持同圆角。
pub fn selection_border(cx: &App) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(INNER_RADIUS)
        .border_1()
        .border_color(color::current(cx).border_focused)
}

/// 树行的折叠控件；展开状态由所在面板提供。
///
/// 构建在 [`Clickable`] 之上：外层使用紧凑热区扩大可点击范围并保留父行悬停，内层折叠图标保持 `window.rem_size()`，与树形图标体系对齐。
#[derive(IntoElement)]
pub struct TreeDisclosure {
    base: Clickable,
    expanded: bool,
}

impl TreeDisclosure {
    pub fn new(
        id: impl Into<ElementId>,
        expanded: bool,
        on_toggle: impl Fn(&mut App) + 'static,
    ) -> Self {
        Self {
            base: Clickable::new(id).on_click(move |_, _, cx| on_toggle(cx)),
            expanded,
        }
    }
}

impl RenderOnce for TreeDisclosure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (label, icon) = if self.expanded {
            ("折叠", "icons/chevron_down.svg")
        } else {
            ("展开", "icons/chevron_right.svg")
        };

        self.base
            .tooltip(TooltipSpec::from_lines([label]))
            .render_compact_target(window, cx)
            .role(Role::Button)
            .aria_label(label)
            .aria_expanded(self.expanded)
            .child(SvgIcon::new(icon))
    }
}

#[cfg(test)]
#[path = "tests/tree_tests.rs"]
mod tests;
