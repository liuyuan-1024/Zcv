# zcv-preview-html

`zcv-preview-html` 提供 HTML 文档的外部浏览器预览能力。

## 职责与边界

- 通过 `init` 向工作区注册 `ExternalPreviewProvider`，仅按 `.html` / `.htm` 路径判断格式，由工作区校验单文件源码。
- 仅在文档有未保存修改时调用 `Workspace::save_preview_source`，保存冲突时停止预览。随后通过私有 `platform` 后端调用系统默认浏览器打开文件。
- 不内置浏览器引擎或独立预览 Pane。

## 验证

```bash
cargo check -p zcv-preview-html --tests
cargo test -p zcv-preview-html --lib
```
