# zcv-terminal

`zcv-terminal` 实现嵌入式终端面板、PTY 生命周期管理与终端网格渲染。

## 职责与边界

- 应用通过 `install` 安装终端面板与新建命令，终端会话的创建、错误反馈与关闭生命周期由本 crate 拥有。
- `TerminalPanel` 拥有终端列表、内部 Pane 和可选放大能力的状态实体；新建按钮只派发终端命令。右侧的最大化／还原按钮由 Workspace 注册面板时组合，终端不接收或订阅 Dock，不判断停靠位置，也不计算区域布局。关闭面板或最后一个终端只隐藏所属 Dock，再次打开仍使用该面板当前会话内的放大偏好。
- 模拟器内核封装 `alacritty_terminal`，按「IO 线程 → 事件通道 → 主线程批处理 → 渲染快照」分层更新；键盘与鼠标协议编码集中在 `mappings` 子模块。
- 遵循 `SettingsStore` 中的终端光标形状、Shell 与主题调色板配置。默认光标形状变化立即应用到所有已打开的终端，无需重建会话；终端程序通过控制序列指定的样式优先，恢复默认样式后使用最新配置。

## 验证

```bash
cargo check -p zcv-terminal --tests
cargo test -p zcv-terminal --lib
```
