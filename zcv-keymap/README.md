# zcv-keymap

`zcv-keymap` 加载平台内置 keymap，将解析完成的绑定直接交给 GPUI 的 `Keymap`。

公共入口是 [`src/keymap.rs`](src/keymap.rs)。

## 职责

- 读取平台对应的内置 keymap 文件（支持 JSONC 行注释）。
- 把键位解析为 `gpui::KeyBinding` 并注册到 App。
- 维护“action → 显示快捷键文本”的查询，供 UI 装配层展示。

本 crate 不负责命令实现，也不定义组件。

## 所有权

- GPUI 的 `App` 持有唯一的键位表。加载器完成全部解析后一次性注册，不保存绑定副本。
- `display_shortcut(action, cx)` 按完整动作（含参数）查询当前键位表，取最后注册的有效绑定并按平台格式显示。该查询提供应用级提示，不判断当前焦点能否执行动作。

## 不变量

- 未知或非法 action 必须使加载失败，不能静默跳过。
- 设计系统组件不直接依赖本 crate；调用方用 `display_shortcut(action, cx)` 解析文本后注入组件。

## 验证

```bash
cargo check -p zcv-keymap
cargo test -p zcv-keymap
```
