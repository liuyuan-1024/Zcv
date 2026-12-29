//! 组件消费的语义颜色。
//!
//! 语义色由主题文件 `[colors]` 段定义；业务组件只通过本模块读取。
//!
//! **缓存语义**：当前主题语义色由 gpui global 承载，主题切换时构建一次并整体替换；
//! `current(cx)` 返回借引用，每帧每元素零拷贝、零原子操作。

use std::sync::OnceLock;

use gpui::{App, Global, Rgba, WindowAppearance};

use crate::theme_data::{ThemeData, parse_hex};

/// 当前主题语义色的 gpui global 载体。
struct ThemeColorsGlobal(ThemeColors);

impl Global for ThemeColorsGlobal {}

const STATUS_GREEN: &str = "status.green";
const STATUS_YELLOW: &str = "status.yellow";
const STATUS_RED: &str = "status.red";

/// 差异块背景与边框在浅色/深色外观下的透明度。
const FILLED_OPACITY: (f32, f32) = (0.16, 0.12);
const HOLLOW_OPACITY: (f32, f32) = (0.08, 0.06);
const BORDER_OPACITY: (f32, f32) = (0.48, 0.36);
const WORD_OPACITY: (f32, f32) = (0.32, 0.24);

struct ColorSource {
    key: &'static str,
    opacity: Option<(f32, f32)>,
}

const fn key(key: &'static str) -> ColorSource {
    ColorSource { key, opacity: None }
}

const fn with_opacity(key: &'static str, opacity: (f32, f32)) -> ColorSource {
    ColorSource {
        key,
        opacity: Some(opacity),
    }
}

fn resolve(
    source: ColorSource,
    colors: &toml::Table,
    appearance: WindowAppearance,
) -> Option<Rgba> {
    let color = parse_hex(colors.get(source.key)?.as_str()?)?;
    let Some((light, dark)) = source.opacity else {
        return Some(color);
    };
    let alpha = if appearance == WindowAppearance::Light {
        light
    } else {
        dark
    };
    Some(color.opacity(alpha))
}

macro_rules! theme_colors {
    (
        $(#[$struct_meta:meta])*
        $name:ident {
            $(
                $(#[$field_meta:meta])*
                $field:ident: $source:expr,
            )*
        }
    ) => {
        $(#[$struct_meta])*
        #[derive(Clone, Copy, Debug)]
        pub struct $name {
            $(
                $(#[$field_meta])*
                pub $field: Rgba,
            )*
        }

        impl $name {
            pub(crate) fn parse_colors(
                colors: &toml::Table,
                appearance: WindowAppearance,
            ) -> Option<Self> {
                Some(Self {
                    $($field: resolve($source, colors, appearance)?,)*
                })
            }
        }
    };
}

theme_colors!(
    /// 当前主题提供给 UI 组件的颜色角色。
    ThemeColors {
        /// L0 窗口底座表面（顶栏、底栏与左右无边框侧边栏共享）。
        shell: key("shell.background"),
        /// L1 主悬浮画布表面（编辑区与活动标签）。
        canvas: key("canvas.background"),
        /// L1 次级悬浮画布与辅助面板表面（终端、提交卡片、文件头等）。
        canvas_secondary: key("canvas.secondary_background"),
        /// L2 抬升浮层表面（Tooltip、菜单、选择器、弹窗、Toast）。
        elevated: key("elevated.background"),
        /// 实心控件与内联容器的常态背景（按钮、输入框外壳、开关轨道等）。
        element_background: key("element.background"),
        /// 模态浮层背后的遮罩层背景。
        backdrop_background: key("backdrop.background"),
        /// 控件悬停时的半透明叠加背景。
        element_hover: key("element.hover"),
        /// 控件按下时的半透明叠加背景。
        element_active: key("element.active"),
        /// 列表、菜单、标签等选中态的半透明叠加背景。
        element_selected: key("element.selected"),
        /// 普通边框。
        border: key("border"),
        /// 弱分隔边框。
        border_variant: key("border.variant"),
        /// 焦点或强调边框。
        border_focused: key("border.focused"),
        /// 默认正文颜色。
        text: key("text"),
        /// 弱化正文颜色。
        text_muted: key("text.muted"),
        /// 禁用正文颜色。
        text_disabled: key("text.disabled"),
        /// 占位内容颜色。
        text_placeholder: key("text.placeholder"),
        /// 默认图标颜色。
        icon: key("icon"),
        /// 弱化图标颜色。
        icon_muted: key("icon.muted"),
        /// 主强调填充色（开关轨道等强调填充）。
        accent: key("accent"),
        /// 主强调填充色悬停态。
        accent_hover: key("accent.hover"),
        /// 主强调填充色上的前景文字与图标颜色。
        text_on_accent: key("text.on_accent"),
        /// 强调图标与链接颜色。
        icon_accent: key("icon.accent"),
        /// 信息状态颜色。
        status_info: key("status.info"),
        /// 成功状态颜色。
        status_success: key(STATUS_GREEN),
        /// 警告状态颜色。
        status_warning: key(STATUS_YELLOW),
        /// 错误状态颜色。
        status_error: key(STATUS_RED),
        /// 版本控制新增/未跟踪条目颜色。
        version_control_added: key(STATUS_GREEN),
        /// 版本控制已修改条目颜色
        version_control_modified: key(STATUS_YELLOW),
        /// 版本控制已删除条目颜色。
        version_control_deleted: key(STATUS_RED),
        /// 词级新增背景（编辑器 diff 中变化词的高亮）。
        version_control_word_added: with_opacity(STATUS_GREEN, WORD_OPACITY),
        /// 词级删除背景（编辑器 diff 中变化词的高亮）。
        version_control_word_deleted: with_opacity(STATUS_RED, WORD_OPACITY),
        /// 冲突条目颜色。
        status_conflict: key("status.conflict"),
        /// 编辑器活动行背景。
        editor_active_line_background: key("editor.active_line.background"),
        /// 普通缩进引导线。
        editor_indent_guide: key("editor.indent_guide"),
        /// 光标所在缩进层级的引导线。
        editor_indent_guide_active: key("editor.indent_guide.active"),
        /// 编辑器普通行号颜色。
        editor_line_number: key("editor.line_number"),
        /// 编辑器活动行号颜色。
        editor_active_line_number: key("editor.active_line_number"),
        /// 编辑器选区背景。
        editor_selection_background: key("editor.selection.background"),
        /// 编辑器空白字符标记颜色。
        editor_invisible: key("editor.invisible"),
        /// 光标所在作用域的匹配括号背景。
        editor_document_highlight_bracket_background: key(
            "editor.document_highlight.bracket_background",
        ),
        /// 搜索匹配背景。
        search_match_background: key("search.match_background"),
        /// 搜索活动匹配背景。
        search_active_match_background: key("search.active_match_background"),
        /// 编辑器光标颜色。
        editor_cursor: key("editor.cursor"),
        /// 编辑器 diff 新增行实心背景。
        editor_diff_added_background: with_opacity(STATUS_GREEN, FILLED_OPACITY),
        /// 编辑器 diff 新增行空心背景。
        editor_diff_added_hollow_background: with_opacity(STATUS_GREEN, HOLLOW_OPACITY),
        /// 编辑器 diff 删除行实心背景。
        editor_diff_deleted_background: with_opacity(STATUS_RED, FILLED_OPACITY),
        /// 编辑器 diff 删除行空心背景。
        editor_diff_deleted_hollow_background: with_opacity(STATUS_RED, HOLLOW_OPACITY),
        /// 已暂存新增块的边框色（比行背景更实，勾出空心块轮廓）。
        editor_diff_added_hollow_border: with_opacity(STATUS_GREEN, BORDER_OPACITY),
        /// 已暂存删除块的边框色。
        editor_diff_deleted_hollow_border: with_opacity(STATUS_RED, BORDER_OPACITY),
        /// 滚动轴轨道背景（默认透明，marker 与 thumb 绘制在其上方）。
        scrollbar_track_background: key("scrollbar.track.background"),
        /// 滚动轴 thumb 静止色。
        scrollbar_thumb_background: key("scrollbar.thumb.background"),
        /// 滚动轴 thumb 悬停色。
        scrollbar_thumb_hover_background: key("scrollbar.thumb.hover_background"),
        /// 滚动轴 thumb 拖动色。
        scrollbar_thumb_active_background: key("scrollbar.thumb.active_background"),
        // ── 终端 ANSI 色（跟随主题）── 主色 8 个。
        terminal_ansi_black: key("terminal.ansi.black"),
        terminal_ansi_red: key("terminal.ansi.red"),
        terminal_ansi_green: key("terminal.ansi.green"),
        terminal_ansi_yellow: key("terminal.ansi.yellow"),
        terminal_ansi_blue: key("terminal.ansi.blue"),
        terminal_ansi_magenta: key("terminal.ansi.magenta"),
        terminal_ansi_cyan: key("terminal.ansi.cyan"),
        terminal_ansi_white: key("terminal.ansi.white"),
        // 亮色变体 8 个。
        terminal_ansi_bright_black: key("terminal.ansi.bright_black"),
        terminal_ansi_bright_red: key("terminal.ansi.bright_red"),
        terminal_ansi_bright_green: key("terminal.ansi.bright_green"),
        terminal_ansi_bright_yellow: key("terminal.ansi.bright_yellow"),
        terminal_ansi_bright_blue: key("terminal.ansi.bright_blue"),
        terminal_ansi_bright_magenta: key("terminal.ansi.bright_magenta"),
        terminal_ansi_bright_cyan: key("terminal.ansi.bright_cyan"),
        terminal_ansi_bright_white: key("terminal.ansi.bright_white"),
        // 暗化变体 8 个。
        terminal_ansi_dim_black: key("terminal.ansi.dim_black"),
        terminal_ansi_dim_red: key("terminal.ansi.dim_red"),
        terminal_ansi_dim_green: key("terminal.ansi.dim_green"),
        terminal_ansi_dim_yellow: key("terminal.ansi.dim_yellow"),
        terminal_ansi_dim_blue: key("terminal.ansi.dim_blue"),
        terminal_ansi_dim_magenta: key("terminal.ansi.dim_magenta"),
        terminal_ansi_dim_cyan: key("terminal.ansi.dim_cyan"),
        terminal_ansi_dim_white: key("terminal.ansi.dim_white"),
    }
);

/// 切换主题：把主题文件的语义色快照写入 gpui global（整体替换）。
pub(crate) fn set_theme(theme: &ThemeData, cx: &mut App) {
    cx.set_global(ThemeColorsGlobal(theme.colors));
}

/// 返回当前主题的语义色（借引用语义）。
///
/// 主题尚未设置（窗口构建前）时返回注册表首个主题的默认快照。
pub fn current(cx: &App) -> &ThemeColors {
    cx.try_global::<ThemeColorsGlobal>()
        .map(|global| &global.0)
        .unwrap_or_else(|| {
            static DEFAULT: OnceLock<ThemeColors> = OnceLock::new();
            DEFAULT.get_or_init(|| super::first_theme().colors)
        })
}
