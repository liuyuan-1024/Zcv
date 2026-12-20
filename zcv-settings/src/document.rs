//! 磁盘文档允许包含无效覆盖。面板只编辑有效投影，差量写回原始值树。
use anyhow::{Result, ensure};
use serde_json::{Value, json};

use crate::{
    jsonc::Jsonc,
    migrate,
    schema::{UserSettingsContent, decode, validate_user_settings},
};

struct InvalidField {
    path: Vec<String>,
    reason: String,
}

pub(crate) struct SettingsDocument {
    source: Jsonc,
    raw: Value,
    valid: UserSettingsContent,
    invalid: Vec<InvalidField>,
}

impl SettingsDocument {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        let source = Jsonc::parse(text)?;
        let raw = migrate::apply(&source.value, migrate::MIGRATIONS);
        let mut invalid = Vec::new();
        let valid = match decode(&raw) {
            Ok(content) => content,
            Err(_) => {
                let mut filtered = raw.clone();
                isolate(&mut filtered, &mut Vec::new(), &mut invalid);
                decode(&filtered)?
            }
        };
        Ok(Self {
            source,
            raw,
            valid,
            invalid,
        })
    }

    pub(crate) fn resolve(
        self,
        previous: &UserSettingsContent,
    ) -> Result<(UserSettingsContent, Option<String>)> {
        if self.invalid.is_empty() {
            return Ok((self.valid, None));
        }
        let previous = serde_json::to_value(previous)?;
        let mut effective = serde_json::to_value(self.valid)?;
        let mut messages = Vec::new();
        for issue in self.invalid {
            let old = issue
                .path
                .iter()
                .try_fold(&previous, |value, key| value.get(key));
            if let Some(old) = old {
                let mut target = &mut effective;
                for key in &issue.path {
                    target = &mut target[key];
                }
                *target = old.clone();
            }
            let location = self
                .source
                .location(&issue.path)
                .map(|(line, column)| format!("（第 {line} 行，第 {column} 列）"))
                .unwrap_or_default();
            messages.push(format!(
                "{}{location}：{}",
                issue.path.join("."),
                issue.reason
            ));
        }
        Ok((
            decode(&effective)?,
            Some(format!(
                "以下设置未生效，保留上次有效值或内置默认值：\n{}",
                messages.join("\n")
            )),
        ))
    }

    pub(crate) fn edit(
        mut self,
        update: impl FnOnce(&mut UserSettingsContent),
    ) -> Result<(String, Self)> {
        let before = serde_json::to_value(&self.valid)?;
        update(&mut self.valid);
        validate_user_settings(&self.valid)?;
        let after = serde_json::to_value(&self.valid)?;
        patch(&mut self.raw, &before, &after);
        let next = self.source.update(&self.raw)?;
        let parsed = Self::parse(&next)?;
        ensure!(
            parsed.source.value == self.raw && parsed.valid == self.valid,
            "设置原文编辑结果与请求的设置不一致"
        );
        Ok((next, parsed))
    }
}

// 仅在整份校验失败时拆分独立覆盖。数组、枚举和具有跨字段约束的日志策略按整体校验。
fn isolate(value: &mut Value, path: &mut Vec<String>, invalid: &mut Vec<InvalidField>) {
    let object = value.as_object_mut().expect("仅拆分设置对象");
    object.retain(|key, child| {
        path.push(key.clone());
        let wrapped = |v: &Value| {
            path.iter()
                .rev()
                .fold(v.clone(), |inner, k| json!({(k): inner}))
        };
        let keep = match decode(&wrapped(child)) {
            Ok(_) => true,
            Err(_)
                if child.is_object()
                    && !(path.len() == 1 && key == "logging")
                    && decode(&wrapped(&json!({}))).is_ok() =>
            {
                isolate(child, path, invalid);
                true
            }
            Err(error) => {
                invalid.push(InvalidField {
                    path: path.clone(),
                    reason: format!("{error:#}"),
                });
                false
            }
        };
        path.pop();
        keep
    });
}

// 只改动面板明确改变的路径，不能用有效投影覆盖整个对象，否则会丢失未知字段。
fn patch(raw: &mut Value, before: &Value, after: &Value) {
    if before == after {
        return;
    }
    if let (Some(target), Some(old), Some(new)) =
        (raw.as_object_mut(), before.as_object(), after.as_object())
    {
        for key in old.keys() {
            if !new.contains_key(key) {
                target.remove(key);
            }
        }
        for (key, value) in new {
            if let Some(previous) = old.get(key) {
                patch(&mut target[key], previous, value);
            } else {
                target.insert(key.clone(), value.clone());
            }
        }
    } else {
        *raw = after.clone();
    }
}
