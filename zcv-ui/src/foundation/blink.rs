//! 光标闪烁管理器。
//!
//! 通过递归异步定时器实现光标可见性的交替切换。
//! 闪烁循环仅在 `enable()` 后启动，`disable()` 后停止。
//! 焦点驱动启停，交互时暂停闪烁。

use std::time::Duration;

use gpui::{Context, Task};

/// 光标闪烁间隔。
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(500);

pub struct BlinkManager {
    blink_interval: Duration,
    blink_epoch: usize,
    blinking_paused: bool,
    visible: bool,
    enabled: bool,
    blink_enabled: bool,
    /// 当前在途的暂停 / 闪烁定时任务；
    /// 替换或禁用时丢弃即取消，与实体同生命周期。
    timer_task: Option<Task<()>>,
}

impl Default for BlinkManager {
    fn default() -> Self {
        Self::new(true)
    }
}

impl BlinkManager {
    pub fn new(blink_enabled: bool) -> Self {
        Self {
            blink_interval: CURSOR_BLINK_INTERVAL,
            blink_epoch: 0,
            blinking_paused: false,
            visible: true,
            enabled: false,
            blink_enabled,
            timer_task: None,
        }
    }

    fn next_blink_epoch(&mut self) -> usize {
        self.blink_epoch += 1;
        self.blink_epoch
    }

    /// 输入时暂停闪烁：立即显示光标，500ms 后恢复闪烁。
    pub fn pause_blinking(&mut self, cx: &mut Context<Self>) {
        self.show_cursor(cx);

        let epoch = self.next_blink_epoch();
        let interval = Duration::from_millis(500);
        self.timer_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(interval).await;
            let _ = this.update(cx, |this, cx| this.resume_cursor_blinking(epoch, cx));
        }));
    }

    fn resume_cursor_blinking(&mut self, epoch: usize, cx: &mut Context<Self>) {
        if epoch == self.blink_epoch {
            self.blinking_paused = false;
            self.blink_cursors(self.blink_epoch, cx);
        }
    }

    /// 递归闪烁：翻转 visible → 触发重新渲染 → 间隔后再次调用。
    fn blink_cursors(&mut self, epoch: usize, cx: &mut Context<Self>) {
        if epoch == self.blink_epoch && self.enabled && self.blink_enabled && !self.blinking_paused
        {
            self.visible = !self.visible;
            cx.notify();

            let epoch = self.next_blink_epoch();
            let interval = self.blink_interval;
            self.timer_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(interval).await;
                let _ = this.update(cx, |this, cx| this.blink_cursors(epoch, cx));
            }));
        }
    }

    /// 确保光标可见。
    pub(crate) fn show_cursor(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            self.visible = true;
            cx.notify();
        }
    }

    /// 启用闪烁（获得焦点时调用）。
    pub fn enable(&mut self, cx: &mut Context<Self>) {
        if self.enabled {
            return;
        }
        self.enabled = true;
        if !self.blink_enabled {
            self.show_cursor(cx);
            return;
        }
        // 先设为不可见，blink_cursors 会立刻翻转为 true，这样下一帧渲染时光标就是可见的。
        self.visible = false;
        self.blink_cursors(self.blink_epoch, cx);
    }

    pub fn set_blink_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.blink_enabled == enabled {
            return;
        }
        self.blink_enabled = enabled;
        self.timer_task = None;
        self.next_blink_epoch();
        if enabled && self.enabled {
            self.visible = false;
            self.blink_cursors(self.blink_epoch, cx);
        } else {
            self.show_cursor(cx);
        }
    }

    /// 禁用闪烁（失去焦点时调用）。
    pub fn disable(&mut self, cx: &mut Context<Self>) {
        let was_visible = self.visible;
        self.visible = false;
        self.enabled = false;
        // 丢弃任务即取消在途定时器，不再等到下一次回调。
        self.timer_task = None;
        if was_visible {
            cx.notify();
        }
    }

    /// 光标当前应绘制。
    pub fn visible(&self) -> bool {
        self.visible
    }

    /// 闪烁循环是否启用（焦点生命周期的一部分）。
    pub fn enabled(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
#[path = "tests/blink_tests.rs"]
mod tests;
