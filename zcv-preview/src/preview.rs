//! 文件预览。
//!
//! 各格式的解析、渲染、生命周期与工作区注册由内部模块独立承担；
//! 应用装配层通过 crate 根门面按需注册。

mod html;
mod image;
mod latex;
mod markdown;
mod svg;

pub use html::init as init_html;
pub use image::init as init_image;
pub use latex::{activity_source as latex_activity_source, init as init_latex};
pub use markdown::init as init_markdown;
pub use svg::init as init_svg;
