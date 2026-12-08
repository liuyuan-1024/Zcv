# zcv-settings-window

`zcv-settings-window` 提供独立的可视化设置窗口 `SettingsWindow`。

## 职责与边界

- 读取并展示 `zcv-settings::SettingsStore` 中的有效配置，用户修改通过 `update_user_settings` 写回用户设置文件，不维护第二份独立配置源。
- 复用 `zcv-title-bar` 与 `zcv-ui` 控件构建窗口外观；窗口的打开与唯一实例管理由应用装配层 `zcv` 负责。

## 验证

```bash
cargo check -p zcv-settings-window --tests
```
