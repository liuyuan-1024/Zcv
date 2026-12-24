//! 快捷键加载与解析。
//!
//! 内置平台快捷键解析后直接注册到 GPUI 的键位表。
//! keymap 文件按 JSONC 解析。

use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use anyhow::{Context as _, Result, anyhow};
use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};
use serde::Deserialize;
use serde_json::Value;

mod platform;

/// 查询完整动作（含参数）的应用级提示。按 GPUI 的显示优先级取最后注册的有效绑定。
pub fn display_shortcut(action: &dyn Action, cx: &App) -> Option<String> {
    cx.key_bindings()
        .borrow()
        .bindings_for_action(action)
        .next_back()
        .map(|binding| platform::display_keystrokes(binding.keystrokes()))
}

/// 在应用启动阶段加载并注册当前平台的内置快捷键。
pub fn init(cx: &mut App) -> Result<()> {
    let (source, json) = platform::keymap()?;
    let bindings = load_json(source, &json, cx)?;
    cx.bind_keys(bindings);
    Ok(())
}

fn load_json(source: &str, json: &str, cx: &App) -> Result<Vec<KeyBinding>> {
    let groups: Vec<RawBindingGroup> = serde_json_lenient::from_str(json)
        .with_context(|| format!("{source} 不是合法的 keymap JSONC"))?;

    detect_conflicts(&groups);

    let mut bindings = Vec::new();

    for group in groups {
        // 无上下文的默认组挂在 Workspace 根上下文：它在焦点链中最浅，因而任何面板或内容的专属上下文都会优先于默认快捷键。
        let context_source = group.context.as_deref().unwrap_or("Workspace");
        let context = KeyBindingContextPredicate::parse(context_source).map_err(|error| {
            anyhow!("{source} 包含非法快捷键上下文 {:?}：{error}", group.context)
        })?;
        let context = Rc::new(context);

        for (keys, raw_action) in &group.bindings {
            let action_name = raw_action.name();
            let action = cx
                .build_action(action_name, raw_action.params().cloned())
                .with_context(|| {
                    format!("{source} 的快捷键 {keys:?} 引用了未知或无效 action {action_name:?}")
                })?;
            let binding = KeyBinding::load(keys, action, Some(context.clone()), false, None, cx)
                .map_err(|error| {
                    anyhow!(
                        "{source} 为 action {action_name:?} 配置了非法快捷键 {:?}",
                        error.keystroke
                    )
                })?;

            bindings.push(binding);
        }
    }

    Ok(bindings)
}

// ── 私有辅助函数 ─────────────────────────────────────────────────────

/// JSON 文件的顶层结构：一组快捷键分组。
#[derive(Deserialize)]
struct RawBindingGroup {
    #[serde(default)]
    context: Option<String>,
    /// 键位字符串 → action 名称的映射
    bindings: BTreeMap<String, RawAction>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawAction {
    Name(String),
    WithParams((String, Value)),
}

impl RawAction {
    fn name(&self) -> &str {
        match self {
            Self::Name(name) | Self::WithParams((name, _)) => name,
        }
    }

    fn params(&self) -> Option<&Value> {
        match self {
            Self::Name(_) => None,
            Self::WithParams((_, params)) => Some(params),
        }
    }
}

/// 检测同一 (键位, 上下文) 被映射到不同 action 的冲突并告警。
fn detect_conflicts(groups: &[RawBindingGroup]) {
    let mut seen: HashMap<(&str, Option<&str>), &RawAction> = HashMap::new();
    for group in groups {
        let context = group.context.as_deref();
        for (keys, action) in &group.bindings {
            if let Some(prev) = seen.get(&(keys.as_str(), context)) {
                log::warn!(
                    "快捷键冲突: {keys:15} (ctx: {ctx:12}) → '{}' 和 '{}'，后者覆盖前者",
                    prev.name(),
                    action.name(),
                    ctx = context.unwrap_or("(全局)"),
                );
            }
            seen.insert((keys, context), action);
        }
    }
}

#[cfg(test)]
#[path = "loader/tests/loader_tests.rs"]
mod tests;
