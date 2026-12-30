//! L0 基础原语与跨层基础设施。
//!
//! 本层仅依赖 `gpui`、`zcv-theme`、`zcv-actions` 与 `zcv-keymap`，绝不依赖上层 `controls`、`components` 或 `overlays`，保证四层严格单向无环。

mod autoscroll;
mod blink;
mod contrast;
mod divider;
mod focus_trap;
mod input;
mod layout;
mod mouse;
pub mod selection_shape;
mod shortcut;
mod surface;
mod text;
mod tooltip;

pub use autoscroll::{AUTOSCROLL_INTERVAL, DragAutoscroll};
pub use blink::BlinkManager;
pub use contrast::ensure_minimum_contrast;
pub use divider::{
    CanvasEdge, Divider, DividerTone, ResizeDragEvent, ResizeDragPhase, ResizeHandleKind,
};
pub use focus_trap::FocusTrap;
pub(crate) use focus_trap::register_focus_stop;
pub use input::{EditorFactory, ErasedEditor, ErasedEditorEvent};
pub use layout::{
    BAR_ACTION_GAP, CANVAS_RADIUS, INNER_INSET, INNER_RADIUS, OUTER_INSET, bar_actions, bar_height,
    centered_empty_state, content_inset, control_inset, row_height,
};
pub(crate) use layout::{MICRO_INSET, MICRO_RADIUS, compact_optical_inset};
pub use mouse::{MouseInteraction, on_hitbox_press};
pub use shortcut::Shortcut;
pub use surface::{CanvasSurface, Surface};
pub use text::{Text, TextSize, TextTone};
pub use tooltip::TooltipSpec;
