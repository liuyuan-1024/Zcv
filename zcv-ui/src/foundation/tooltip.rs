//! Tooltip —— 悬停提示视图。
//!
//! 单一实现，供 Button、SvgIcon、Checkbox 等组件复用。
//! 快捷键按绑定的 `Action` 在渲染期直接从 GPUI 键位表实时解析，调用方无需手动查表或传 `cx`。
//! 悬停延迟与触发由 gpui 的 `div.tooltip()` 机制承担，这里只负责气泡视觉。

use std::rc::Rc;

use gpui::{Action, AnyView, App, Context, Render, Window, div, prelude::*};
use zcv_theme::{color, scale, typography};

use crate::{INNER_INSET, Shortcut, Surface, TextSize};

/// 构造提示气泡视图（多行内容 + 可选快捷键关联动作）。
fn tooltip_view(
    cx: &mut App,
    lines: Vec<String>,
    shortcut_action: Option<Rc<dyn Action>>,
) -> AnyView {
    cx.new(|_| TooltipView {
        lines,
        shortcut_action,
    })
    .into()
}

/// Tooltip 规格：多行内容与可选快捷键关联动作。
///
/// `from_lines` 是通用的多行构造入口；Tooltip 负责按内容宽度换行，行数由调用方决定。
///
/// 组件持有规格（而非视图），悬停时才构建气泡 Entity；
/// 快捷键在渲染时从 `cx.key_bindings()` 实时解析，保证始终与当前 keymap 一致。
#[derive(Clone, Default)]
pub struct TooltipSpec {
    lines: Vec<String>,
    shortcut_action: Option<Rc<dyn Action>>,
}

impl TooltipSpec {
    pub fn from_lines<I, S>(lines: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            lines: lines.into_iter().map(Into::into).collect(),
            shortcut_action: None,
        }
    }

    /// 替换提示文本行，同时保留已绑定的快捷键动作。
    pub(crate) fn with_lines<I, S>(mut self, lines: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.lines = lines.into_iter().map(Into::into).collect();
        self
    }

    /// 绑定关联动作：用于实时查询快捷键；若尚未设置文本行，渲染期按当前语言回退到命令声明的默认标题。
    pub(crate) fn with_action(mut self, action: Rc<dyn Action>) -> Self {
        self.shortcut_action = Some(action);
        self
    }

    fn fallback_title_key(&self) -> Option<zcv_i18n::TextKey> {
        if !self.lines.is_empty() {
            return None;
        }
        self.shortcut_action
            .as_deref()
            .and_then(zcv_actions::command_title_key)
    }

    /// 是否包含任何可见提示内容（无文案且无有效快捷键绑定时不挂 tooltip）。
    pub(crate) fn has_content(&self, cx: &App) -> bool {
        !self.lines.is_empty()
            || self.fallback_title_key().is_some()
            || self
                .shortcut_action
                .as_deref()
                .and_then(|action| zcv_keymap::display_shortcut(action, cx))
                .is_some()
    }

    /// 构造悬停气泡视图闭包；无可见内容时返回 None。
    pub fn build(&self, cx: &App) -> Option<impl Fn(&mut Window, &mut App) -> AnyView + 'static> {
        if !self.has_content(cx) {
            return None;
        }
        let lines = self.lines.clone();
        let shortcut_action = self.shortcut_action.clone();
        Some(move |_: &mut Window, cx: &mut App| {
            tooltip_view(cx, lines.clone(), shortcut_action.clone())
        })
    }
}

/// 提示气泡。
struct TooltipView {
    lines: Vec<String>,
    shortcut_action: Option<Rc<dyn Action>>,
}

impl Render for TooltipView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div().flex().flex_col().items_start().gap(scale::S2);
        let fallback = if self.lines.is_empty() {
            self.shortcut_action
                .as_deref()
                .and_then(zcv_actions::command_title_key)
                .map(|key| zcv_i18n::t(cx, key))
        } else {
            None
        };
        let has_text = !self.lines.is_empty() || fallback.is_some();
        for line in &self.lines {
            content = content.child(
                div()
                    // 限制气泡宽度，让长文本自然换行；
                    // 每行也可以自行包含换行符。
                    .max_w(scale::structural(480.0))
                    .text_color(color::current(cx).text)
                    .child(line.clone()),
            );
        }
        if let Some(title) = fallback {
            content = content.child(
                div()
                    .max_w(scale::structural(480.0))
                    .text_color(color::current(cx).text)
                    .child(title),
            );
        }

        let (font_size, line_height) = TextSize::Sm.resolve(window.rem_size(), cx);
        let mut popup = Surface::tooltip(cx)
            .control_shell()
            .px(scale::S6)
            .py(INNER_INSET)
            .flex()
            .items_center()
            .gap(scale::S6)
            // 浮动层挂在 window 层，不在根元素树内：
            // 字体、次级字号与对应安全行高显式从窗口基准派生。
            .font(typography::ui_font())
            .text_size(font_size)
            .line_height(line_height)
            // test cfg 下注册 debug bounds，供 hover 测试断言气泡出现。
            .debug_selector(|| "tooltip-view".into());
        if has_text {
            popup = popup.child(content);
        }
        if let Some(shortcut) = self
            .shortcut_action
            .as_deref()
            .and_then(|action| zcv_keymap::display_shortcut(action, cx))
        {
            popup = popup.child(Shortcut::new(shortcut));
        }

        // 外层 div(.p) 提供与光标之间的间距，防止气泡被鼠标遮挡。
        div().p(scale::S6).child(popup)
    }
}

#[cfg(test)]
#[path = "tests/tooltip_tests.rs"]
mod tests;
