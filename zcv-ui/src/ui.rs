//! 设计系统与基础展示组件。
//! 此文件是 `zcv-ui` crate 的公共入口。
//!
//! 内部按严格单向无环的四层职责组织（`foundation → controls → components → overlays`）：
//! - `foundation`：布局几何、表面、排版、分隔线、交互/焦点/提示/编辑器桥接等跨层基础设施；
//! - `controls`：基础原子交互与表单控件；
//! - `components`：复合结构组件（标题栏、标签栏、列表项、树、滚动条、2D 视口）；
//! - `overlays`：浮层宿主、菜单、选择器、下拉框、确认弹窗与 Toast。
//!
//! 编辑器与 Markdown 预览专用的选区轮廓绘制原语通过 [`selection`] 子模块暴露，避免污染根命名空间。

mod components;
mod controls;
mod foundation;
mod overlays;

/// 选区多行轮廓几何与绘制原语（供编辑器与 Markdown 预览共用）。
pub use foundation::selection_shape as selection;

pub use components::{
    CanvasImageContent, CanvasViewport, CanvasViewportOptions, ListItem, ScrollableHandle,
    Scrollbar, Tab, TabBar, TitleBar, TreeDisclosure, TreeNodeRow, TreeRow, TreeRowFrame,
    TreeState, UniformListScroll, selection_border, thumb_geometry, tree_row_label,
};
pub use controls::{
    Badge, Button, ButtonSize, ButtonStyle, Checkbox, Clickable, IconFrame, InputShell,
    ProgressIndicator, ProgressMode, SegmentedControl, Stepper, SvgIcon, Switch,
};
pub use foundation::{
    AUTOSCROLL_INTERVAL, BAR_ACTION_GAP, BlinkManager, CANVAS_RADIUS, CanvasEdge, CanvasSurface,
    Divider, DividerTone, DragAutoscroll, EditorFactory, ErasedEditor, ErasedEditorEvent,
    FocusTrap, INNER_INSET, INNER_RADIUS, MouseInteraction, OUTER_INSET, ResizeDragEvent,
    ResizeDragPhase, ResizeHandleKind, Shortcut, Surface, Text, TextSize, TextTone, TooltipSpec,
    bar_actions, bar_height, centered_empty_state, content_inset, control_inset,
    ensure_minimum_contrast, on_hitbox_press, row_height,
};
pub(crate) use foundation::{
    MICRO_INSET, MICRO_RADIUS, compact_optical_inset, register_focus_stop,
};
pub use overlays::{
    ConfirmAnswer, ConfirmOverlay, ContextMenu, ContextMenuEntry, ContextMenuHost,
    ContextMenuSubmenu, DropdownMenu, OverlayAnchor, PICKER_WIDTH, Picker, PickerDelegate,
    PickerPopover, PopoverHost, PopoverLayer, SubmenuItem, ToastAction, ToastId, ToastKind,
    ToastLayer, active_check_icon, overlay,
};
pub(crate) use overlays::{OverlayPlacement, OverlaySide};
