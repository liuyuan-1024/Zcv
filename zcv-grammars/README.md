# zcv-grammars

`zcv-grammars` 是 Tree-sitter 语法解析器与 `.scm` 查询资产打包 crate，**零内部 crate 依赖**，集中拥有：

- 20 个 `tree-sitter-*` 语法解析器（`src/grammars.rs`）
- 全部语言的 Tree-sitter 查询资产（`queries/<language>/*.scm`，通过 `src/queries.rs` 的 `query()` 暴露）

依赖方向严格为单向无环 DAG：

```text
zcv-grammars（grammar 解析器 + .scm 查询资产，零内部依赖）
    ↑（仅 dev-dependencies / 应用装配层依赖）
zcv-language（纯 Rust 语言引擎 + 元信息，零 tree-sitter-*、零 .scm）
    ↑
zcv-editor / zcv-project / zcv-preview-markdown / ...
    ↑
zcv（唯一生产装配点：LanguageRegistry::with_grammars(zcv_grammars::builtin_grammars(), zcv_grammars::query)）
```

## 开发期按需编译

核心 5 个 grammar crate（`json`、`toml`、`markdown`、`rust`、`python`，共 6 个语法）始终编入；其余 15 个通过 Cargo feature 控制：

- 默认全量（CI 与发布构建）：`cargo build -p Zcv`
- 开发期核心模式（跳过 15 个按需 grammar 编译）：
  ```bash
  cargo build -p Zcv --no-default-features
  ```
- 按需叠加单门语言：
  ```bash
  cargo build -p Zcv --no-default-features --features zcv-grammars/lang-cpp
  ```

当某门语言的 grammar 在精简构建中未注册时，`zcv-language` 仍保留该语言的名称、词边界和输入配置，仅不构造语法树。

## 新增 grammar

1. 在根 `Cargo.toml` 和 `zcv-grammars/Cargo.toml` 中加入与当前 Tree-sitter 版本兼容的 grammar 依赖。
2. 在 `src/grammars.rs` 的 `builtin_grammars()` 中登记 `(grammar_name, loader)`。
3. 在 `queries/<language>/` 下提供对应 `.scm` 文件，并在 `src/queries.rs` 的 `query()` 中登记映射。
4. 在 `zcv-language` 中补齐对应语言规格（详见 `zcv-language/README.md`）。
