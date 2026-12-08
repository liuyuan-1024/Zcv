# zcv-title-bar

`zcv-title-bar` 提供跨平台窗口标题栏框架与原生窗口控制按钮布局。

## 职责与边界

- 提供 `TitleBar` 容器，负责标题栏高度计算、拖拽区域与底部分割线，窗口内容由各宿主窗口（`zcv-workspace`、`zcv-settings-window`）传入。
- macOS 交通灯留白、Windows 窗口控制按钮及双击交互收敛在私有 `platform` 模块中，不向业务层暴露平台差异。

## 验证

```bash
cargo check -p zcv-title-bar --tests
cargo test -p zcv-title-bar --lib
```
