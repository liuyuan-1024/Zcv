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
    AutoFoldDir, EDITOR_FACTORY, ErasedEditor, ErasedEditorEvent, FileHeader, ListItem,
    MatchOption, MatchOptions, ReplaceInput, RowClickAction, ScrollableHandle, Scrollbar,
    SearchInput, Tab, TabBar, TreeDisclosure, TreeNodeRow, TreeRow, TreeRowFrame, TreeState,
    auto_fold_dirs, row_click_action, search_box, selection_border, thumb_geometry, tree_row_label,
};
pub use controls::{
    Button, ButtonSize, ButtonStyle, Checkbox, Clickable, IconFrame, ProgressIndicator,
    ProgressMode, Shortcut, Stepper, SvgIcon, Switch,
};
pub use overlays::{
    ConfirmAnswer, ConfirmOverlay, ContextMenu, ContextMenuEntry, ContextMenuHost, DropdownMenu,
    OverlayAnchor, OverlayOutside, PopoverHost, PopoverLayer, ShortcutResolver, ToastAction,
    ToastId, ToastKind, ToastLayer, TooltipSpec, overlay,
};
pub use primitives::{
    ALL_STRAIGHT, AUTOSCROLL_INTERVAL, BOTTOM_LEFT, BOTTOM_RIGHT, Bar, BlinkManager,
    CanvasViewport, CanvasViewportOptions, Corner, CornerStyle, Divider, DividerTone,
    DragAutoscroll, SelectionContourLine, SelectionSegmentShape, Surface, TOP_LEFT, TOP_RIGHT,
    Text, TextSize, TextTone, bar_height, content_inset, control_inset, ensure_minimum_contrast,
    paint_selection_segment, row_height, selection_corner_radius, selection_line_end_overshoot,
    selection_segment_shapes, tree_vertical_inset,
};
