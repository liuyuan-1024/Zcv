//! 锚定浮层的会话：开合、互斥与焦点归还。
//!
//! 呈现（定位、窗口收缩、点击外部关闭）由 overlay 原语承担，内容外观由各内容组件自带。

use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

use gpui::{App, EntityId, FocusHandle, MouseDownEvent, WeakFocusHandle, Window};

/// 浮层身份：同身份重复打开 = 关闭（toggle 语义）。
#[derive(Clone, Copy, PartialEq, Eq)]
struct OverlayId(usize);

impl OverlayId {
    fn next() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// 同一浮层域的所有浮层共享一个活动会话；其他窗口拥有独立实例。
#[derive(Clone, Default)]
pub struct PopoverLayer {
    active: Rc<RefCell<Option<ActiveOverlay>>>,
}

struct ActiveOverlay {
    id: OverlayId,
    owner: EntityId,
    focus_scope: FocusHandle,
    previous_focus: Option<WeakFocusHandle>,
}

impl ActiveOverlay {
    fn restore_focus(self, window: &mut Window, cx: &mut App) {
        if self.focus_scope.contains_focused(window, cx)
            && let Some(previous) = self.previous_focus.and_then(|focus| focus.upgrade())
        {
            window.focus(&previous, cx);
        }
    }
}

impl PopoverLayer {
    fn activate(
        &self,
        id: OverlayId,
        owner: EntityId,
        focus_scope: FocusHandle,
        previous_focus: Option<WeakFocusHandle>,
        cx: &mut App,
    ) {
        let previous_owner = {
            let mut active = self.active.borrow_mut();
            let previous = active.take();
            let previous_owner = previous.as_ref().map(|current| current.owner);
            let previous_focus = previous.map_or(previous_focus, |current| current.previous_focus);
            *active = Some(ActiveOverlay {
                id,
                owner,
                focus_scope,
                previous_focus,
            });
            previous_owner
        };
        if let Some(previous_owner) = previous_owner
            && previous_owner != owner
        {
            cx.notify(previous_owner);
        }
        cx.notify(owner);
    }

    fn is_open(&self, id: OverlayId) -> bool {
        self.active
            .borrow()
            .as_ref()
            .is_some_and(|active| active.id == id)
    }

    fn dismiss(&self, id: OverlayId) -> Option<ActiveOverlay> {
        let mut active = self.active.borrow_mut();
        if active.as_ref().is_some_and(|current| current.id == id) {
            active.take()
        } else {
            None
        }
    }

    fn dismiss_and_restore(&self, id: OverlayId, window: &mut Window, cx: &mut App) {
        if let Some(active) = self.dismiss(id) {
            let owner = active.owner;
            active.restore_focus(window, cx);
            cx.notify(owner);
        }
    }
}

/// 浮层会话外壳；调用方负责内容和目标焦点。
pub struct PopoverHost {
    id: OverlayId,
    owner: EntityId,
    focus: FocusHandle,
    layer: PopoverLayer,
}

impl PopoverHost {
    pub fn new(focus: FocusHandle, owner: EntityId, layer: PopoverLayer) -> Self {
        Self {
            id: OverlayId::next(),
            owner,
            focus,
            layer,
        }
    }

    pub fn is_open(&self) -> bool {
        self.layer.is_open(self.id)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// 聚焦常驻入口；重复聚焦不覆盖本次交互的归还目标。
    pub fn activate(&self, window: &mut Window, cx: &mut App) {
        let previous = window.focused(cx).map(|focus| focus.downgrade());
        self.layer
            .activate(self.id, self.owner, self.focus.clone(), previous, cx);
    }

    /// 焦点已转移到其他目标时，仅结束本入口在浮层会话中的登记。
    pub fn clear(&self) {
        self.layer.dismiss(self.id);
    }

    pub fn dismiss(&self, window: &mut Window, cx: &mut App) {
        self.layer.dismiss_and_restore(self.id, window, cx);
    }

    /// 打开浮层或切换面板，并把焦点移入当前内容。
    ///
    /// deferred 弹层的焦点不挂在宿主元素的焦点域下，焦点域必须跟随当前浮层内容；焦点归还目标保持打开时记录的那个。
    pub(crate) fn open(
        &self,
        focus_scope: FocusHandle,
        focus_target: FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) {
        let previous_focus = window.focused(cx).map(|focus| focus.downgrade());
        self.layer
            .activate(self.id, self.owner, focus_scope, previous_focus, cx);
        window.focus(&focus_target, cx);
    }

    /// 打开时聚焦目标；关闭时把焦点还给发起位置。
    pub fn toggle(
        &self,
        focus_scope: FocusHandle,
        focus_target: FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.is_open() {
            self.dismiss(window, cx);
        } else {
            self.open(focus_scope, focus_target, window, cx);
        }
    }

    /// 供无需更新内容状态的浮层在点击外部时关闭当前会话。
    pub(crate) fn dismiss_on_mouse_down(
        &self,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + use<> {
        let id = self.id;
        let layer = self.layer.clone();
        move |_, window, cx| layer.dismiss_and_restore(id, window, cx)
    }
}

impl Drop for PopoverHost {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
#[path = "tests/popover_host_tests.rs"]
mod tests;
