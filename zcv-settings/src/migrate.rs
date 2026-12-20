//! 用户设置文件的自动迁移。
//!
//! 当设置 schema 发生破坏性变更（重命名、删除、结构重组或枚举值变更）时，按引入时间顺序在 `MIGRATIONS` 中追加幂等迁移函数。
//! 迁移在无类型 JSON `Value` 上执行，并通过 `Jsonc::update` 差量写回，保留用户原有注释与排版，且仅在迁移结果通过完整校验后才原子替换原文件。

use std::path::Path;

use anyhow::Result;
use serde_json::{Map, Value};

use super::{
    file::{read_user_settings_file_at, replace_user_settings_file, settings_file},
    jsonc::Jsonc,
    schema::decode,
};

pub(crate) type Migration = fn(&mut Map<String, Value>);

/// 按引入时间顺序执行的幂等迁移规则列表。
///
/// 每条规则必须满足：
/// - 幂等：对已迁移或新版配置重复执行不会产生二次修改；
/// - 冲突保护：新旧键同时存在时以新键为准，不覆盖用户新配置；
/// - 作用域完整：若字段同时存在于 `languages` 覆盖项中，需一并迁移。
pub(crate) const MIGRATIONS: &[Migration] = &[migrate_paper_themes];

fn migrate_paper_themes(object: &mut Map<String, Value>) {
    let Some(Value::Object(theme)) = object.get_mut("theme") else {
        return;
    };
    for (slot, retired, replacement) in [
        ("light", "paper-light", "warm-light"),
        ("dark", "paper-dark", "warm-dark"),
    ] {
        if let Some(Value::String(id)) = theme.get_mut(slot)
            && id == retired
        {
            *id = replacement.to_owned();
        }
    }
}

pub(crate) fn apply(value: &Value, migrations: &[Migration]) -> Value {
    let mut next = value.clone();
    let object = next.as_object_mut().expect("设置文档根节点已校验");
    for migration in migrations {
        migration(object);
    }
    next
}

/// 启动和热重载共用迁移策略。若仍有无效字段，仅在内存投影中应用迁移。
pub(crate) fn load_user_settings_text() -> Result<String> {
    load_and_migrate_at(settings_file())
}

fn load_and_migrate_at(path: &Path) -> Result<String> {
    let text = read_user_settings_file_at(path)?;
    // 无法安全编辑的原文留给加载入口报告，启动日志只读取自己的配置。
    let Ok(source) = Jsonc::parse(&text) else {
        return Ok(text);
    };
    let next = apply(&source.value, MIGRATIONS);
    if next == source.value || decode(&next).is_err() {
        return Ok(text);
    }
    let migrated = source.update(&next)?;
    anyhow::ensure!(
        Jsonc::parse(&migrated)?.value == next,
        "设置迁移未能保留原有内容"
    );
    replace_user_settings_file(path, &migrated)?;
    log::info!(target: "zcv::settings", "已自动迁移用户设置文件：{}", path.display());
    Ok(migrated)
}

#[cfg(test)]
#[path = "tests/migrate_tests.rs"]
mod tests;
