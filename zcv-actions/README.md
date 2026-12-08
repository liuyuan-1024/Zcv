# zcv-actions

`zcv-actions` 集中声明全局 GPUI `Action` 与用户可见命令元数据。

## 职责与边界

- 统一定义所有跨 crate 共享的动作及其命名空间，保持零业务实现依赖，避免各面板与编辑器互相依赖。
- 命名空间与内置 keymap JSON 保持一致；通过 `commands()` 暴露命令面板所需的标题与说明。
- 不包含任何动作处理逻辑或快捷键绑定。

## 验证

```bash
cargo check -p zcv-actions --tests
cargo test -p zcv-actions --lib
```
