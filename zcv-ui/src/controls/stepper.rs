use std::{rc::Rc, sync::Arc};

use gpui::{
    App, Context, ElementId, FocusHandle, IntoElement, Render, SharedString, Subscription, Window,
    div, prelude::*,
};
use zcv_theme::{color, scale, typography};

use crate::{Button, ButtonSize, EditorFactory, ErasedEditor, Surface};
use zcv_i18n::fmt;

type SubmitAction = Rc<dyn Fn(&str, &mut Window, &mut App) -> Result<(), SharedString>>;

type StepAction = Rc<dyn Fn(&str, &mut Window, &mut App) -> Result<(), SharedString>>;
type ButtonAction = Box<dyn Fn(&mut Window, &mut App)>;

/// 将数值和加减按钮组合为一个控件，支持鼠标和键盘操作。
///
/// 调用方持有数值，负责单位、步长、边界和实际更新。每次激活按钮只请求一次调整。
/// 没有配置回调的方向显示为禁用，并从键盘焦点顺序中跳过。
#[derive(IntoElement)]
pub struct Stepper {
    id: ElementId,
    label: SharedString,
    value: SharedString,
    decrease: Option<StepAction>,
    increase: Option<StepAction>,
    input: Option<(SharedString, SubmitAction)>,
}

impl Stepper {
    /// 创建数值步进器。为每个步进器提供在所在作用域内唯一的 `id`。
    ///
    /// `label` 用于生成加减按钮的悬停提示。
    /// `value` 是显示文本，需要时包含单位，例如 `"1000 ms"`。
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value: value.into(),
            decrease: None,
            increase: None,
            input: None,
        }
    }

    /// 提供无单位的编辑值与提交处理；调用方负责解析、范围校验和实际写入。
    pub fn on_submit(
        mut self,
        value: impl Into<SharedString>,
        submit: impl Fn(&str, &mut Window, &mut App) -> Result<(), SharedString> + 'static,
    ) -> Self {
        self.input = Some((value.into(), Rc::new(submit)));
        self
    }

    /// 请求减小数值；回调接收正在编辑的草稿，未编辑时接收当前原始值。
    pub fn on_decrease(
        mut self,
        action: impl Fn(&str, &mut Window, &mut App) -> Result<(), SharedString> + 'static,
    ) -> Self {
        self.decrease = Some(Rc::new(action));
        self
    }

    /// 请求增大数值；成功后结束草稿，校验失败时保留草稿并显示错误。
    pub fn on_increase(
        mut self,
        action: impl Fn(&str, &mut Window, &mut App) -> Result<(), SharedString> + 'static,
    ) -> Self {
        self.increase = Some(Rc::new(action));
        self
    }
}

impl RenderOnce for Stepper {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (input, submit) = self.input.map_or_else(
            || (self.value.clone(), None),
            |(value, submit)| (value, Some(submit)),
        );
        let state = window.with_id(self.id.clone(), |window| {
            window.use_keyed_state("stepper-input", cx, |_, _| StepperInput {
                display: self.value.clone(),
                value: input.clone(),
                submit: submit.clone(),
                draft: None,
                error: None,
            })
        });
        state.update(cx, |state, _| {
            state.display = self.value;
            state.value = input;
            if submit.is_none() {
                state.draft = None;
                state.error = None;
            }
            state.submit = submit;
        });
        let state_for_outside = state.clone();
        Surface::inline(cx)
            .control_box()
            .id(self.id)
            .debug_selector(|| "stepper".into())
            .on_mouse_down_out(move |_, window, cx| {
                state_for_outside.update(cx, |input, cx| input.commit(false, window, cx));
            })
            .flex()
            .flex_none()
            .items_center()
            .child(step_button(
                "decrease",
                "icons/dash.svg",
                fmt::ui::stepper_decrease(cx, &self.label),
                step_action(self.decrease, state.clone()),
            ))
            .child(state.clone())
            .child(step_button(
                "increase",
                "icons/plus.svg",
                fmt::ui::stepper_increase(cx, &self.label),
                step_action(self.increase, state.clone()),
            ))
    }
}

fn step_action(
    action: Option<StepAction>,
    input: gpui::Entity<StepperInput>,
) -> Option<ButtonAction> {
    action.map(|action| {
        Box::new(move |window: &mut Window, cx: &mut App| {
            input.update(cx, |input, cx| {
                let text = input
                    .draft
                    .as_ref()
                    .map_or_else(|| input.value.to_string(), |draft| draft.editor.text(cx));
                match action(&text, window, cx) {
                    Ok(()) => input.finish(true, window, cx),
                    Err(error) => {
                        input.error = Some(error);
                        cx.notify();
                    }
                }
            });
        }) as ButtonAction
    })
}

struct InputDraft {
    editor: Arc<dyn ErasedEditor>,
    origin: Option<FocusHandle>,
    _blur: Subscription,
    _edited: Subscription,
}

struct StepperInput {
    display: SharedString,
    value: SharedString,
    submit: Option<SubmitAction>,
    draft: Option<InputDraft>,
    error: Option<SharedString>,
}

impl StepperInput {
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = EditorFactory::create(cx);
        editor.set_text(&self.value, cx);
        editor.select_all(window, cx);
        let focus = editor.focus_handle(cx);
        let origin = window.focused(cx);
        let blur = cx.on_blur(&focus, window, |this, window, cx| {
            this.commit(false, window, cx);
        });
        let weak = cx.weak_entity();
        let edited = editor.subscribe(
            Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.error = None;
                    cx.notify();
                });
            }),
            window,
            cx,
        );
        self.draft = Some(InputDraft {
            editor,
            origin,
            _blur: blur,
            _edited: edited,
        });
        self.error = None;
        window.focus(&focus, cx);
        cx.notify();
    }

    fn commit(&mut self, restore_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else {
            return;
        };
        let text = draft.editor.text(cx);
        match self.submit.as_ref().expect("可编辑步进器必须有提交回调")(
            &text, window, cx,
        ) {
            Ok(()) => self.finish(restore_focus, window, cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn finish(&mut self, restore_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft.take();
        self.error = None;
        if restore_focus && let Some(origin) = draft.and_then(|draft| draft.origin) {
            window.focus(&origin, cx);
        }
        cx.notify();
    }
}

impl Render for StepperInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let value = if let Some(draft) = &self.draft {
            div()
                .id("input")
                .debug_selector(|| "stepper-input".into())
                .w(scale::structural(64.0))
                .px(scale::S4)
                .on_action(cx.listener(|this, _: &zcv_actions::Cancel, window, cx| {
                    this.finish(true, window, cx);
                }))
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" => this.commit(true, window, cx),
                        "escape" => this.finish(true, window, cx),
                        _ => return,
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }))
                .child(draft.editor.render())
                .into_any_element()
        } else if self.submit.is_some() {
            div()
                .debug_selector(|| "stepper-value".into())
                .child(
                    Button::text("value", self.display.to_string(), ButtonSize::Compact)
                        .micro_radius()
                        .color(color::current(cx).text)
                        .label(zcv_i18n::t(cx, zcv_i18n::key::ui::STEPPER_INPUT_NUMBER))
                        .keyboard_focusable()
                        .on_click(cx.listener(|this, _, window, cx| this.begin(window, cx))),
                )
                .into_any_element()
        } else {
            div()
                .min_w(scale::S32)
                .px(scale::S2)
                .text_center()
                .text_size(_window.rem_size())
                .line_height(typography::ui_line_at(_window.rem_size(), cx))
                .text_color(color::current(cx).text)
                .whitespace_nowrap()
                .child(self.display.clone())
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(value)
            .when_some(self.error.clone(), |element, error| {
                element.child(
                    div()
                        .debug_selector(|| "stepper-error".into())
                        .text_color(color::current(cx).status_error)
                        .text_size(typography::ui_sm(_window.rem_size()))
                        .child(error),
                )
            })
    }
}

fn step_button(
    id: &'static str,
    icon: &'static str,
    label: String,
    action: Option<ButtonAction>,
) -> impl IntoElement {
    let button = Button::icon(id, icon, ButtonSize::Compact)
        .micro_radius()
        .label(label)
        .keyboard_focusable();
    let button = match action {
        Some(action) => button.on_click(move |_, window, cx| action(window, cx)),
        None => button.disabled(true),
    };
    div()
        .debug_selector(move || format!("stepper-{id}"))
        .child(button)
}

#[cfg(test)]
#[path = "tests/stepper_tests.rs"]
mod tests;
