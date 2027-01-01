//! 编辑器视口滚动、滚动条状态与最长显示行宽缓存。

use super::*;

pub(super) struct LineWidthCache {
    /// 显示版本：文本、折叠、换行、tab 或块拓扑任一变化都会推进它。
    pub(super) version: u64,
    pub(super) row: DisplayRow,
    pub(super) font_id: gpui::FontId,
    pub(super) font_size: Pixels,
    pub(super) width: Pixels,
}

impl Editor {
    pub(crate) fn scroll_offset(&self) -> Point<Pixels> {
        self.scroll_manager.offset()
    }

    pub(crate) fn longest_display_row(&self, cx: &App) -> DisplayRow {
        self.display_map.read(cx).longest_unwrapped_row()
    }

    pub(crate) fn prepare_scroll_viewport(
        &mut self,
        viewport_size: gpui::Size<Pixels>,
        content_width: Pixels,
        line_height: Pixels,
        top_inset: Pixels,
        cx: &App,
    ) {
        let display_snapshot = self.display_snapshot(cx).clone();
        self.scroll_manager.update_viewport(
            ScrollViewport::new(
                display_snapshot.line_count(),
                viewport_size.width,
                viewport_size.height,
                content_width,
                line_height,
                top_inset,
            ),
            &display_snapshot,
        );
    }

    pub(crate) fn scroll_by(&mut self, delta: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let display_snapshot = self.display_snapshot(cx).clone();
        if self.scroll_manager.scroll_by(delta, &display_snapshot) {
            self.input_layout = None;
            cx.emit(EditorEvent::Scrolled);
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(crate) fn filter_scroll_delta(
        &mut self,
        delta: &mut Point<Pixels>,
        touch_phase: TouchPhase,
    ) {
        self.scroll_manager.filter_scroll_delta(delta, touch_phase);
    }

    /// 布局前消费待自动滚动点并应用垂直部分（见 `ScrollManager::apply_pending_autoscroll_vertical`）。
    ///
    /// 目标显示点按当前布局快照解析：软换行宽度在此帧已确定，行号与最终布局一致，避免导航请求在换行重排前固化错误的目标行。
    pub(crate) fn apply_pending_autoscroll_vertical(&mut self, cx: &App) -> bool {
        let display_snapshot = self.display_snapshot(cx).clone();
        self.scroll_manager
            .apply_pending_autoscroll_vertical(&display_snapshot)
    }

    /// 布局后做水平自动滚动钳制（见 `ScrollManager::complete_autoscroll_horizontal`）。
    pub(crate) fn complete_autoscroll_horizontal(
        &mut self,
        caret_left: Option<Pixels>,
        caret_right: Option<Pixels>,
    ) -> bool {
        self.scroll_manager
            .complete_autoscroll_horizontal(caret_left, caret_right)
    }

    /// 可见区顶部滚动量（像素）。
    pub(crate) fn scroll_top(&self) -> Pixels {
        self.scroll_manager.scroll_top()
    }

    /// 可滚动上界（像素）。
    pub(crate) fn max_scroll_top(&self) -> Pixels {
        self.scroll_manager.max_scroll_top()
    }

    /// 绝对滚动到指定顶部位置（滚动轴拖动/跳页入口）。
    pub(crate) fn scroll_to(&mut self, scroll_top: Pixels, cx: &mut Context<Self>) -> bool {
        let display_snapshot = self.display_snapshot(cx).clone();
        if self.scroll_manager.scroll_to(scroll_top, &display_snapshot) {
            self.input_layout = None;
            cx.emit(EditorEvent::Scrolled);
            cx.notify();
            true
        } else {
            false
        }
    }

    /// 滚动轴 thumb 当前三态。
    pub(crate) fn scrollbar_thumb_state(&self) -> ScrollbarThumbState {
        self.scroll_manager.thumb_state()
    }

    /// 置滚动轴 thumb 悬停态。
    pub(crate) fn set_scrollbar_thumb_hovered(&mut self, cx: &mut Context<Self>) {
        if self.scroll_manager.set_thumb_hovered() {
            cx.notify();
        }
    }

    /// 置滚动轴 thumb 拖动态。
    pub(crate) fn set_scrollbar_thumb_dragged(&mut self, cx: &mut Context<Self>) {
        if self.scroll_manager.set_thumb_dragged() {
            cx.notify();
        }
    }

    /// 复位滚动轴 thumb 为 Idle。
    pub(crate) fn reset_scrollbar_thumb_state(&mut self, cx: &mut Context<Self>) {
        if self.scroll_manager.reset_thumb_state() {
            cx.notify();
        }
    }

    pub(crate) fn request_autoscroll(&mut self, cx: &App) {
        let primary = *self.resolved_selections(cx).primary();
        let anchor = self
            .display_snapshot(cx)
            .buffer_snapshot()
            .anchor_at(primary.head(), Affinity::After);
        self.scroll_manager
            .request_autoscroll(anchor, primary.bias());
    }

    /// 导航跳转定位：把光标行固定在视口顶部下方指定行数。
    pub(crate) fn request_scroll_to_top(&mut self, offset_rows: usize, cx: &App) {
        let head = self.resolved_selections(cx).primary().head();
        let anchor = self
            .display_snapshot(cx)
            .buffer_snapshot()
            .anchor_at(head, Affinity::After);
        self.scroll_manager
            .request_scroll_to_top(anchor, offset_rows);
    }

    /// 捕获拓扑变化前的视口滚动锚点快照（源码锚点、旧滚动像素、旧显示行号）。
    pub fn capture_scroll_preservation(
        &self,
        cx: &App,
    ) -> Option<(MultiBufferAnchor, Pixels, usize)> {
        let display_snapshot = self.display_snapshot(cx);
        self.scroll_manager.capture_preservation(&display_snapshot)
    }

    /// 按源码锚点在变换前后的显示行差值平移视口，使可见内容在模式切换前后保持零漂移。
    pub fn apply_scroll_preservation(
        &mut self,
        saved: (MultiBufferAnchor, Pixels, usize),
        cx: &mut Context<Self>,
    ) {
        let (anchor, old_top, old_anchor_row) = saved;
        let display_snapshot = self.display_snapshot(cx).clone();
        self.scroll_manager
            .apply_preservation(anchor, old_top, old_anchor_row, &display_snapshot);
        self.input_layout = None;
        cx.notify();
    }

    /// 当前视口顶部源码锚点，供源码/预览滚动交接读取。
    pub(crate) fn scroll_anchor_multibuffer(&self) -> MultiBufferAnchor {
        self.scroll_manager.scroll_anchor()
    }

    /// 按源码锚点揭示位置，不改动选择。
    pub(crate) fn reveal_scroll_anchor(
        &mut self,
        anchor: MultiBufferAnchor,
        cx: &mut Context<Self>,
    ) {
        self.scroll_manager.request_scroll_to_top(anchor, 0);
        cx.notify();
    }
}
