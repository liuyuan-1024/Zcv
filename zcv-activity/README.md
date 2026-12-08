# zcv-activity

`zcv-activity` 定义后台活动状态与来源订阅协议。

## 职责与边界

- 提供 `ActivitySource` trait、`BackgroundActivity` 与 `ActivityPhase`，作为领域任务生产者与工作区活动指示器之间的稳定协议层。
- 后台任务状态始终由各领域模块自身拥有，消费者仅通过 `observe` 订阅变化并在 `collect` 中读取只读投影。
- 不维护全局任务注册表，不持有任务句柄或调度逻辑。

## 验证

```bash
cargo check -p zcv-activity
```
