# zcv-preview-html

`zcv-preview-html` 提供 HTML 文档的外部浏览器预览能力。

## 职责与边界

- 通过 `init` 向工作区注册 `ExternalPreviewProvider`，支持单文件 `.html` / `.htm` 编辑器条目。
- 触发预览前先保存当前文档，再通过私有 `platform` 后端调用系统默认浏览器打开文件。
- 不内置浏览器引擎或独立预览 Pane。

## 验证

```bash
cargo check -p zcv-preview-html --tests
cargo test -p zcv-preview-html --lib
```
