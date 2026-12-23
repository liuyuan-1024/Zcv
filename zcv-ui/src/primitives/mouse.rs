//! 普通元素与自绘热区的鼠标事件传播规则。

use gpui::{
    App, ClickEvent, DispatchPhase, Hitbox, InteractiveElement, MouseButton, MouseDownEvent,
    StatefulInteractiveElement, Window,
};

/// 让自定义行、标签和按钮在原有热区内消费操作，保留父级悬停和滚动。
pub trait MouseInteraction: InteractiveElement {
    /// 在按下时选择、聚焦或准备拖拽。
    fn on_primary_press(
        self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            handler(event, window, cx);
        })
    }

    /// 在右键按下时打开菜单，焦点由菜单调用方管理。
    fn on_context_press(
        self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_mouse_down(MouseButton::Right, move |event, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
            handler(event, window, cx);
        })
    }

    /// 只在完整点击后执行操作，按下时即隔离父级选择与拖拽。
    fn on_action_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self
    where
        Self: StatefulInteractiveElement,
    {
        self.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                handler(event, window, cx);
            })
    }
}

impl<T: InteractiveElement> MouseInteraction for T {}

/// 自绘热区在绘制阶段注册。按事件位置检查裁剪和遮挡，避免键盘输入暂时隐藏悬停时漏掉按下。
pub fn on_hitbox_press(
    hitbox: Hitbox,
    window: &mut Window,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) {
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && hitbox.is_hovered_at(event.position, window)
        {
            cx.stop_propagation();
            handler(event, window, cx);
        }
    });
}
