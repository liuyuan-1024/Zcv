# zcv-git

`zcv-git` 提供 Git 命令行的同步封装、工作区快照解析与冲突块处理原语。

## 职责与边界

- 通过 `GitRepository` / `RealGitRepository` 封装分支、状态、提交图、修订文本与 hunk 级暂存/回滚操作，支持外部取消句柄（`GitCancellation`）。
- 提供冲突区域解析与选择落盘（`parse_conflict_regions`、`resolve_conflict`）以及状态与差异统计模型。
- 路径规范化与子进程平台差异收敛在私有 `platform` 模块内；不管理异步任务队列、GPUI 实体或 UI 投影（由 `zcv-project::GitStore` 与 `zcv-version-control` 承担）。

## 验证

```bash
cargo check -p zcv-git --tests
cargo test -p zcv-git --lib
```
