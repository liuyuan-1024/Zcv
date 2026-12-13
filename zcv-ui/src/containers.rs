//! 复合容器、输入框、列表、树与滚动条组件。

mod file_header;
mod input;
pub(crate) mod input_shell;
mod list_item;
mod replace_input;
mod scrollbar;
mod search_input;
mod tab;
mod tab_bar;
mod tree;
mod tree_disclosure;
mod tree_state;

pub use file_header::FileHeader;
pub use input::{EDITOR_FACTORY, ErasedEditor, ErasedEditorEvent};
pub use list_item::ListItem;
pub use replace_input::ReplaceInput;
pub use scrollbar::{ScrollableHandle, Scrollbar, thumb_geometry};
pub use search_input::{MatchOption, MatchOptions, SearchInput, search_box};
pub use tab::Tab;
pub use tab_bar::TabBar;
pub use tree::{
    AutoFoldDir, RowClickAction, TreeNodeRow, TreeRowFrame, auto_fold_dirs, row_click_action,
    selection_border, tree_row_label,
};
pub use tree_disclosure::TreeDisclosure;
pub use tree_state::{TreeRow, TreeState};
