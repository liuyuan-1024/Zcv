//! 替换输入框：通用输入框外壳 + 替换操作按钮的组合。
//!
//! 外部插槽固定插入「替换当前匹配」与「替换全部匹配」两个按钮。

use std::rc::Rc;

use gpui::{AnyElement, App, SharedString, Window, prelude::*};
use zcv_actions::{ReplaceAll, ReplaceNext};
use zcv_i18n::{key, t};
use zcv_ui::{Button, ButtonSize, InputShell};

/// 替换动作回调。
type ActionHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// 替换输入框。
#[derive(IntoElement)]
pub(crate) struct ReplaceInput {
    id_prefix: SharedString,
    input: AnyElement,
    replace: Option<ActionHandler>,
    replace_all: Option<ActionHandler>,
}

impl ReplaceInput {
    /// `id_prefix` 保证同屏多个替换输入框的元素 id 不冲突（如 `"buffer-replace"`）。
    pub(crate) fn new(id_prefix: impl Into<SharedString>, input: impl Into<AnyElement>) -> Self {
        Self {
            id_prefix: id_prefix.into(),
            input: input.into(),
            replace: None,
            replace_all: None,
        }
    }

    /// 替换当前匹配（并前进到下一个匹配）。
    pub(crate) fn on_replace(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.replace = Some(Rc::new(handler));
        self
    }

    /// 替换全部匹配。
    pub(crate) fn on_replace_all(
        mut self,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.replace_all = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ReplaceInput {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let prefix = self.id_prefix.as_ref();
        let mut shell = InputShell::new(self.input);
        if let Some(replace) = self.replace {
            shell = shell.external(
                Button::icon(
                    format!("{prefix}-replace"),
                    "icons/replace_next.svg",
                    ButtonSize::Compact,
                )
                .label(t(cx, key::find::REPLACE))
                .on_action_click(ReplaceNext, move |_, window, cx| replace(window, cx)),
            );
        }
        if let Some(replace_all) = self.replace_all {
            shell = shell.external(
                Button::icon(
                    format!("{prefix}-replace-all"),
                    "icons/replace_all.svg",
                    ButtonSize::Compact,
                )
                .label(t(cx, key::find::REPLACE_ALL))
                .on_action_click(ReplaceAll, move |_, window, cx| replace_all(window, cx)),
            );
        }
        shell
    }
}
