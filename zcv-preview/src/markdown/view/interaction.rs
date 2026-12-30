//! Markdown 预览的选区交互、光标闪烁与拖拽自动滚动控制器。

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, FocusHandle, ListState, Pixels, Point, Task,
    Window, point, prelude::*,
};
use zcv_ui::{AUTOSCROLL_INTERVAL, BlinkManager, DragAutoscroll, ScrollableHandle};

use crate::markdown::{
    document::Block,
    selection::{SelectableText, SelectionLayout, SelectionModel},
};

use super::MarkdownPreviewView;

pub(super) struct SelectionController {
    /// 选择坐标空间；refresh 时从块树投影，两次 refresh 之间稳定。
    pub(super) selectable: SelectableText,
    /// 选择状态与鼠标手势；由事件驱动，渲染只读取快照。
    pub(super) selection: SelectionModel,
    /// 当前帧命中几何；渲染逐帧重建，事件读取最新一帧。
    pub(super) layout: Rc<RefCell<SelectionLayout>>,
    /// 拖拽选区的越界自动滚动意图；16ms tick 消费。
    drag_autoscroll: DragAutoscroll,
    drag_autoscroll_task: Option<Task<()>>,
    /// 光标闪烁；焦点驱动启停，交互时暂停，与 Editor 共用同一状态机。
    pub(super) blink_manager: Entity<BlinkManager>,
    blink_manager_initialized: bool,
}

impl SelectionController {
    pub(super) fn new(cx: &mut Context<MarkdownPreviewView>) -> Self {
        let blink_manager = cx.new(|_| BlinkManager::new(true));
        // 闪烁翻转驱动重绘；订阅与视图同生命周期。
        cx.observe(&blink_manager, |_, _, cx| cx.notify()).detach();
        Self {
            selectable: SelectableText::from_blocks(&[]),
            selection: SelectionModel::default(),
            layout: Rc::default(),
            drag_autoscroll: DragAutoscroll::default(),
            drag_autoscroll_task: None,
            blink_manager,
            blink_manager_initialized: false,
        }
    }

    /// 首次渲染时注册焦点与窗口激活监听（构造函数中没有 Window）。
    pub(super) fn ensure_blink_listeners(
        &mut self,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        if self.blink_manager_initialized {
            return;
        }
        cx.on_focus(focus, window, |view, window, cx| {
            view.interaction
                .sync_cursor_blinking(&view.focus, window, cx);
        })
        .detach();
        cx.on_blur(focus, window, |view, window, cx| {
            view.interaction
                .sync_cursor_blinking(&view.focus, window, cx);
        })
        .detach();
        cx.observe_window_activation(window, |view, window, cx| {
            view.interaction
                .sync_cursor_blinking(&view.focus, window, cx);
        })
        .detach();
        self.blink_manager_initialized = true;
    }

    /// 文档块树重建后重置选择并重建选择坐标空间。
    pub(super) fn reset_for_blocks(&mut self, blocks: &[Block]) {
        self.selection.reset();
        self.drag_autoscroll.clear();
        self.drag_autoscroll_task = None;
        self.selectable = SelectableText::from_blocks(blocks);
    }

    /// 开始新一帧渲染：重建命中几何并返回本帧选区与光标快照。
    pub(super) fn begin_frame(
        &self,
        focus: &FocusHandle,
        window: &Window,
        cx: &App,
    ) -> (Option<Range<usize>>, Option<usize>) {
        self.layout
            .borrow_mut()
            .begin_frame(self.selectable.segments());
        let selection = self.selection.range();
        // 光标是活动端的渲染投影：有焦点、存在锚点且闪烁可见时显示。
        let caret = (window.is_window_active()
            && focus.is_focused(window)
            && self.selection.has_anchor()
            && self.blink_manager.read(cx).visible())
        .then(|| self.selection.head());
        (selection, caret)
    }

    /// 窗口激活、预览焦点与选区锚点共同决定闪烁生命周期；阅读态无光标时不启动定时器。
    pub(super) fn sync_cursor_blinking(
        &mut self,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        let should_blink =
            window.is_window_active() && focus.is_focused(window) && self.selection.has_anchor();
        self.blink_manager.update(cx, |manager, cx| {
            if should_blink {
                manager.enable(cx);
            } else {
                manager.disable(cx);
            }
        });
    }

    /// 交互后暂停闪烁：仅在存在光标锚点时保持可见，短暂静止后恢复闪烁。
    pub(super) fn pause_cursor_blinking(&mut self, cx: &mut Context<MarkdownPreviewView>) {
        if self.selection.has_anchor() {
            self.blink_manager.update(cx, BlinkManager::pause_blinking);
        }
    }

    pub(super) fn begin_pointer_selection(
        &mut self,
        offset: usize,
        click_count: usize,
        extend: bool,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        self.selection
            .begin_selection(&self.selectable, offset, click_count, extend);
        self.pause_cursor_blinking(cx);
        cx.notify();
    }

    pub(super) fn handle_pointer_move(
        &mut self,
        position: Point<Pixels>,
        dragging: bool,
        viewport: Bounds<Pixels>,
        autoscroll_line_height: Pixels,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        if !dragging {
            // 无按键移动：兜底结束漏网的拖拽（窗口外释放后移回）。
            self.end_pointer_selection(cx);
            return;
        }
        if !self.selection.has_pending_selection() {
            return;
        }
        let Some(offset) = self.layout.borrow().index_for_position(position) else {
            return;
        };
        self.selection.update_selection(&self.selectable, offset);
        self.pause_cursor_blinking(cx);
        self.drag_autoscroll
            .update(position, viewport, autoscroll_line_height);
        self.schedule_drag_autoscroll(cx);
        cx.notify();
    }

    pub(super) fn end_pointer_selection(&mut self, cx: &mut Context<MarkdownPreviewView>) {
        if self.selection.has_pending_selection() {
            self.selection.end_selection();
            self.drag_autoscroll.clear();
            self.drag_autoscroll_task = None;
            cx.notify();
        }
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<MarkdownPreviewView>) {
        self.selection.select_all(&self.selectable);
        self.pause_cursor_blinking(cx);
        cx.notify();
    }

    pub(super) fn select_left(&mut self, cx: &mut Context<MarkdownPreviewView>) {
        let target = self.selectable.prev_grapheme_offset(self.selection.head());
        self.selection.extend_to(target);
        self.pause_cursor_blinking(cx);
        cx.notify();
    }

    pub(super) fn select_right(&mut self, cx: &mut Context<MarkdownPreviewView>) {
        let target = self.selectable.next_grapheme_offset(self.selection.head());
        self.selection.extend_to(target);
        self.pause_cursor_blinking(cx);
        cx.notify();
    }

    pub(super) fn select_vertical(&mut self, up: bool, cx: &mut Context<MarkdownPreviewView>) {
        let head = self.selection.head();
        let target = self.layout.borrow().vertical_move(head, up);
        if let Some(target) = target {
            self.selection.extend_to(target);
            self.pause_cursor_blinking(cx);
            cx.notify();
        }
    }

    pub(super) fn copy_selected(&self, cx: &mut Context<MarkdownPreviewView>) {
        if let Some(text) = self.selection.selected_text(&self.selectable) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// 调度下一次拖拽自动滚动 tick；已有 tick 在途时不重复调度，实体销毁时自动取消。
    fn schedule_drag_autoscroll(&mut self, cx: &mut Context<MarkdownPreviewView>) {
        if self.drag_autoscroll_task.is_some() || self.drag_autoscroll.delta().y == Pixels::ZERO {
            return;
        }
        self.drag_autoscroll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
            let _ = this.update(cx, |view, cx| {
                view.interaction.drag_autoscroll_task = None;
                let list_state = view.list_state.clone();
                view.interaction.drag_autoscroll_tick(&list_state, cx);
            });
        }));
    }

    /// 拖拽自动滚动 tick：应用越界滚动量，并按滚动后的内容位置延伸选区。
    fn drag_autoscroll_tick(
        &mut self,
        list_state: &ListState,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        if !self.selection.has_pending_selection() {
            self.drag_autoscroll.clear();
            return;
        }
        let Some((target, hit_position)) = drag_scroll(
            list_state.offset(cx),
            list_state.max_offset(cx),
            self.drag_autoscroll.position(),
            self.drag_autoscroll.delta(),
        ) else {
            self.drag_autoscroll.clear();
            return;
        };
        list_state.set_offset(target, cx);
        let offset = self.layout.borrow().index_for_position(hit_position);
        if let Some(offset) = offset {
            self.selection.update_selection(&self.selectable, offset);
            self.pause_cursor_blinking(cx);
        }
        cx.notify();
        self.schedule_drag_autoscroll(cx);
    }
}

/// 外层预览只纵向滚动。命中几何仍属于上一帧，指针只需抵消边界内实际发生的位移。
fn drag_scroll(
    current: Point<Pixels>,
    max: Point<Pixels>,
    position: Point<Pixels>,
    delta: Point<Pixels>,
) -> Option<(Point<Pixels>, Point<Pixels>)> {
    let target_y = (current.y + delta.y).clamp(-max.y, Pixels::ZERO);
    let moved = target_y - current.y;
    (moved != Pixels::ZERO).then_some((
        point(current.x, target_y),
        point(position.x, position.y - moved),
    ))
}

#[cfg(test)]
#[path = "tests/interaction_tests.rs"]
mod tests;
