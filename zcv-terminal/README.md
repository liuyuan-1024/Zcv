# zcv-terminal

`zcv-terminal` 实现嵌入式终端面板、PTY 生命周期管理与终端网格渲染。

## 职责与边界

- 应用通过 `install` 安装终端面板与新建命令，终端会话的创建、错误反馈与关闭生命周期由本 crate 拥有。
- 新建终端右侧的最大化／还原按钮只请求所属 Dock 切换展示模式，按钮从 Dock 读取状态并随其重绘；最大化、普通高度和区域布局不由终端维护。关闭面板或最后一个终端只隐藏 Dock，重新打开时保留当前会话内的最大化模式。
- 模拟器内核封装 `alacritty_terminal`，按「IO 线程 → 事件通道 → 主线程批处理 → 渲染快照」分层更新；键盘与鼠标协议编码集中在 `mappings` 子模块。
- 遵循 `SettingsStore` 中的终端光标形状、Shell 与主题调色板配置。默认光标形状变化立即应用到所有已打开的终端，无需重建会话；终端程序通过控制序列指定的样式优先，恢复默认样式后使用最新配置。

## 验证

```bash
cargo check -p zcv-terminal --tests
cargo test -p zcv-terminal --lib
```
