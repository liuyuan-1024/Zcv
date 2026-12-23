//! 底层视觉、排版、几何与交互基础原语。

mod autoscroll;
mod blink;
mod canvas_viewport;
mod contrast;
mod divider;
mod layout;
mod mouse;
mod selection_shape;
mod surface;
mod text;

pub use autoscroll::{AUTOSCROLL_INTERVAL, DragAutoscroll};
pub use blink::BlinkManager;
pub use canvas_viewport::{CanvasImageContent, CanvasViewport, CanvasViewportOptions};
pub use contrast::ensure_minimum_contrast;
pub use divider::{Divider, DividerTone};
pub use layout::{
    Bar, bar_height, centered_empty_state, content_inset, control_inset, row_height,
    tree_vertical_inset,
};
pub use mouse::{MouseInteraction, on_hitbox_press};
pub use selection_shape::{
    ALL_STRAIGHT, BOTTOM_LEFT, BOTTOM_RIGHT, Corner, CornerStyle, SelectionContourLine,
    SelectionSegmentShape, TOP_LEFT, TOP_RIGHT, paint_selection_segment, selection_corner_radius,
    selection_line_end_overshoot, selection_segment_shapes,
};
pub use surface::Surface;
pub use text::{Text, TextSize, TextTone};
