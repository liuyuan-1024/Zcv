# zcv-preview

`zcv-preview` 统一承载文件预览提供者：Markdown、栅格图片、SVG、HTML 与 LaTeX。
公共入口是 [`src/preview.rs`](src/preview.rs)，只重导出各格式的注册入口与 LaTeX 活动源；
各格式的实现位于同名内部模块，共享工作区预览协议、GPUI 视图与 `zcv-ui` 原语，不共享格式状态。

## 公共入口

- `init_markdown(language_registry, cx)`：注册 Markdown 原生预览 Provider；语言注册表由应用装配层注入。
- `init_image(cx)`：注册栅格图片预览 Provider。
- `init_svg(cx)`：注册 SVG 预览 Provider。
- `init_html(cx)`：注册 HTML 外部浏览器预览 Provider。
- `init_latex(cx)`：注册 LaTeX 外部预览 Provider 与全局构建状态；`latex_activity_source(workspace, cx)` 向工作区活动指示器暴露进行中的编译任务。

所有注册入口均可重复调用。应用装配层按需调用各入口，初始化顺序由装配层显式决定。

模块入口：

- Markdown：[`src/markdown.rs`](src/markdown.rs)
- 栅格图片：[`src/image.rs`](src/image.rs)
- SVG：[`src/svg.rs`](src/svg.rs)
- HTML：[`src/html.rs`](src/html.rs)
- LaTeX：[`src/latex.rs`](src/latex.rs)

## 通用边界

源码 Item 由具体预览强引用持有。路径、脏状态、保存、冲突重载和持久化通过 Item 能力直接派生或委托，
源事件只经过 `subscribe_to_preview_source` 统一转发一次。关闭源码标签不释放预览仍持有的源文档；
格式解析、资源目录和加载任务继续归具体预览，标签选择与关闭编排归 Workspace。
直接转发保留显式能力边界，不建立预览基类或宏生成框架。

画布滚动由 `CanvasViewport` 的单一二维滚动容器统一处理，格式模块不维护滚动位置。
平台后端负责 Shift + 滚轮的方向转换，视口保留原生二维输入。

## Markdown

把 Markdown 源码投影为原生块元素预览。

### 职责

- 解析源码 `MultiBuffer` 的 Markdown 文本并渲染为块/行内元素。
- 对代码围栏做语法高亮、对公式和 Mermaid 图表做后台渲染。
- 为每个块记录源码来源区间，为标题生成文档内锚点；点击 `#标题` 链接、从大纲跳转或源码/预览切换时，把 `MultiBufferAnchor` 解析为预览滚动位置。预览位置以锚点保存，不使用裸像素偏移。
- 链接跳转与文本选择共用同一套命中几何（SelectionLayout）：链接区间随渲染登记为可丢弃缓存，鼠标按下时先做链接精确命中（一次按下直接跳转，不落光标，也不依赖跨帧合成的 click 事件），未命中链接才落光标开始选择。
- Markdown 预览支持完整的鼠标选择：拖拽、双击选词、三击选块、Shift+点击扩展、全选与复制；拖拽越过上下边缘时，预览按实际纵向滚动距离延伸选区，到达边界后停止滚动。代码块等内部区域独立管理横向滚动。复制结果是块树投影的纯文本（公式复制为 LaTeX 源码），不包含 Markdown 标记。
- 选区形状与 Editor 完全一致：圆角（行高 15%）、折行段落内的行阶梯过渡、跨行行尾延伸，由 zcv-ui 的共享形状原语（selection_shape）统一提供，两侧不会出现视觉分叉。
- 键盘扩展选区：Shift+方向键从活动端按字素（左右）或渲染行（上下）扩展，固定端在整个键盘序列中保持不变，反向移动越过固定端时选区反向；键位复用 editor 命名空间的 SelectLeft/Right/Up/Down。
- 预览显示选择光标：活动端的渲染投影（2px 竖线，与 Editor 的 bar 光标一致），有焦点、存在锚点且闪烁可见时绘制；单击落定显示在点击处，键盘扩展与拖拽跟随活动端，交互时暂停闪烁，失焦消失。
- 渲染预览内容；源码与预览切换由工作区的工具项承担。

### 所有权

- 视图持有解析后的块、代码高亮任务、公式与 Mermaid 图片缓存，不持有工具栏视图。
- 本地图片经 `Project` 打开为 `ImageDocument`；视图只按 Markdown 图片源字符串持有文档句柄并订阅其重载事件，不持有按路径的图片字节缓存。
- 视图持有预览专属的选择、滚动和命中测试状态；这些状态不修改源码文档，也不进入其他预览类型。
- 选择状态锚定块树投影的稳定文本（SelectableText），跨帧、跨渲染与公式异步加载保持不变；渲染期只重建可丢弃的命中几何缓存（SelectionLayout），公式图片加载不改变选择坐标空间。光标闪烁状态机（BlinkManager）由 zcv-ui 提供，Editor 与预览共用。
- 命中测试覆盖块间隙与内容边界：点击空白按间隙中点归属相邻块，内容上下越界钳制到首末文本端点；公式占位区域按占位中心分界命中到公式源码边界。
- 阅读位置以 `MultiBufferAnchor` 保存；源码/预览标签切换只做一次锚点交接，不建立持续双向像素同步。
- 源码文本由 LanguageBuffer 文档链拥有，MultiBuffer 提供组合投影，视图只读取快照。
- 代码围栏高亮使用的语言注册表来自源码 `MultiBuffer`。

### 不变量

- 行内公式、代码背景与选区共用渲染文本区间到显示行的几何投影；公式只保存占位偏移与图像尺寸，不独立计算换行位置。段落偏移到行内偏移的换算由投影入口统一承担，覆盖显式换行、自动折行和文本对齐。
- 源码 `MultiBuffer` 必须携带语言注册表；缺失即装配顺序错误，显式失败，不静默退化为无高亮。
- 源码与预览切换由工作区预览编排执行，`zcv_workspace::PreviewControls` 将当前标签的身份交给工作区，预览视图不持有也不返回工具栏视图。
- 渲染始终从窗口/工作区读取内容排版。
- 渲染注册的文本单元必须与选择投影的片段一一对应，顺序错配即装配错误，显式失败；空段落、空代码行与空单元格在投影与渲染两侧一致跳过。

## 栅格图片

为栅格图片文件提供独立的画布文件视图。图片内容由 `Project` 拥有的 `ImageDocument` 在后台读取与解码，视图只消费文档句柄。

- 识别图片扩展并注册 `ItemProvider`。
- 在画布预览中按工作区内容缩放显示图片。
- 文件身份统一从 `ImageDocument` 的规范路径读取，Provider 返回的 `LoadedFile` 与视图的 Item 路径使用同一来源。原生路径和别名可以作为请求输入，但不作为独立的文件身份保存。
- Provider 识别格式并从 Project 加载图片文档，返回持有 `ImageDocument` 的延迟构造器；工作区预览编排决定复用还是创建视图，Provider 不持有长期状态。
- 图片文档由 `Project` 的图片存储按路径拥有并复用；预览视图接收已加载的 `ImageDocument` 并订阅重载事件，不在构造时重新打开文档，也不自行读盘或缓存字节。
- 预览视图持有自己的 `CanvasViewport`（滚动、居中、缩放）。
- 图片视图实现普通 `Item` 并提供文件面包屑；没有源码 Item，也不实现源码派生 `PreviewItem`。
- 固定图片标签通过 `Item` 的文件路径持久化为 `File`，打开和恢复均使用同一个文件 Provider，临时标签由 Pane 排除。
- 画布预览必须经 `zcv_ui::CanvasViewport` 展示，视图显式传入窗口内容缩放，画布不查询工作区状态。
- 视图不自行读取或缓存图片字节；内容加载、磁盘状态与重载由 `Project` 的 `ImageDocument` 承担。

## SVG

把 SVG 源码光栅化为图像预览。

- 从源码 `MultiBuffer` 读取文本，在后台按内容缩放光栅化 SVG。
- 识别 SVG 扩展并注册 `PreviewProvider`。
- 渲染预览内容；源码与预览切换由工作区的工具项承担。
- 视图持有光栅化状态与任务句柄，不持有工具栏视图。
- 源码文本由 LanguageBuffer 文档链拥有，MultiBuffer 提供组合投影，视图只读取快照。
- 画布预览必须经 `zcv_ui::CanvasViewport` 展示。
- 光栅化在后台执行，渲染线程不阻塞。
- 光栅化直接产出 GPUI 的 `RenderImage`，沿用 tiny-skia 的去预乘舍入规则并转换为 BGRA；不经 PNG 编码和图片解码中转。图像与光栅比例作为同一结果发布，由预览视图持有。

## HTML

提供 HTML 文档的外部浏览器预览能力。

- 通过 `init_html` 向工作区注册 `ExternalPreviewProvider`，仅按 `.html` / `.htm` 路径判断格式，由工作区校验单文件源码。
- 仅在文档有未保存修改时调用 `Workspace::save_preview_source`，保存冲突时停止预览。随后通过私有 `platform` 后端调用系统默认浏览器打开文件。
- 不内置浏览器引擎或独立预览 Pane。

## LaTeX

提供 LaTeX 文档编译命令、工具链探测与工作区构建反馈。

- 通过 `init_latex` 注册全局构建状态存储与 `ExternalPreviewProvider`，通过 `latex_activity_source` 向工作区活动指示器暴露进行中的编译任务。
- 工作区校验单文件源码，格式匹配只看路径。通过防重入检查后，每次编译前调用 `Workspace::save_preview_source`，冲突时停止。TeX 命令由 `gpui_util::new_std_command` 创建。
- 工具链探测与编译进程执行封装在 `toolchain` 与 `build` 子模块中，构建结果与错误提示通过工作区 Toast 反馈。
- 不内置 PDF 渲染器。

## 验证

```bash
cargo check -p zcv-preview --tests
cargo test -p zcv-preview --lib
```

可按模块过滤，例如 `cargo test -p zcv-preview --lib markdown::`、`image::`、`svg::`、`html::`、`latex::`。
