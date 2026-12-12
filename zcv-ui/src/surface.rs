//! 语义容器表面：将容器层级（背景、边框、阴影）与同心几何（内边距 + 派生外圆角）正交组合。
//!
//! 调用方按层级初始化 [`Surface`]，按需覆写背景或边框色，再通过几何终结方法（[`Surface::nested`] / [`Surface::nested_xy`] / [`Surface::shell`]）一次性生成 [`Div`]，避免各组件重复拼装样式或先设默认再覆写。

use gpui::{AbsoluteLength, App, BoxShadow, DefiniteLength, Div, Rgba, div, prelude::*, rgba};
use zcv_theme::{color, radius, shadow};

/// 语义容器构建器。
pub struct Surface {
    bg: Rgba,
    border_color: Rgba,
    shadow: Option<Vec<BoxShadow>>,
}

impl Surface {
    /// 内联容器（L1）：`InputShell`、`Stepper`、内联操作条等无阴影容器。
    pub fn inline(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.panel_background,
            border_color: colors.border,
            shadow: None,
        }
    }

    /// 轻提示浮层（L2）：`Tooltip` 等轻浮层。
    pub fn tooltip(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.elevated_surface_background,
            border_color: colors.border,
            shadow: Some(shadow::light(cx)),
        }
    }

    /// 交互浮层（L3）：`ContextMenu`、`DropdownMenu`、`PopoverHost` 等。
    pub fn floating(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.elevated_surface_background,
            border_color: colors.border,
            shadow: Some(shadow::medium(cx)),
        }
    }

    /// 模态与高优先级浮层（L4）：`QuickAccess`、`Confirm`、`Toast` 等。
    pub fn modal(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.elevated_surface_background,
            border_color: colors.border,
            shadow: Some(shadow::heavy(cx)),
        }
    }

    /// 覆盖默认背景色（如编辑区内的内联工具条采用编辑区底色）。
    pub fn bg(mut self, bg: Rgba) -> Self {
        self.bg = bg;
        self
    }

    /// 使用透明背景（复用宿主背景，仅绘制同心边框与圆角）。
    pub fn transparent_bg(mut self) -> Self {
        self.bg = rgba(0);
        self
    }

    /// 覆盖默认边框色（如 `Toast` 按消息级别着色）。
    pub fn border_color(mut self, border_color: Rgba) -> Self {
        self.border_color = border_color;
        self
    }

    /// 统一内边距的同心容器：同时应用 `p(padding)` 与 `radius::outer(inner_radius, padding)`。
    pub fn nested(self, inner_radius: AbsoluteLength, padding: DefiniteLength) -> Div {
        self.finish()
            .p(padding)
            .rounded(radius::outer(inner_radius, padding))
    }

    /// 纵横独立内边距的同心容器：以纵向内边距推导外圆角（如 `Tooltip`、`InputShell`）。
    pub fn nested_xy(
        self,
        inner_radius: AbsoluteLength,
        padding_x: DefiniteLength,
        padding_y: DefiniteLength,
    ) -> Div {
        self.finish()
            .px(padding_x)
            .py(padding_y)
            .rounded(radius::outer(inner_radius, padding_y))
    }

    /// 多分区裁剪外壳：不添加统一内边距，应用外圆角并裁剪溢出（如 `PopoverHost`、`QuickAccess`）。
    pub fn shell(self, outer_radius: AbsoluteLength) -> Div {
        self.finish().rounded(outer_radius).overflow_hidden()
    }

    fn finish(self) -> Div {
        let mut element = div().bg(self.bg).border_1().border_color(self.border_color);
        if let Some(shadow) = self.shadow {
            element = element.shadow(shadow);
        }
        element
    }
}
