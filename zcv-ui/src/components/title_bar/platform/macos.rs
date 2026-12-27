use gpui::{Pixels, Point, Window, point, px};
use zcv_theme::scale;

// macOS 26+ 新样式红绿灯的固定几何：按钮帧 14×14、帧间距 9，三帧总宽 60px。
// 原生按钮尺寸由系统决定、不随字号缩放；边距按顶栏垂直居中反推，使红灯上、左、下三侧留白等宽并与窗口左上角同心。
const TRAFFIC_LIGHT_HEIGHT: Pixels = px(14.0);
const TRAFFIC_LIGHT_GROUP_WIDTH: Pixels = px(60.0);

fn traffic_light_inset(bar_height: Pixels) -> Pixels {
    (bar_height - TRAFFIC_LIGHT_HEIGHT) / 2.0
}

#[derive(Default)]
pub(in super::super) struct WindowControls {
    traffic_light_position: Option<Point<Pixels>>,
}

impl WindowControls {
    pub(in super::super) fn align(&mut self, window: &Window, bar_height: Pixels) {
        let inset = traffic_light_inset(bar_height);
        let position = point(inset, inset);
        if self.traffic_light_position != Some(position) {
            window.set_traffic_light_position(position);
            self.traffic_light_position = Some(position);
        }
    }
}

pub(in super::super) fn leading_inset(window: &Window, bar_height: Pixels) -> Pixels {
    if !window.is_fullscreen() && !window.is_simple_fullscreen() {
        // 红绿灯组左右两侧均使用等宽同心留白。
        traffic_light_inset(bar_height) * 2.0 + TRAFFIC_LIGHT_GROUP_WIDTH
    } else {
        scale::to_pixels(scale::S6, window)
    }
}
