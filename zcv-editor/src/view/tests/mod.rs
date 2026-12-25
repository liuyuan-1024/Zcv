use super::*;

#[path = "support.rs"]
pub(super) mod test_support;

mod actions_tests;
mod annotation_tests;
mod auto_pair_tests;
mod comments_tests;
mod conflict_hunk_tests;
mod cursor_activation_tests;
#[path = "display/mod.rs"]
mod display_tests;
mod ime_tests;
mod jsx_tag_tests;
mod language_input_tests;
mod mouse_selection_tests;
mod scroll_tests;
mod search_tests;
mod selection_edit_tests;
mod word_scope_tests;
