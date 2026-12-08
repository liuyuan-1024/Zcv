# zcv-path

`zcv-path` 提供跨平台路径语义、稳定项目路径身份与自然排序规则。

## 职责与边界

- 提供 `AbsolutePathBuf`（原生绝对路径）、工作区相对路径与 `DisplayPath` / `ProjectRootId` 等稳定路径类型，隔离操作系统路径差异。
- `AbsolutePathBuf::canonicalize` 移除 Windows 路径不需要的 `\\?\` 前缀，供工作区、Git 与持久化层作为稳定路径身份使用。
- 提供统一的自然路径与目录优先树形排序（`compare_natural_paths`、`compare_tree_entries`），供项目树、变更树与差异组合文档共用。

## 验证

```bash
cargo check -p zcv-path --tests
cargo test -p zcv-path --lib
```
