# zcv-theme

`zcv-theme` 提供界面视觉 token：语义色、语法高亮表、排版、间距与文件图标，以及主题注册表与应用入口 `apply_theme`。

公共入口是 [`src/theme.rs`](src/theme.rs)。主题数据（语义色 + 语法高亮）由 `theme_data` 注册表统一持有，内置主题清单与自描述元数据由 `zcv_assets::builtin_themes` 单一维护。

## 职责

- 解析内置主题文件为运行时可读取的语义色表与语法样式表。
- 提供字号、字体栈与行高推导（打字排版）。
- 提供跨组件共享的间距 token 与文件图标映射。

本 crate 不负责工作区布局、组件渲染或用户设置存储；字号的基础快照由设置层写入，缩放比例由窗口会话持有。

## 所有权

- `theme_data` 是主题文件的唯一解析入口与主题注册表；语义色结构及 `[colors]` 解析由 `color` 承载，配置层的 `ThemeSettings` 由 `zcv-settings` 基于 `zcv_assets::builtin_themes` 校验。
- 当前语义色、语法表与基础排版分别存放在 **App 级 global** 中，随主题/设置整体替换；不保留任何进程级可变主题静态。
- `color::current(cx)`、`syntax::style_table(names, cx)`、`typography::current(cx)` 是各自的读取入口。
- 窗口根 `zcv-workspace::Workspace` 持有 `WindowZoom` 的界面与内容缩放比例；生效排版按基础字号乘比例派生，不回写设置或基础 global。渲染经窗口级入口读取同一快照。

## 不变量

- 同一项视觉事实只有一个权威来源：主题色与语法表来自主题文件，排版基准来自内置设置文件。
- 普通界面控件的悬停、按下和选中共用各主题的固定背景色 `element.highlight`。
- 每套主题在 `[colors]` 内用 `status.green`、`status.yellow`、`status.red` 定义共用状态基色。成功与 Git 新增共用绿，警告与 Git 修改、冲突共用黄，错误与 Git 删除共用红。
- 编辑器 Git 差异块的实心背景、空心背景、边框及词级背景由共用红绿基色按透明度派生。语法高亮和终端 ANSI 调色板各自定义。
- 主题子状态不跨 App 泄漏：每个 App 的主题互不影响。
- 行盒必须容纳字形墨迹（行高 ⊇ 墨迹），溢出裁剪容器不裁字。
- 未注入主题时读取回退到首个内置主题，保证无主题上下文仍可渲染。

## 验证

```bash
cargo check -p zcv-theme
cargo test -p zcv-theme
```
