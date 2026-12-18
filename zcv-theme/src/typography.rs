//! 排版 token：字号、字体栈与行高。
//!
//! 垂直体系的唯一基准是墨迹高度：
//! 行高派生自启动时对字体栈的实测墨迹（完全容纳字形墨迹的最小行盒），保证「行盒 ⊇ 墨迹」恒成立。
//! overflow_hidden 容器不裁剪字形，padding 自墨迹盒边缘起算，同一值在所有组件上视觉一致；
//! 需要呼吸感的场景由调用方叠加 padding，不引入另一套行高标准。
//!
//! 字形尺度的标准是 em 字号（用户设置，跨工具通用）；墨迹是测量结果，只作行高基准，不反向定义字号。
//!
//! 基础排版快照由设置初始化；界面和内容缩放比例由窗口会话持有。
//! 本模块只提供无状态的排版值计算，以及供尚未挂载工作区的视图使用的基础快照。

use std::sync::OnceLock;

use gpui::{
    App, Context, Font, FontFallbacks, Global, Pixels, SharedString, Subscription, TextRun, Window,
    WindowTextSystem, black, font, px,
};
use serde::Deserialize;

use crate::scale::DEFAULT_UI_SIZE;

/// 文件头占用的内容行数；共享文件头与编辑器块投影使用同一布局契约。
pub const FILE_HEADER_LINES: usize = 2;

/// 编译期嵌入的内置设置文件（与 zcv-assets 运行时嵌入为同一文件）：
/// 排版默认值（字号/行高倍数）的唯一数据源，不重复硬编码。
const INITIAL_SETTINGS: &str = include_str!("../../assets/settings/initial_user_settings.jsonc");

/// 内置设置文件的排版默认值；命名字段杜绝位置索引取错。
#[derive(Clone, Copy, Deserialize)]
struct Defaults {
    #[serde(rename = "ui_font_size")]
    ui_size: f32,
    #[serde(rename = "content_font_size")]
    content_size: f32,
    /// 内容行高倍数（相对字号）。
    content_line_height: f32,
}

/// 内置默认值（唯一数据源：编译期嵌入的设置文件），只解析一次。
fn defaults() -> Defaults {
    static DEFAULTS: OnceLock<Defaults> = OnceLock::new();
    *DEFAULTS.get_or_init(|| {
        serde_json_lenient::from_str(INITIAL_SETTINGS).expect("内置排版设置应完整且合法")
    })
}

/// 排版快照：字号、行高策略与对应字体栈的墨迹测量值。
///
/// `Workspace` 持有实际窗口的快照；
/// 这里的全局快照仅作为启动前或独立测试视图的基础值，不承载快捷键产生的缩放比例。
#[derive(Clone, Copy, Debug)]
pub struct Typography {
    ui_size: f32,
    content_size: f32,
    /// 内容行高倍数（相对字号）。
    content_line_multiplier: f32,
    /// UI 字体栈墨迹实测值；0 表示尚未测量，读取时回退黄金比例。
    ui_ink: f32,
    /// 内容字体栈墨迹实测值；0 表示尚未测量，读取时回退黄金比例。
    content_ink: f32,
}

/// 基础排版快照的 App 级 global 载体。
///
/// 窗口缩放不写入此处：本 global 只承载设置基准，窗口根 Workspace 持有从基础字号与两个比例派生的生效快照，渲染经 typography_for_window 读取。
struct TypographyGlobal(Typography);

impl Global for TypographyGlobal {}

impl Typography {
    /// 按生效字号和内容行高倍数创建排版快照，并测量两套字体栈的墨迹高度。
    pub fn new(cx: &App, content_size: f32, ui_size: f32, content_line_height: f32) -> Self {
        Self {
            ui_size,
            content_size,
            content_line_multiplier: content_line_height,
            ui_ink: measure_ink_line(cx, ui_font(), px(ui_size)),
            content_ink: measure_ink_line(cx, content_font(), px(content_size)),
        }
    }

    pub fn ui_size(self) -> Pixels {
        px(self.ui_size)
    }

    /// 次级 UI 字号（默认 14px 基准下为 12px）：用于状态栏、面包屑、列表副标题与设置描述。
    pub fn ui_sm(self) -> Pixels {
        ui_sm(self.ui_size())
    }

    pub fn content_size(self) -> Pixels {
        px(self.content_size)
    }

    /// 内容字号相对于当前基础字号的缩放比例，供非文本内容跟随内容字号缩放。
    pub fn content_scale(self, cx: &App) -> f32 {
        self.content_size / f32::from(current(cx).content_size())
    }

    pub fn ui_line(self) -> Pixels {
        ink_or_golden(self.ui_ink, self.ui_size)
    }

    /// 次级 UI 字号对应的安全行高。
    pub fn ui_sm_line(self) -> Pixels {
        scale_line_height(self.ui_sm(), self.ui_size(), self.ui_line())
    }

    pub fn content_line(self) -> Pixels {
        px((self.content_size * self.content_line_multiplier).round())
            .max(ink_or_golden(self.content_ink, self.content_size))
    }
}

/// 未注入设置时的内置基准排版；墨迹未测量，行高读取时回退黄金比例。
fn baseline() -> Typography {
    Typography {
        ui_size: defaults().ui_size,
        content_size: defaults().content_size,
        content_line_multiplier: defaults().content_line_height,
        ui_ink: 0.,
        content_ink: 0.,
    }
}

/// 读取当前 App 的基础排版快照；未注入设置时返回内置基准。
pub fn current(cx: &App) -> Typography {
    cx.try_global::<TypographyGlobal>()
        .map(|global| global.0)
        .unwrap_or_else(baseline)
}

// ── 字号与行高 ─────────────────────────────────────────────────────

/// UI 字号（em）；未注入设置时回退内置默认。
pub fn ui_size(cx: &App) -> Pixels {
    current(cx).ui_size()
}

/// 内容字号（em）；未注入设置时回退内置默认。
pub fn content_size(cx: &App) -> Pixels {
    current(cx).content_size()
}

/// UI 行高 = UI 墨迹高度：完全容纳 UI 字体（含 CJK 回退）墨迹的最小行盒，设置基础快照时实测。
/// 全项目默认行高以此为准；测量前（无文本系统上下文）保守回退黄金比例：1.618 倍恒大于常见字体的墨迹比。
pub fn ui_line(cx: &App) -> Pixels {
    current(cx).ui_line()
}

/// 极小 UI 字号（默认 14px 基准下为 11px），随基准字号整像素缩放。
pub fn ui_xs(base: Pixels) -> Pixels {
    px((f32::from(base) * (11.0 / DEFAULT_UI_SIZE))
        .round()
        .max(8.0))
}

/// 次级 UI 字号（默认 14px 基准下为 12px），随基准字号整像素缩放。
pub fn ui_sm(base: Pixels) -> Pixels {
    px((f32::from(base) * (12.0 / DEFAULT_UI_SIZE))
        .round()
        .max(9.0))
}

/// 标题 UI 字号（默认 14px 基准下为 16px），用于弹窗主标题与大分区标题，随基准字号整像素缩放。
pub fn ui_lg(base: Pixels) -> Pixels {
    px((f32::from(base) * (16.0 / DEFAULT_UI_SIZE))
        .round()
        .max(12.0))
}

/// 按当前基础字体的墨迹比例计算指定 UI 字号的行高。
///
/// 窗口调整界面缩放时，字体栈不变，因此墨迹高度可按比例派生；
/// 实际快照仍由 Workspace 保存，不把生效字号反写为基础设置。
pub fn ui_line_at(size: Pixels, cx: &App) -> Pixels {
    let base = current(cx);
    scale_line_height(size, base.ui_size(), base.ui_line())
}

/// 按基础字号与实测墨迹行高的比例推导目标字号的行高，向上取整以守住「行盒 ⊇ 墨迹」。
fn scale_line_height(size: Pixels, base_size: Pixels, base_line: Pixels) -> Pixels {
    px((f32::from(size) * f32::from(base_line) / f32::from(base_size)).ceil())
}

/// 内容行高：在内容墨迹高度（唯一垂直基准）之上按用户倍数衍生 `round(字号 × 倍数)`；
/// 不低于墨迹：倍数调小也不会让行盒小于墨迹（行盒 ⊇ 墨迹不变式）。
pub fn content_line(cx: &App) -> Pixels {
    current(cx).content_line()
}

/// 墨迹实测值；0（尚未测量）时回退黄金比例行高。
fn ink_or_golden(ink: f32, size: f32) -> Pixels {
    if ink == 0. {
        px((size * std::f32::consts::GOLDEN_RATIO).round())
    } else {
        px(ink)
    }
}

// ── 字体栈 ─────────────────────────────────────────────────────────

/// UI 字体：gpui 系统字体（比例，界面文案更圆润，由系统自带原生 CJK 回退）。
pub fn ui_font() -> Font {
    font(".SystemUIFont")
}

/// 内容字体：等宽（代码缩进/列对齐依赖等宽），挂载等宽 CJK 回退。
pub fn content_font() -> Font {
    with_cjk_fallback(font("JetBrains Mono"))
}

/// 给等宽内容字体挂载 CJK 回退（Sarasa Mono SC）；回退表只构建一次，之后各次调用共享同一 Arc。
fn with_cjk_fallback(mut font: Font) -> Font {
    static FALLBACKS: OnceLock<FontFallbacks> = OnceLock::new();
    font.fallbacks = Some(
        FALLBACKS
            .get_or_init(|| FontFallbacks::from_fonts(vec!["Sarasa Mono SC".to_string()]))
            .clone(),
    );
    font
}

// ── 墨迹测量 ───────────────────────────────────────────────────────

/// 用文本系统实测指定字体栈的墨迹行高：
/// probe 同时覆盖拉丁与 CJK（触发回退字体），取塑形后整行 ascent+descent（各 run 字体度量的最大值）向上取整。
/// descent 符号跨平台不一致（mac 塑形为正、测试平台为负），取绝对值得基线下方墨迹深度。
fn measure_ink_line(cx: &App, font: Font, font_size: Pixels) -> f32 {
    let probe: SharedString = "A中".into();
    let run = TextRun {
        len: probe.len(),
        font,
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped =
        WindowTextSystem::new(cx.text_system().clone()).shape_line(probe, font_size, &[run], None);
    f32::from((shaped.ascent + shaped.descent.abs()).ceil())
}

// ── 设置入口 ───────────────────────────────────────────────────────

/// 观察应用基础排版，供窗口更新本地布局单位。
pub fn observe_in<T: 'static>(
    window: &Window,
    cx: &mut Context<T>,
    callback: impl FnMut(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Subscription {
    cx.observe_global_in::<TypographyGlobal>(window, callback)
}

/// 更新基础排版快照（内容/UI 字号与内容行高倍数）；
/// 启动与设置变更时调用，未配置的维度保持当前值不变。
/// 行高派生自墨迹测量（依赖字号与字体栈），在此对两个字体栈统一重测，调用方无需各自维护。
pub fn set_base_typography(
    cx: &mut App,
    content_size: Option<f32>,
    ui_size: Option<f32>,
    content_line_height: Option<f32>,
) {
    let current = current(cx);
    let content_size = content_size.unwrap_or(current.content_size);
    let ui_size = ui_size.unwrap_or(current.ui_size);
    let content_line_height = content_line_height.unwrap_or(current.content_line_multiplier);
    let next = Typography::new(cx, content_size, ui_size, content_line_height);
    cx.set_global(TypographyGlobal(next));
}

#[cfg(test)]
#[path = "tests/typography_tests.rs"]
mod tests;
