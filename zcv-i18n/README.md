# zcv-i18n

`zcv-i18n` 提供 Zcv 的资源驱动国际化、跨平台系统语言检测与 App 级语言状态。

## 职责与边界

- 从 `zcv-assets` 内嵌的 `assets/locales/zh-CN.toml` 与 `assets/locales/en-US.toml` 一次性加载只读词典表（单一数据源），不引入重型运行时引擎。
- 提供极简查询与命名占位符格式化入口：`t(cx, "section.key")`、`t_for(locale, "section.key")` 与 `tf!(cx, "section.key", arg = value)`。
- 维护 GPUI App 级 `Global` 语言状态（`current` / `set_locale`），不保留进程级可变静态，确保多 `App` 测试互不污染。
- 通过私有平台后端（`platform.rs`）检测操作系统首选语言并规范化为 `Locale`。
- 通过单元测试强制校验所有内置语言包的 key 集合与占位符集合 100% 对齐、无空值。

## 验证

```bash
cargo check -p zcv-i18n --tests
cargo test -p zcv-i18n --lib
```
