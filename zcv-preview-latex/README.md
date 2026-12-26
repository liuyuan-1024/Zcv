# zcv-preview-latex

`zcv-preview-latex` 提供 LaTeX 文档编译命令、工具链探测与工作区构建反馈。

## 职责与边界

- 通过 `init` 注册全局构建状态存储与 `ExternalPreviewProvider`，通过 `activity_source` 向工作区活动指示器暴露进行中的编译任务。
- 工作区校验单文件源码，格式匹配只看路径。通过防重入检查后，每次编译前调用 `Workspace::save_preview_source`，冲突时停止。TeX 命令由 `gpui_util::new_std_command` 创建。
- 工具链探测与编译进程执行封装在 `toolchain` 与 `build` 子模块中，构建结果与错误提示通过工作区 Toast 反馈。
- 不内置 PDF 渲染器。

## 验证

```bash
cargo check -p zcv-preview-latex --tests
cargo test -p zcv-preview-latex --lib
```
