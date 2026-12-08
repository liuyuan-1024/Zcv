//! zcv-terminal：嵌入式终端面板。
//! 此文件是 `zcv-terminal` crate 的公共入口。

mod alacritty;
mod element;
mod mappings;
mod palette;
mod panel;
mod pty_info;
mod session;
mod terminal_scrollbar;
mod view;

#[cfg(test)]
pub(crate) use session::tests;

pub use panel::install;
pub(crate) use session::*;
pub(crate) use view::TerminalView;
