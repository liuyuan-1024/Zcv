# zcv-fs-watch

`zcv-fs-watch` 提供跨平台的操作系统文件系统监听基础设施。

## 职责与边界

- 暴露平台无关的 `Watcher` trait、`FsWatcher` 实现以及 `PathEvent` / `PathEventKind` 事件流，供项目数据层与设置系统等跨域消费方共用。
- 各平台监听后端收敛在 `fs_watcher/platform` 下，对外隐藏系统原生监听差异。
- 只传递原始路径变更信号，不维护目录快照、排除规则或文档状态。

## 验证

```bash
cargo check -p zcv-fs-watch --tests
cargo test -p zcv-fs-watch --lib
```
