//! 通用选择器的输入、列表导航与呈现。
//!
//! Delegate 拥有候选和选中索引，Picker 统一处理输入与列表交互；
//! 确认业务决定是否发出关闭事件，宿主负责浮层及焦点生命周期。

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, DismissEvent, Div, EventEmitter, FocusHandle, ListAlignment,
    ListOffset, ListSizingBehavior, ListState, Pixels, Render, SharedString, Subscription, Window,
    div, list, prelude::*, px,
};
use zcv_actions::{MoveDown, MoveUp, picker};
use zcv_theme::{color, scale};

use super::PICKER_MAX_HEIGHT;
use crate::{
    Divider, DividerTone, EditorFactory, ErasedEditor, ErasedEditorEvent, INNER_INSET,
    MouseInteraction, OUTER_INSET, Scrollbar, content_inset,
};
use zcv_i18n::{key, t};

/// 键盘导航当前所在的区域：候选列表或固定底栏。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerSection {
    List,
    Footer(usize),
}

/// Picker 数据源接口。
///
/// 调用方实现此 trait 提供数据、匹配逻辑和行渲染。
/// `Sized` 约束来自 `render_match` 中的 `Context<Picker<Self>>`，行内交互通过它绑定到 Picker 访问 delegate。
pub trait PickerDelegate: 'static + Sized {
    fn match_count(&self) -> usize;
    fn selected_index(&self) -> usize;
    fn set_selected_index(&mut self, ix: usize);
    fn update_matches(&mut self, query: String, cx: &mut Context<Picker<Self>>);
    /// 业务决定是否发出 DismissEvent；空结果和未完成的操作可以保持选择器打开。
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>);

    /// 可选次确认（默认 Shift+Enter）；不需要双确认的选择器保持空实现。
    fn confirm_secondary(&mut self, _window: &mut Window, _cx: &mut Context<Picker<Self>>) {}

    /// 渲染第 `ix` 行。使用 `selected` 标记鼠标与键盘共享的当前项。
    ///
    /// `cx` 是 Picker 自身的 context：行内需要回调 delegate 的交互（例如删除按钮）通过 `cx.listener` 绑定到 Picker 再访问 delegate。
    fn render_match(
        &self,
        ix: usize,
        selected: bool,
        window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> AnyElement;

    fn placeholder_text(&self, cx: &App) -> SharedString {
        t(cx, key::picker::SEARCH_PLACEHOLDER).into()
    }

    fn render_empty(&self, _query: &str, cx: &App) -> Option<AnyElement> {
        Some(
            div()
                .px(scale::S8)
                .py(scale::S12)
                .text_center()
                .text_color(color::current(cx).text_placeholder)
                .child(t(cx, key::picker::NO_MATCHES))
                .into_any_element(),
        )
    }

    /// 固定底栏的动作行数量（默认 0，表示无底栏）。
    fn footer_count(&self) -> usize {
        0
    }

    /// 渲染第 `ix` 条固定底栏动作行；`selected` 标记当前键盘/鼠标高亮项。
    fn render_footer_item(
        &self,
        _ix: usize,
        _selected: bool,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        gpui::Empty.into_any_element()
    }

    /// 触发第 `ix` 条底栏动作行（鼠标点击或键盘在底栏按 Enter）。
    fn confirm_footer_item(
        &mut self,
        _ix: usize,
        _window: &mut Window,
        _cx: &mut Context<Picker<Self>>,
    ) {
    }
}

pub struct Picker<D: PickerDelegate> {
    delegate: D,
    /// 单行输入控件；由 zcv_editor::init 注入的 EditorFactory 创建。
    search_input: Arc<dyn ErasedEditor>,
    focus_handle: FocusHandle,
    width: Pixels,
    list_state: ListState,
    scrollbar: Scrollbar<ListState>,
    /// 结果测量使用的列表宽度和窗口基准字号。
    result_measurement_basis: (Pixels, Pixels),
    item_height_hint: Option<Pixels>,
    height_hint_pending: bool,
    active_section: PickerSection,
    _subscriptions: [Subscription; 2],
}

impl<D: PickerDelegate> Picker<D> {
    pub fn new(delegate: D, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let placeholder = delegate.placeholder_text(cx);
        let match_count = delegate.match_count();
        let search_input = EditorFactory::create(cx);
        search_input.set_placeholder_text(&placeholder, cx);
        let list_state = ListState::new(match_count, ListAlignment::Top, px(100.0));
        let scrollbar = Scrollbar::vertical(list_state.clone(), cx.entity_id());

        let weak = cx.weak_entity();
        let input_subscription = search_input.subscribe(
            Box::new(move |ErasedEditorEvent::Edited, _, cx| {
                let _ = weak.update(cx, |picker, cx| picker.refresh(cx));
            }),
            window,
            cx,
        );
        let locale_subscription = zcv_i18n::observe(cx, |picker, cx| {
            let placeholder = picker.delegate.placeholder_text(cx);
            picker.search_input.set_placeholder_text(&placeholder, cx);
            cx.notify();
        });
        let picker = Self {
            delegate,
            search_input,
            focus_handle: focus,
            width,
            list_state,
            scrollbar,
            result_measurement_basis: (width, window.rem_size()),
            item_height_hint: None,
            height_hint_pending: false,
            active_section: PickerSection::List,
            _subscriptions: [input_subscription, locale_subscription],
        };
        picker.scroll_to_selection();
        picker
    }

    pub fn delegate(&self) -> &D {
        &self.delegate
    }

    pub fn delegate_mut(&mut self) -> &mut D {
        &mut self.delegate
    }

    pub fn search_input(&self) -> &Arc<dyn ErasedEditor> {
        &self.search_input
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// 同步设置查询、重建匹配结果并定位选中项；打开浮层时也使用此入口。
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search_input.set_text(query, cx);
        self.refresh(cx);
    }

    /// 从唯一输入读取查询并更新匹配；异步业务完成后同样从此入口重建结果。
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.active_section = PickerSection::List;
        let query = self.search_input.text(cx);
        self.delegate.update_matches(query, cx);
        self.matches_updated(cx);
        self.scroll_to_selection();
    }

    /// 数据源更新后重建行测量并保留滚动位置，包括行数不变的更新。
    pub fn matches_updated(&mut self, cx: &mut Context<Self>) {
        self.reset_result_measurements();
        cx.notify();
    }

    fn reset_result_measurements(&self) {
        let offset = self.list_state.logical_scroll_top();
        if let Some(height) = self.item_height_hint {
            self.list_state
                .reset_with_uniform_height(self.delegate.match_count(), height);
        } else {
            self.list_state.reset(self.delegate.match_count());
        }
        self.list_state.scroll_to(offset);
    }

    fn scroll_to_selection(&self) {
        // 重建后的行尚未测量，直接使用逻辑行偏移，不能用缓存高度推算选中项的位置。
        self.list_state.scroll_to(ListOffset {
            item_ix: self.delegate.selected_index(),
            offset_in_item: Pixels::ZERO,
        });
    }

    fn cycle_section(&mut self, cx: &mut Context<Self>) {
        if self.delegate.footer_count() == 0 {
            return;
        }
        self.active_section = match self.active_section {
            PickerSection::List => PickerSection::Footer(0),
            PickerSection::Footer(_) => {
                if self.delegate.match_count() > 0 {
                    PickerSection::List
                } else {
                    PickerSection::Footer(0)
                }
            }
        };
        cx.notify();
    }

    fn step_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        match self.active_section {
            PickerSection::List => {
                let count = self.delegate.match_count();
                if count == 0 {
                    return;
                }
                let next = self
                    .delegate
                    .selected_index()
                    .wrapping_add_signed(delta.rem_euclid(count as isize))
                    % count;
                self.select_match(next, true, cx);
            }
            PickerSection::Footer(ix) => {
                let count = self.delegate.footer_count();
                if count == 0 {
                    self.active_section = PickerSection::List;
                    cx.notify();
                    return;
                }
                let current = ix.min(count - 1);
                let next = current.wrapping_add_signed(delta.rem_euclid(count as isize)) % count;
                self.active_section = PickerSection::Footer(next);
                cx.notify();
            }
        }
    }

    fn select_match(&mut self, index: usize, reveal: bool, cx: &mut Context<Self>) {
        if self.active_section == PickerSection::List
            && self.delegate.selected_index() == index
            && !reveal
        {
            return;
        }
        self.active_section = PickerSection::List;
        self.delegate.set_selected_index(index);
        if reveal {
            self.list_state.scroll_to_reveal_item(index);
        }
        cx.notify();
    }

    fn confirm_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_section {
            PickerSection::List => {
                if self.delegate.match_count() > 0 {
                    self.delegate.confirm(window, cx);
                    cx.notify();
                }
            }
            PickerSection::Footer(ix) => {
                let count = self.delegate.footer_count();
                if count > 0 {
                    self.delegate
                        .confirm_footer_item(ix.min(count - 1), window, cx);
                    cx.notify();
                }
            }
        }
    }

    fn confirm_secondary_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.delegate.match_count() > 0 {
            self.delegate.confirm_secondary(window, cx);
            cx.notify();
        }
    }

    fn controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .track_focus(&self.focus_handle)
            .key_context("Picker")
            .on_action(
                cx.listener(|this, _: &picker::SelectNext, _, cx| this.step_selection(1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &picker::SelectPrev, _, cx| this.step_selection(-1, cx)),
            )
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.step_selection(1, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.step_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &picker::Confirm, window, cx| {
                this.confirm_selection(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &picker::SecondaryConfirm, window, cx| {
                    this.confirm_secondary_selection(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &picker::CycleSection, _, cx| this.cycle_section(cx)))
            .on_action(cx.listener(|_, _: &picker::Cancel, _, cx| cx.emit(DismissEvent)))
    }

    /// 将唯一查询编辑器挂载到宿主输入区域；结果区域由 render_results 独立呈现。
    pub fn render_input(&self, cx: &mut Context<Self>) -> AnyElement {
        self.controls(cx)
            .w_full()
            .child(self.search_input.render())
            .into_any_element()
    }

    /// 呈现候选列表与可选固定底栏，不挂载查询编辑器；供输入框外置的宿主使用。
    pub fn render_results(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_panel(div(), width, None, window, cx)
            .into_any_element()
    }

    /// 统一三段式面板布局：可选顶部搜索框 + 可滚动候选列表 + 可选固定底栏。
    fn render_panel(
        &mut self,
        container: Div,
        width: Pixels,
        header: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let body = self.render_body(width, window, cx);
        let footer = self.render_footer_section(window, cx);
        container
            .w(width)
            .min_h_0()
            .max_h(PICKER_MAX_HEIGHT.min(window.viewport_size().height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .when_some(header, |el, header| el.child(header))
            .child(body)
            .when_some(footer, |el, footer| el.child(footer))
    }

    fn render_footer_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let count = self.delegate.footer_count();
        if count == 0 {
            return None;
        }
        let selected_footer = match self.active_section {
            PickerSection::Footer(ix) => Some(ix.min(count - 1)),
            PickerSection::List => None,
        };
        let rows: Vec<_> = (0..count)
            .map(|index| {
                div()
                    .id(("picker-footer-item", index))
                    .on_mouse_move(cx.listener(move |picker, _, _, cx| {
                        if picker.active_section != PickerSection::Footer(index) {
                            picker.active_section = PickerSection::Footer(index);
                            cx.notify();
                        }
                    }))
                    .on_action_click(cx.listener(move |picker, _, window, cx| {
                        picker.active_section = PickerSection::Footer(index);
                        picker.delegate.confirm_footer_item(index, window, cx);
                        cx.notify();
                    }))
                    .child(self.delegate.render_footer_item(
                        index,
                        selected_footer == Some(index),
                        window,
                        cx,
                    ))
            })
            .collect();
        Some(
            div()
                .flex_none()
                .debug_selector(|| "picker-footer".into())
                .child(Divider::horizontal(cx))
                .child(div().p(INNER_INSET).flex().flex_col().children(rows))
                .into_any_element(),
        )
    }

    fn render_body(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let measurement_basis = (width, window.rem_size());
        if self.result_measurement_basis != measurement_basis {
            self.result_measurement_basis = measurement_basis;
            self.item_height_hint = None;
            self.reset_result_measurements();
        }
        let count = self.delegate.match_count();
        if count > 0 && self.item_height_hint.is_none() && !self.height_hint_pending {
            self.height_hint_pending = true;
            // GPUI 首次确定列表宽度时会清除预填高度；
            // 首帧布局完成后再用实测行高估计离屏项。
            cx.on_next_frame(window, |picker, _, cx| {
                picker.height_hint_pending = false;
                let index = picker.list_state.logical_scroll_top().item_ix;
                if let Some(bounds) = picker.list_state.bounds_for_item(index) {
                    let height = bounds.size.height;
                    picker.list_state.clone().with_uniform_item_height(height);
                    picker.item_height_hint = Some(height);
                    cx.notify();
                }
            });
        }
        let no_match = (count == 0)
            .then(|| self.delegate.render_empty(&self.search_input.text(cx), cx))
            .flatten();

        // 列表项允许多行，使用可变行高虚拟列表；ListState 按需测量并缓存可见行高度。
        // 结果视口负责裁剪内容，ListState 只负责虚拟化和滚动状态。
        let list = list(
            self.list_state.clone(),
            cx.processor(move |picker, index, window, cx| {
                let is_first = index == 0;
                let is_last = index + 1 == count;
                div()
                    .id(("picker-match", index))
                    // Infer 首次测量尚无视口宽度；换行必须使用与最终布局相同的选择器宽度。
                    // 右侧预留 OUTER_INSET（6px）给 Scrollbar 沟槽（1px + 4px 滑块 + 1px），避免滑块压住列表项选中框。
                    .w(width)
                    .pl(INNER_INSET)
                    .pr(OUTER_INSET)
                    .when(is_first, |row| row.pt(INNER_INSET))
                    .when(is_last, |row| row.pb(INNER_INSET))
                    .debug_selector(move || format!("picker-match-{index}"))
                    .on_mouse_move(cx.listener(move |picker, _, _, cx| {
                        picker.select_match(index, false, cx);
                    }))
                    .on_action_click(cx.listener(move |picker, _, window, cx| {
                        picker.select_match(index, false, cx);
                        picker.confirm_selection(window, cx);
                    }))
                    .child(picker.delegate.render_match(
                        index,
                        picker.active_section == PickerSection::List
                            && index == picker.delegate.selected_index(),
                        window,
                        cx,
                    ))
                    .into_any_element()
            }),
        )
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .flex_grow(1.0)
        .min_h_0();
        let results = div()
            .id("picker-results")
            .relative()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_h_0()
            .overflow_hidden()
            .debug_selector(|| "picker-list".into())
            .child(list)
            .child(self.scrollbar.overlay());

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when_some(no_match, |el, n| el.child(n))
            .child(results)
            .into_any_element()
    }
}

impl<D: PickerDelegate> EventEmitter<DismissEvent> for Picker<D> {}

impl<D: PickerDelegate> Render for Picker<D> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .overflow_hidden()
            .px(content_inset(window, cx))
            .py(scale::S6)
            .border_b_1()
            .border_color(DividerTone::Structural.color(cx))
            .child(self.search_input.render())
            .into_any_element();
        let controls = self.controls(cx);
        self.render_panel(controls, self.width, Some(header), window, cx)
    }
}

#[cfg(test)]
#[path = "tests/picker_view_tests.rs"]
mod tests;
