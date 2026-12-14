# zcv-settings

`zcv-settings` 负责用户设置文件的解析、默认值合并、运行时存储与文件变更热重载。

## 职责与边界

- 维护进程唯一的 `SettingsStore` 全局数据源；用户设置 JSONC 文件经 `zcv-fs-watch` 防抖监听并重载，独立设置窗口通过 `update_user_settings` 写入同一文件并复用同一校验生效路径。
- 在应用启动读取设置前自动执行幂等配置迁移（`migrate.rs`），基于 `jsonc.rs` 差量写回并保留用户注释与排版，且仅在通过当前 schema 校验后原子替换原文件。
- 统一定义设置 schema、语言级覆盖配置、启动日志策略（`startup_logging_policy`）与配置目录（`config_dir`）。
- 只提供平台无关的设置事实，不承担具体组件的运行时渲染或类型转换。

## 验证

```bash
cargo check -p zcv-settings --tests
cargo test -p zcv-settings --lib
```
