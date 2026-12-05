# zcv-preview-image

`zcv-preview-image` 为栅格图片文件提供独立的画布文件视图。图片内容由 `Project` 拥有的 `ImageDocument` 在后台读取与解码，视图只消费文档句柄。

公共入口是 [`src/preview_image.rs`](src/preview_image.rs)。

## 职责

- 识别图片扩展并注册 `ItemProvider`。
- 在画布预览中按工作区内容缩放显示图片。

## 所有权

文件身份统一从 `ImageDocument` 的规范路径读取，Provider 返回的 `LoadedFile` 与视图的 Item 路径使用同一来源。原生路径和别名可以作为请求输入，但不作为独立的文件身份保存。

- Provider 识别格式并从 Project 加载图片文档，返回持有 `ImageDocument` 的延迟构造器；工作区预览编排决定复用还是创建视图，Provider 不持有长期状态。
- 图片文档由 `Project` 的图片存储按路径拥有并复用；预览视图接收已加载的 `ImageDocument` 并订阅重载事件，不在构造时重新打开文档，也不自行读盘或缓存字节。
- 预览视图持有自己的 `CanvasViewport`（滚动、居中、缩放）。
- 图片视图实现普通 `Item` 并提供文件面包屑；没有源码 Item，也不实现源码派生 `PreviewItem`。
- 固定图片标签通过 `Item` 的文件路径持久化为 `File`，打开和恢复均使用同一个文件 Provider，临时标签由 Pane 排除。

## 不变量

- 画布预览必须经 `zcv_ui::CanvasViewport` 展示，视图显式传入窗口内容缩放，画布不查询工作区状态。
- 视图不自行读取或缓存图片字节；内容加载、磁盘状态与重载由 `Project` 的 `ImageDocument` 承担。

## 验证

```bash
cargo check -p zcv-preview-image
cargo test -p zcv-preview-image
```

画布滚动由 `CanvasViewport` 的单一二维滚动容器统一处理，格式模块不维护滚动位置。平台后端负责 Shift + 滚轮的方向转换，视口保留原生二维输入。
