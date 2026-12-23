# zcv-path

`zcv-path` 提供跨平台路径语义、稳定项目路径身份与自然排序规则。

## 职责与边界

- `AbsolutePathBuf` 表示原生绝对路径，`ProjectRootId` 标识项目根。`DisplayPath` 从根标签和根内相对路径派生，供界面展示和复制相对路径使用，统一使用 `/` 分隔。
- `AbsolutePathBuf::canonicalize` 移除 Windows 路径不需要的 `\\?\` 前缀，供工作区、Git 与持久化层作为稳定路径身份使用。
- 提供统一的自然路径与目录优先树形排序（`compare_natural_paths`、`compare_tree_entries`），供项目树、变更树与差异组合文档共用。

## 验证

```bash
cargo check -p zcv-path --tests
cargo test -p zcv-path --lib
```
