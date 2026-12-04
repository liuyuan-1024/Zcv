//! 窗口会话的界面与内容缩放；基础字号由设置系统持有。

const DEFAULT_PERCENT: u16 = 100;
const STEP_PERCENT: u16 = 10;
const MIN_PERCENT: u16 = 50;
const MAX_PERCENT: u16 = 200;

#[derive(Clone, Copy, Debug)]
pub enum ZoomTarget {
    Ui,
    Content,
}

#[derive(Clone, Copy, Debug)]
pub enum ZoomChange {
    Increase,
    Decrease,
    Reset,
}

/// 随窗口根创建；替换项目时移交给新根，窗口关闭时释放，不进入布局持久化。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowZoom {
    ui_percent: u16,
    content_percent: u16,
}

impl Default for WindowZoom {
    fn default() -> Self {
        Self {
            ui_percent: DEFAULT_PERCENT,
            content_percent: DEFAULT_PERCENT,
        }
    }
}

impl WindowZoom {
    pub fn percent(self, target: ZoomTarget) -> u16 {
        match target {
            ZoomTarget::Ui => self.ui_percent,
            ZoomTarget::Content => self.content_percent,
        }
    }

    pub(crate) fn factor(self, target: ZoomTarget) -> f32 {
        f32::from(self.percent(target)) / f32::from(DEFAULT_PERCENT)
    }

    pub(crate) fn change(&mut self, target: ZoomTarget, change: ZoomChange) {
        let percent = match target {
            ZoomTarget::Ui => &mut self.ui_percent,
            ZoomTarget::Content => &mut self.content_percent,
        };
        *percent = match change {
            ZoomChange::Increase => (*percent + STEP_PERCENT).min(MAX_PERCENT),
            ZoomChange::Decrease => (*percent - STEP_PERCENT).max(MIN_PERCENT),
            ZoomChange::Reset => DEFAULT_PERCENT,
        };
    }
}
