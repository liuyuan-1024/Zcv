//! 锚定菜单的部署生命周期，供右键菜单、下拉菜单和窗口内应用菜单共用。

use gpui::{
    Context, DismissEvent, Div, Entity, FocusHandle, Focusable, Pixels, Point, Subscription, Window,
};

use crate::{ContextMenu, OverlayAnchor, OverlayOutside, PopoverHost, PopoverLayer, overlay};

use super::overlay::OutsideHandler;

pub struct ContextMenuHost {
    host: PopoverHost,
    deployed: Option<DeployedMenu>,
}

struct DeployedMenu {
    menu: Entity<ContextMenu>,
    anchor: OverlayAnchor,
    _subscription: Subscription,
}

impl DeployedMenu {
    fn mount(&self, window: &Window, min_width: Option<Pixels>, outside: OverlayOutside) -> Div {
        let mut mounted = overlay(window).anchor(self.anchor).outside(outside);
        if let Some(width) = min_width {
            mounted = mounted.min_width(width);
        }
        mounted.child(self.menu.clone())
    }
}

impl ContextMenuHost {
    /// 创建独立的菜单浮层域。
    pub fn new(owner_focus: FocusHandle) -> Self {
        Self::in_layer(owner_focus, PopoverLayer::default())
    }

    pub fn in_layer(owner_focus: FocusHandle, layer: PopoverLayer) -> Self {
        Self {
            host: PopoverHost::new(owner_focus, layer),
            deployed: None,
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.host.focus_handle()
    }

    pub fn is_open(&self) -> bool {
        self.host.is_open()
    }

    pub fn menu(&self) -> Option<&Entity<ContextMenu>> {
        self.active_menu().map(|deployed| &deployed.menu)
    }

    fn active_menu(&self) -> Option<&DeployedMenu> {
        self.deployed.as_ref().filter(|_| self.is_open())
    }

    /// 部署或替换菜单。换面保留首次打开时记录的焦点归还目标。
    pub fn deploy<V: 'static>(
        &mut self,
        menu: Entity<ContextMenu>,
        anchor: OverlayAnchor,
        on_dismiss: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let menu_focus = menu.focus_handle(cx);
        let subscription = cx.subscribe_in(
            &menu,
            window,
            move |view, _, _: &DismissEvent, window, cx| {
                on_dismiss(view, window, cx);
            },
        );
        // 先撤旧订阅，避免焦点转移时旧菜单的失焦事件关闭新菜单。
        self.deployed = Some(DeployedMenu {
            menu,
            anchor,
            _subscription: subscription,
        });
        self.host.open(menu_focus.clone(), menu_focus, window, cx);
        cx.notify();
    }

    pub fn deploy_at_position<V: 'static>(
        &mut self,
        menu: Entity<ContextMenu>,
        position: Point<Pixels>,
        on_dismiss: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.deploy(
            menu,
            OverlayAnchor::AtPosition(position),
            on_dismiss,
            window,
            cx,
        );
    }

    pub fn dismiss<V: 'static>(&mut self, window: &mut Window, cx: &mut Context<V>) {
        if self.deployed.take().is_some() {
            self.host.dismiss(window, cx);
            cx.notify();
        }
    }

    /// 右键菜单沿用建议宽度，外部点击交给下层继续处理。
    pub fn render_right_click(&self, window: &Window) -> Option<Div> {
        self.mount_dismissible(
            window,
            Some(ContextMenu::SUGGESTED_WIDTH),
            OverlayOutside::Passthrough,
        )
    }

    pub(super) fn render_dropdown(&self, window: &Window) -> Option<Div> {
        self.mount_dismissible(window, None, OverlayOutside::Intercept)
    }

    fn mount_dismissible(
        &self,
        window: &Window,
        min_width: Option<Pixels>,
        outside: fn(OutsideHandler) -> OverlayOutside,
    ) -> Option<Div> {
        let deployed = self.active_menu()?;
        let menu = deployed.menu.downgrade();
        let on_dismiss = outside(Box::new(move |_, _, cx| {
            // 穿透点击可能部署另一份菜单。关闭事件只发给收到外部点击的面板。
            if let Some(menu) = menu.upgrade() {
                menu.update(cx, |_, cx| cx.emit(DismissEvent));
            }
        }));
        Some(deployed.mount(window, min_width, on_dismiss))
    }

    pub fn mount(
        &self,
        window: &Window,
        min_width: Option<Pixels>,
        outside: OverlayOutside,
    ) -> Option<Div> {
        Some(self.active_menu()?.mount(window, min_width, outside))
    }
}
