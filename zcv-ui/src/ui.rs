//! 设计系统与基础展示组件。
//! 此文件是 `zcv-ui` crate 的公共入口。
//!
//! 内部按四层职责组织：
//! - `primitives`：底层视觉、排版、分隔线、布局与几何原语；
//! - `controls`：基础原子交互与展示控件；
//! - `containers`：复合容器、输入框、列表、树与滚动条；
//! - `overlays`：浮层宿主、菜单、弹窗与提示气泡。

mod containers;
mod controls;
mod overlays;
mod primitives;

pub use containers::{
    EditorFactory, ErasedEditor, ErasedEditorEvent, FileHeader, ListItem, MatchOption,
    MatchOptions, ReplaceInput, ScrollableHandle, Scrollbar, SearchInput, Tab, TabBar, TitleBar,
    TreeDisclosure, TreeNodeRow, TreeRow, TreeRowFrame, TreeState, UniformListScroll, search_box,
    selection_border, thumb_geometry, tree_row_label,
};
pub use controls::{
    Badge, Button, ButtonSize, ButtonStyle, Checkbox, Clickable, IconFrame, ProgressIndicator,
    ProgressMode, SegmentedControl, Shortcut, Stepper, SvgIcon, Switch,
};
pub use overlays::{
    ConfirmAnswer, ConfirmOverlay, ContextMenu, ContextMenuEntry, ContextMenuHost, ContextMenuItem,
    ContextMenuSubmenu, DropdownMenu, FocusTrap, OverlayAnchor, OverlayPlacement, OverlaySide,
    PICKER_WIDTH, Picker, PickerDelegate, PickerPopover, PopoverHost, PopoverLayer, SubmenuItem,
    ToastAction, ToastId, ToastKind, ToastLayer, TooltipSpec, active_check_icon, overlay,
};
pub use primitives::{
    ALL_STRAIGHT, AUTOSCROLL_INTERVAL, BOTTOM_LEFT, BOTTOM_RIGHT, Bar, BlinkManager,
    CanvasImageContent, CanvasSurface, CanvasViewport, CanvasViewportOptions, Corner, CornerStyle,
    Divider, DividerTone, DragAutoscroll, MouseInteraction, OUTER_INSET, ResizeEdge,
    SelectionContourLine, SelectionSegmentShape, Surface, TOP_LEFT, TOP_RIGHT, Text, TextSize,
    TextTone, bar_height, centered_empty_state, content_inset, control_inset,
    ensure_minimum_contrast, on_hitbox_press, paint_selection_segment, row_height,
    selection_corner_radius, selection_line_end_overshoot, selection_segment_shapes,
    tree_vertical_inset,
};
pub(crate) use primitives::{CANVAS_RADIUS, INNER_INSET, INNER_RADIUS, MICRO_INSET, MICRO_RADIUS};
