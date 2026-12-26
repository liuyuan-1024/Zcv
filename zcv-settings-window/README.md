# zcv-settings-window

`zcv-settings-window` 提供独立的可视化设置窗口 `SettingsWindow`。

## 职责与边界

- 窗口持有设置页的 `ScrollHandle` 和纵向 `Scrollbar`。滑块固定在内容视口右侧的标准留白内，侧栏独立于滚动内容，切换页面时偏移归零。

- 读取并展示 `zcv-settings::SettingsStore` 中的有效配置，用户修改通过 `update_user_settings` 写回用户设置文件，不维护第二份独立配置源。
- 下拉菜单允许重选当前生效值，以修复磁盘中的失效引用。保存成功但仍有其他无效设置时显示警告，保存失败时显示错误及原因。
- 复用 `zcv_ui::TitleBar` 与其他 `zcv-ui` 控件构建窗口外观；窗口的打开与唯一实例管理由应用装配层 `zcv` 负责。

## 验证

```bash
cargo check -p zcv-settings-window --tests
cargo test -p zcv-settings-window --lib
```

数值设置复用可输入的 `Stepper`：展示值保留单位，编辑值不包含单位；Enter 或失焦提交，Esc 取消。整数、小数、正数约束与取值范围由各设置项校验，不把未提交草稿写入设置存储。加减操作与直接输入共用解析和回写入口。
