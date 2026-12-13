# zcv-assets

`zcv-assets` 负责在编译期嵌入并统一提供内置静态资源。

## 职责与边界

- 通过 `Assets` 实现 GPUI `AssetSource`，统一提供字体、图标、默认键位 JSON、初始用户设置与内置主题 TOML。
- 提供内置字体注册（`Assets::load_fonts`）、内置主题元数据入口（`BUILTIN_THEME_IDS` / `builtin_themes`）及 UTF-8 文本读取入口（`text`）。
- 只承载静态资源访问，不包含主题解析、设置合并或键位加载逻辑。

## 验证

```bash
cargo check -p zcv-assets --tests
cargo test -p zcv-assets --lib
```
