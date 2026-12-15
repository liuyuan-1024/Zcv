//! `FocusTrap` —— 封闭键盘焦点作用域（Focus Trap）。
//!
//! 浮层、模态确认框与弹出面板通过 `FocusTrap` 界定自身的 `Tab` / `Shift+Tab` 循环边界：
//! 子树内所有使用 `keyboard_focus` 的控件（`Button`、`Checkbox`、`Switch`、`Stepper` 等）在布局阶段按视觉顺序自动登记其 `FocusHandle`；
//! 按 `Tab` 时直接在有序表内取模切换，不经由全窗口 `window.focus_next`，因此不会逃逸到状态栏或主编辑区，也不会触发短暂失焦。

use std::{cell::RefCell, rc::Rc};

use core::panic::Location;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId, InspectorElementId,
    IntoElement, KeyDownEvent, LayoutId, Modifiers, Pixels, RenderOnce, ViewElement, Window, div,
    prelude::*,
};

type FocusStopList = Rc<RefCell<Vec<FocusHandle>>>;

thread_local! {
    static ACTIVE_TRAP_STOPS: RefCell<Vec<FocusStopList>> = const { RefCell::new(Vec::new()) };
}

/// 将控件的 `FocusHandle` 登记到当前最内层的 `FocusTrap`（若存在）。
pub(crate) fn register_focus_stop(handle: &FocusHandle) {
    ACTIVE_TRAP_STOPS.with(|stack| {
        if let Some(stops) = stack.borrow().last() {
            stops.borrow_mut().push(handle.clone());
        }
    });
}

struct ActiveTrapGuard;

impl Drop for ActiveTrapGuard {
    fn drop(&mut self) {
        ACTIVE_TRAP_STOPS.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

/// 封闭键盘焦点作用域容器。
pub struct FocusTrap {
    id: ElementId,
    focus: FocusHandle,
    arrow_navigation: bool,
    auto_focus_first: bool,
    child: AnyElement,
}

impl FocusTrap {
    pub fn new(id: impl Into<ElementId>, focus: FocusHandle, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            focus,
            arrow_navigation: false,
            auto_focus_first: false,
            child: child.into_any_element(),
        }
    }

    /// 是否同时允许 `Left` / `Right` 方向键在作用域内循环切换焦点（适用于按钮组 / 确认框）。
    pub fn arrow_navigation(mut self, enabled: bool) -> Self {
        self.arrow_navigation = enabled;
        self
    }

    /// 当作用域根节点获得焦点时，自动将焦点落到作用域内第一个可聚焦控件上。
    pub fn auto_focus_first(mut self, enabled: bool) -> Self {
        self.auto_focus_first = enabled;
        self
    }
}

impl IntoElement for FocusTrap {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for FocusTrap {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stops = window
            .use_keyed_state((self.id.clone(), "focus-trap-stops"), cx, |_, _| {
                Rc::new(RefCell::new(Vec::<FocusHandle>::new()))
            })
            .read(cx)
            .clone();
        let stops_for_keys = Rc::clone(&stops);
        let arrow_navigation = self.arrow_navigation;

        div()
            .id(self.id)
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let stroke = &event.keystroke;
                let direction = match stroke.key.as_str() {
                    "tab"
                        if matches!(
                            stroke.modifiers,
                            Modifiers {
                                control: false,
                                alt: false,
                                platform: false,
                                function: false,
                                ..
                            }
                        ) =>
                    {
                        Some(!stroke.modifiers.shift)
                    }
                    "right" if arrow_navigation && !stroke.modifiers.modified() => Some(true),
                    "left" if arrow_navigation && !stroke.modifiers.modified() => Some(false),
                    _ => None,
                };
                let Some(forward) = direction else {
                    return;
                };
                let stops = stops_for_keys.borrow();
                if stops.is_empty() {
                    return;
                }
                let next_index = match stops.iter().position(|handle| handle.is_focused(window)) {
                    Some(index) if forward => (index + 1) % stops.len(),
                    Some(index) => (index + stops.len() - 1) % stops.len(),
                    None if forward => 0,
                    None => stops.len() - 1,
                };
                window.focus(&stops[next_index], cx);
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(FocusTrapCollector {
                stops,
                focus: self.focus,
                auto_focus_first: self.auto_focus_first,
                child: self.child,
            })
    }
}

struct FocusTrapCollector {
    stops: FocusStopList,
    focus: FocusHandle,
    auto_focus_first: bool,
    child: AnyElement,
}

impl IntoElement for FocusTrapCollector {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for FocusTrapCollector {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.stops.borrow_mut().clear();
        ACTIVE_TRAP_STOPS.with(|stack| {
            stack.borrow_mut().push(Rc::clone(&self.stops));
        });
        let _guard = ActiveTrapGuard;
        let layout_id = self.child.request_layout(window, cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if self.auto_focus_first
            && self.focus.is_focused(window)
            && let Some(first) = self.stops.borrow().first().cloned()
        {
            window.focus(&first, cx);
        }
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
