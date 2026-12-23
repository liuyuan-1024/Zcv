# zcv-preview-svg

`zcv-preview-svg` 把 SVG 源码光栅化为图像预览。

公共入口是 [`src/preview_svg.rs`](src/preview_svg.rs)。

## 职责

- 从源码 `MultiBuffer` 读取文本，在后台按内容缩放光栅化 SVG。
- 识别 SVG 扩展并注册 `PreviewProvider`。
- 渲染预览内容；源码与预览切换由工作区的工具项承担。

## 所有权

- 视图持有光栅化状态与任务句柄，不持有工具栏视图。
- 源码文本由 LanguageBuffer 文档链拥有，MultiBuffer 提供组合投影，视图只读取快照。

源码 Item 由具体预览强引用持有。路径、脏状态、保存、冲突重载和持久化通过 Item 能力直接派生或委托，源事件只经过 `subscribe_to_preview_source` 统一转发一次。关闭源码标签不释放预览仍持有的源文档；格式解析、资源目录和加载任务继续归具体预览，标签选择与关闭编排归 Workspace。直接转发保留显式能力边界，不建立预览基类或宏生成框架。

## 不变量

- 画布预览必须经 `zcv_ui::CanvasViewport` 展示。
- 源码与预览切换由工作区预览编排执行，`zcv_workspace::PreviewControls` 将当前标签的身份交给工作区，预览视图不持有也不返回工具栏视图。
- 光栅化在后台执行，渲染线程不阻塞。
- 光栅化直接产出 GPUI 的 `RenderImage`，沿用 tiny-skia 的去预乘舍入规则并转换为 BGRA；不经 PNG 编码和图片解码中转。图像与光栅比例作为同一结果发布，由预览视图持有。

## 验证

```bash
cargo check -p zcv-preview-svg
cargo test -p zcv-preview-svg
```

画布滚动由 `CanvasViewport` 的单一二维滚动容器统一处理，格式模块不维护滚动位置。平台后端负责 Shift + 滚轮的方向转换，视口保留原生二维输入。
