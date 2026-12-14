//! 用户设置文件的启动期自动迁移。
//!
//! 当设置 schema 发生破坏性变更（重命名、删除、结构重组或枚举值变更）时，按引入时间顺序在 `MIGRATIONS` 中追加幂等迁移函数。
//! 迁移在无类型 JSON `Value` 上执行，并通过 `jsonc::update_value` 差量写回，保留用户原有注释与排版，且仅在迁移结果通过 `parse_user_settings` 校验后才原子替换原文件。

use std::path::Path;

use anyhow::Result;
use serde_json::{Map, Value};

use super::{
    file::{read_user_settings_file_at, replace_user_settings_file, settings_file},
    jsonc,
    schema::parse_user_settings,
};

type Migration = fn(&mut Map<String, Value>);

/// 按引入时间顺序执行的幂等迁移规则列表。
///
/// 每条规则必须满足：
/// - 幂等：对已迁移或新版配置重复执行不会产生二次修改；
/// - 冲突保护：新旧键同时存在时以新键为准，不覆盖用户新配置；
/// - 作用域完整：若字段同时存在于 `languages` 覆盖项中，需一并迁移。
const MIGRATIONS: &[Migration] = &[];

/// 读取用户 `settings.jsonc`，并在启动阶段按顺序执行配置迁移。
pub(crate) fn load_user_settings_text() -> Result<String> {
    load_and_migrate_at(settings_file(), MIGRATIONS)
}

fn load_and_migrate_at(path: &Path, migrations: &[Migration]) -> Result<String> {
    let text = read_user_settings_file_at(path)?;
    if migrations.is_empty() {
        return Ok(text);
    }
    let Some(migrated) = migrate_text(&text, migrations)? else {
        return Ok(text);
    };
    // 迁移后仍无法通过当前 schema 校验时，不覆写磁盘文件，交由正常加载流程报出原始错误。
    if parse_user_settings(&migrated).is_err() {
        return Ok(text);
    }
    replace_user_settings_file(path, &migrated)?;
    log::info!(target: "zcv::settings", "已自动迁移用户设置文件：{}", path.display());
    Ok(migrated)
}

fn migrate_text(text: &str, migrations: &[Migration]) -> Result<Option<String>> {
    // 空文本、语法错误或非对象根节点交由后续 parse_user_settings 处理，迁移阶段不改写。
    let Ok(Value::Object(previous)) = serde_json_lenient::from_str::<Value>(text) else {
        return Ok(None);
    };
    let mut next = previous.clone();
    for migration in migrations {
        migration(&mut next);
    }
    if next == previous {
        return Ok(None);
    }
    jsonc::update_value(text, &Value::Object(previous), &Value::Object(next)).map(Some)
}

#[cfg(test)]
#[path = "tests/migrate_tests.rs"]
mod tests;
