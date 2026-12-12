//! 设计系统与基础展示组件。
//! 此文件是 `zcv-ui` crate 的公共入口。

mod autoscroll;
mod blink;
mod button;
mod canvas_viewport;
mod checkbox;
mod clickable;
mod confirm;
mod context_menu;
mod contrast;
mod dropdown_menu;
mod file_header;
mod icon;
mod icon_frame;
mod input;
mod input_shell;
mod layout;
mod list_item;
mod overlay;
mod popover_host;
mod progress_indicator;
mod replace_input;
mod scrollbar;
mod search_input;
mod selection_shape;
mod shortcut;
mod stepper;
mod surface;
mod switch;
mod tab;
mod tab_bar;
mod toast;
mod tooltip;
mod tree;
mod tree_disclosure;
mod tree_state;

pub use autoscroll::{AUTOSCROLL_INTERVAL, DragAutoscroll};
pub use blink::BlinkManager;
pub use button::Button;
pub use canvas_viewport::{CanvasViewport, CanvasViewportOptions};
pub use checkbox::Checkbox;
pub use clickable::{ButtonSize, ButtonStyle, Clickable};
pub use confirm::{ConfirmAnswer, ConfirmOverlay};
pub use context_menu::{ContextMenu, ContextMenuEntry, ContextMenuHost};
pub use contrast::ensure_minimum_contrast;
pub use dropdown_menu::DropdownMenu;
pub use file_header::FileHeader;
pub use icon::SvgIcon;
pub use icon_frame::IconFrame;
pub use input::{EDITOR_FACTORY, ErasedEditor, ErasedEditorEvent};
pub use layout::{
    bar_height, content_inset, control_bar, control_inset, row_height, tree_vertical_inset,
};
pub use list_item::ListItem;
pub use overlay::{OverlayAnchor, OverlayOutside, overlay};
pub use popover_host::{PopoverHost, PopoverLayer};
pub use progress_indicator::{ProgressIndicator, ProgressMode};
pub use replace_input::ReplaceInput;
pub use scrollbar::{ScrollableHandle, Scrollbar, thumb_geometry};
pub use search_input::{MatchOption, MatchOptions, SearchInput, search_box};
pub use selection_shape::{
    ALL_STRAIGHT, BOTTOM_LEFT, BOTTOM_RIGHT, Corner, CornerStyle, SelectionContourLine,
    SelectionSegmentShape, TOP_LEFT, TOP_RIGHT, paint_selection_segment, selection_corner_radius,
    selection_line_end_overshoot, selection_segment_shapes,
};
pub use shortcut::Shortcut;
pub use stepper::Stepper;
pub use surface::Surface;
pub use switch::Switch;
pub use tab::Tab;
pub use tab_bar::TabBar;
pub use toast::{ToastAction, ToastId, ToastKind, ToastLayer};
pub use tooltip::{ShortcutResolver, TooltipSpec};
pub use tree::{
    AutoFoldDir, RowClickAction, TreeNodeRow, TreeRowFrame, auto_fold_dirs, row_click_action,
    selection_border, tree_row_label,
};
pub use tree_disclosure::TreeDisclosure;

pub use tree_state::{TreeRow, TreeState};
