# Zcv

Zcv 是一个面向 AI 时代的独立、高速本地代码阅读、审查与编辑工作台，使用 Rust 与 GPUI 构建。

在 AI 大量生成与修改代码的时代，Zcv 以「看清改了什么 → 理解上下文与影响面 → 接受、局部手改或批注反馈给 AI → 验证结果」为核心工作流，同时保留零切换成本的顺手本地编辑体验。产品设计总纲见 [产品定位与设计](docs/产品定位与设计.md)。

在 macOS 上关闭最后一个窗口后，应用仍会运行；再次点击 Dock 中的图标会重新打开最近项目，若没有有效的最近项目则打开空工作区。使用“退出”命令才会结束应用进程。

macOS 打包版可在 Finder 中作为本地文本文件的打开方式。文件会进入当前工作区；若所有窗口已关闭，则先打开空工作区。

Zcv 无法展示的本地文件会打开一个标签页，可点击「使用本机默认应用打开」交给系统处理。

Windows 版启动时自动把当前 Zcv.exe 注册为本地文件的候选打开程序，无需运行任何脚本；之后可在 Windows“默认应用”设置中按扩展名选择 Zcv。注册的扩展名与 macOS 打包版共用 [`packaging/document-extensions.txt`](packaging/document-extensions.txt)；macOS 由系统的 LaunchServices 自动完成同等注册，还通过 `public.text` 内容类型支持其他文本文件。更换可执行文件位置后，直接启动新位置的 Zcv.exe 一次即可把注册指向新位置；取消注册需删除 `HKCU` 下的 `Software\Classes\Applications\Zcv.exe`、`Software\Classes\Zcv.Document`、`Software\Zcv`、各扩展名 `OpenWithProgids` 中的 `Zcv.Document` 值和 `Software\RegisteredApplications` 中的 `Zcv` 值。文件路径由启动参数传入；Windows 已有 Zcv 进程时，后续启动会把打开请求交给现有进程，并在当前工作区窗口打开文件。目录参数仍作为项目根目录打开。

项目处于快速演进阶段，编辑器核心以既定目标架构为准，优先建立清晰的模块边界、状态所有权和单一数据源，不为错误的历史设计保留兼容层。

## 当前范围

- 本地项目、多文件代码审查、文本编辑、文件搜索、Git 变更、终端与多模态预览（Markdown/Mermaid/公式、SVG、图片、HTML、LaTeX）。
- 语法能力基于 Tree-sitter 与 `.scm` 查询文件。
- 当前不引入实时协作、远程开发、LSP 或内置绑定单一厂商的 AI 对话系统；面向所有外部 AI Agent 保持开放。
- 打包版自动更新支持 macOS Apple Silicon 与 Windows x86_64，更新清单和产物分别经过签名与完整性校验。

自动更新要求完整的应用安装目录与更新辅助程序；通过 Cargo 直接运行源码时不启用自动更新。打包、发布与更新协议见 [`zcv-update`](zcv-update/README.md)。

### 自动保存

在设置窗口的「编辑器」中选择「自动保存」模式。选择「延迟保存」后，可以调整保存延迟。也可以在 `settings.jsonc` 中设置 `autosave`：

- `"off"`（默认）：手动保存。
- `{ "after_delay": { "milliseconds": 1000 } }`：停止编辑指定时间后保存。
- `"on_focus_change"`：焦点离开当前文档时保存该文档。
- `"on_window_change"`：当前窗口失去激活时，保存工作区中有未保存编辑的文件。

延迟保存直接写入编辑后的文本。手动保存与两种失焦保存应用已配置的行尾空白和末尾换行策略。文件在磁盘上被修改或删除时，自动保存会保留编辑并提示处理冲突。

### LaTeX 与 BibTeX

打开 `.bib` 文件即可在普通编辑器中维护文献库。状态栏显示 BibTeX，编辑器支持语法高亮、括号匹配、条目缩进和多行折叠。

打开 `.tex` 源文件后，编辑器工具栏会显示「编译并预览 LaTeX」。点击后，Zcv 保存当前文档，用本机的 `latexmk` 和 XeLaTeX 编译，并用系统默认的 PDF 阅读器打开结果。当前文件须能独立编译。相对路径以源文件所在目录为基准。

需要在本机安装含 `latexmk` 和 XeLaTeX 的 TeX 发行版，并把同时包含两者的目录加入 `PATH`。Zcv 优先使用找到的第一套工具，macOS 也会搜索 MacTeX 的标准目录 `/Library/TeX/texbin`。每次编译直接在 `.zcv-latex/` 下创建独立的临时目录，编译结束后自动清理。成功生成的 PDF 发布到源文件旁的 `.zcv-latex/<文件名>.pdf`，例如 `开题报告.tex` 生成 `.zcv-latex/开题报告.pdf`。编译失败时可从错误提示复制编译输出，上次成功生成的 PDF 仍可查看。

参考文献由 `latexmk` 调度。Zcv 根据实际使用的 XeLaTeX 自动选择工具。MiKTeX 使用其 Unicode 版 BibTeX（`miktex-bibtexu`），TeX Live（包括 MacTeX）使用 `bibtex`。使用 MiKTeX 编译含 BibTeX 参考文献的文档时，需要安装其 BibTeX8bit 组件。

## 开发与运行

### 构建环境

- Rust stable 工具链与 Cargo；工作区采用 Rust 2024 edition。
- Git 命令行工具；应用的 Git 功能通过外部 Git 命令执行。
- macOS：准备 Xcode 与 Metal Toolchain，确保 `xcrun metal -v` 可执行。
- Windows：准备 MSVC 编译工具与 Windows SDK，使用 `x86_64-pc-windows-msvc` 工具链。

平台打包命令、符号归档与脚本验证见[脚本使用说明](scripts/README.md)，CI 装配见[发布流程](.github/workflows/release.yml)。

应用图标以 [`packaging/Zcv.svg`](packaging/Zcv.svg) 为原稿。修改原稿后，在 macOS 上运行 `scripts/generate-app-icons`，重新生成提交到仓库的 `Zcv.icns` 和 `Zcv.ico`。该脚本需要 `rsvg-convert`、`iconutil`、`sips` 和 `python3`。两个平台使用相同的紧凑取景范围；16～64 像素的图片先以四倍尺寸渲染再缩小，减少细节在小尺寸下的失真。macOS 打包时将 `Zcv.icns` 放入 `.app`；Windows 构建时将 `Zcv.ico` 嵌入 `Zcv.exe` 的图标资源 ID 1，打包脚本直接收集该 exe。

### 启动应用

以下命令在项目根目录执行，由 [Cargo 配置](.cargo/config.toml) 定义。

启动开发构建（dev 配置，默认产物目录为 `target/debug`）：

```bash
cargo rd
```

等价于 `cargo run -p Zcv`。Cargo 默认使用 dev 配置，无需 `--debug` 参数；项目已为开发构建配置部分优化。

如果 Windows 上的检出目录带有低完整性标签，仓库内构建的 `Zcv.exe` 会继承该标签，启动后可能无法写入 MiKTeX 等外部工具的用户数据。在普通 PowerShell 中进入项目根目录，把本次构建产物放到仓库外的本地应用数据目录：

```powershell
cargo run -p Zcv --target-dir "$env:LOCALAPPDATA\zcv-target"
```

启动发布构建（release 配置）：

```bash
cargo rr
```

等价于 `cargo run --release -p Zcv`。

## 架构入口

编辑器核心的职责、状态所有权与不变量以 [编辑器架构](docs/编辑器架构.md) 为准，数据流为：

```text
Buffer → LanguageBuffer → MultiBuffer → DisplayMap → Editor → EditorElement
```

普通文件、组合文档、搜索结果与差异视图共用一个 `Editor` 和同一套交互、事务与渲染管线。

修改某个领域前，优先阅读对应模块的 README 与公共入口：

| 模块 | 职责 |
| --- | --- |
| [`zcv-text`](zcv-text/README.md) | 管理权威文本、版本、事务与历史，提供不可变快照。 |
| [`zcv-language`](zcv-language/README.md) | 直接持有文本 `Buffer`，管理 Tree-sitter 解析、语法查询与文本/语法一致快照。 |
| [`zcv-multi-buffer`](zcv-multi-buffer/README.md) | 组织源文档片段，管理组合坐标、源映射与差异投影。 |
| [`zcv-editor`](zcv-editor/README.md) | 显示投影、选择、滚动、输入与事务编排，以及布局、渲染和命中测试。 |
| [`zcv-project`](zcv-project/README.md) | 本地项目、文件文档生命周期、Git 状态与项目级搜索。 |
| [`zcv-activity`](zcv-activity/README.md) | 定义后台活动的状态和读取协议。 |
| [`zcv-workspace`](zcv-workspace/README.md) | `Item`、`Pane`、`Dock`、窗口状态与工作区装配。 |
| [`zcv-ui`](zcv-ui/README.md) | 设计系统与可复用视觉组件。 |
| [`zcv-update`](zcv-update/README.md) | 更新清单、产物校验与跨进程替换事务。 |
| [`zcv`](zcv/src/main.rs) | 应用入口与产品级装配。 |

内部 crate 和需要统一版本的第三方依赖在根 [`Cargo.toml`](Cargo.toml) 的 `workspace.dependencies` 中声明，由使用方通过 `workspace = true` 引用。仅单个 crate 使用且无统一版本需求的第三方依赖可在该 crate 声明。

## 项目级规范

`docs/` 保存跨 crate 且需要统一遵守的产品设计、架构与工程规范：

- [产品定位与设计](docs/产品定位与设计.md)
- [编辑器架构](docs/编辑器架构.md)
- [交互与视觉规范](docs/交互与视觉规范.md)
- [代码与模块规范](docs/代码与模块规范.md)
- [本地数据与诊断](docs/本地数据与诊断.md)
- [跨平台能力边界](docs/跨平台能力边界.md)

协作与修改原则以 [`AGENTS.md`](AGENTS.md) 为准。

## 验证

检查应用编译：

```bash
cargo check -p Zcv
```

根据改动选择受影响的 crate 与相关测试过滤条件。例如，验证搜索栏的替换导航：

```bash
cargo test -p zcv-find find_bar::tests --lib
```

仅运行与修改范围匹配的定向测试；未经开发者明确要求，不运行全量测试。

涉及跨平台行为时，还应运行 [平台边界检查](scripts/check-platform-boundaries)，并分别记录平台无关测试、macOS 原生验证和 Windows 原生验证结果。一个平台的通过结果不能替代另一个平台的运行时验证。
