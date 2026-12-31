//! Zcv 资源驱动国际化：内嵌 TOML 语言包、编译期强类型词条键、系统语言检测与 App 级语言状态。
//! 此文件是 `zcv-i18n` crate 的公共入口。

use std::{collections::HashMap, fmt::Display, sync::OnceLock};

use gpui::{App, Context, Global, Subscription, Window};

mod platform;

include!(concat!(env!("OUT_DIR"), "/generated.rs"));

/// 编译期校验的静态词条键，只能通过 `zcv_i18n::key::*` 获取。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextKey(u16);

/// 支持的界面语言。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Locale {
    ZhCn,
    EnUs,
}

impl Locale {
    pub const ALL: [Self; 2] = [Self::ZhCn, Self::EnUs];

    /// 稳定的 BCP-47 语言标识。
    pub const fn id(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    /// 该语言自身的展示名称（不随当前界面语言变化）。
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::EnUs => "English",
        }
    }

    const fn asset_path(self) -> &'static str {
        match self {
            Self::ZhCn => "locales/zh-CN.toml",
            Self::EnUs => "locales/en-US.toml",
        }
    }

    /// 将单个 BCP-47 / POSIX 语言标签规范化为支持的界面语言。
    ///
    /// 主语言子标签为 `zh`（忽略大小写，兼容 `-`、`_`、`.`、`@` 分隔符）时映射为简体中文，其余全部映射为英文。
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag
            .trim()
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or_default();
        if primary.eq_ignore_ascii_case("zh") {
            Self::ZhCn
        } else {
            Self::EnUs
        }
    }

    /// 从系统首选语言列表解析目标界面语言；首个非空标签决定结果，列表为空时回退英文。
    pub fn from_system_tags<S: AsRef<str>>(tags: impl IntoIterator<Item = S>) -> Self {
        tags.into_iter()
            .map(|tag| tag.as_ref().trim().to_owned())
            .find(|tag| !tag.is_empty())
            .map_or(Self::EnUs, |tag| Self::from_tag(&tag))
    }

    /// 探测当前操作系统的首选界面语言。
    pub fn system() -> Self {
        Self::from_system_tags(platform::system_locales())
    }
}

/// 统一承载语言上下文的只读来源，允许 `t` 与 `fmt::*` 直接接收 `&App`、`&mut App`、`&Context<T>`、`&mut Context<T>` 或 `&Locale`。
pub trait LocaleSource {
    fn locale(&self) -> Locale;
}

impl LocaleSource for Locale {
    fn locale(&self) -> Locale {
        *self
    }
}

impl LocaleSource for App {
    fn locale(&self) -> Locale {
        current(self)
    }
}

impl<T> LocaleSource for Context<'_, T> {
    fn locale(&self) -> Locale {
        current(self)
    }
}

struct LocaleState(Locale);

impl Global for LocaleState {}

/// 读取当前 App 的生效语言；未初始化时回退简体中文。
pub fn current(cx: &App) -> Locale {
    cx.try_global::<LocaleState>()
        .map_or(Locale::ZhCn, |state| state.0)
}

/// 订阅 App 级语言切换事件（仅在生效语言真正变化时触发）。
pub fn observe<T: 'static>(
    cx: &mut Context<T>,
    callback: impl FnMut(&mut T, &mut Context<T>) + 'static,
) -> Subscription {
    cx.observe_global::<LocaleState>(callback)
}

/// 在窗口上下文中订阅 App 级语言切换事件，供窗口标题等窗口级状态同步更新。
pub fn observe_in<T: 'static>(
    window: &Window,
    cx: &mut Context<T>,
    callback: impl FnMut(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Subscription {
    cx.observe_global_in::<LocaleState>(window, callback)
}

/// 设置当前 App 的生效语言；值未变化时不重复写入。
pub fn set_locale(locale: Locale, cx: &mut App) {
    if cx
        .try_global::<LocaleState>()
        .is_some_and(|state| state.0 == locale)
    {
        return;
    }
    cx.set_global(LocaleState(locale));
}

fn catalog(locale: Locale) -> &'static [String] {
    static ZH_CN: OnceLock<Box<[String]>> = OnceLock::new();
    static EN_US: OnceLock<Box<[String]>> = OnceLock::new();
    let slot = match locale {
        Locale::ZhCn => &ZH_CN,
        Locale::EnUs => &EN_US,
    };
    slot.get_or_init(|| load_catalog(locale))
}

fn load_catalog(locale: Locale) -> Box<[String]> {
    let path = locale.asset_path();
    let source = zcv_assets::text(path).expect("内置语言资源文件必须存在");
    let root: toml::Table = toml::from_str(&source).expect("内置语言资源必须是合法的 TOML");
    let mut entries = HashMap::with_capacity(KEY_COUNT);
    flatten_table("", &root, &mut entries);

    let mut ordered = Vec::with_capacity(KEY_COUNT);
    for &key in &KEY_NAMES {
        let value = entries
            .remove(key)
            .unwrap_or_else(|| panic!("内置语言包 {} 缺少词条：{key}", locale.id()));
        ordered.push(value);
    }
    assert!(
        entries.is_empty(),
        "内置语言包 {} 存在未登记词条：{:?}",
        locale.id(),
        entries.keys().collect::<Vec<_>>()
    );
    ordered.into_boxed_slice()
}

fn flatten_table(prefix: &str, table: &toml::Table, out: &mut HashMap<String, String>) {
    for (key, value) in table {
        let full_key = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            toml::Value::String(text) => {
                let prev = out.insert(full_key.clone(), text.clone());
                assert!(prev.is_none(), "内置语言资源存在重复键：{full_key}");
            }
            toml::Value::Table(nested) => flatten_table(&full_key, nested, out),
            other => panic!("内置语言资源键 {full_key} 只能是字符串或分组表，实际为 {other:?}"),
        }
    }
}

/// 按指定语言查询静态词条（O(1) 数组索引）。
pub fn t_for(locale: Locale, key: TextKey) -> &'static str {
    catalog(locale)[key.0 as usize].as_str()
}

/// 按当前上下文语言查询静态词条（O(1) 数组索引）。
pub fn t(source: &(impl LocaleSource + ?Sized), key: TextKey) -> &'static str {
    t_for(source.locale(), key)
}

fn format_template(locale: Locale, index: usize, args: &[(&str, &dyn Display)]) -> String {
    render_template(catalog(locale)[index].as_str(), args)
}

fn render_template(template: &str, args: &[(&str, &dyn Display)]) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}') {
            let name = &after_open[..close];
            if let Some((_, value)) = args.iter().find(|(k, _)| *k == name) {
                let _ = write!(&mut out, "{value}");
            } else {
                debug_assert!(false, "词条模板缺少参数：{name}（模板：{template}）");
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
            rest = &after_open[close + 1..];
        } else {
            out.push('{');
            rest = after_open;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "tests/i18n_tests.rs"]
mod tests;
