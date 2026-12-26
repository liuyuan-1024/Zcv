# zcv-text

Zcv 的纯文本内核：文本存储、坐标模型、事务变异、历史系统与只读快照。

它不负责 UI 渲染、文件读写、语法树、项目索引、搜索、LSP 或协作。

`Buffer` 的权威文本统一使用 LF：构造、外部文本替换和事务编辑都会将 CRLF、孤立 CR 转为 LF，再建立版本、坐标、编辑日志与历史。`Buffer` 在构造和外部替换前识别首个 LF 的格式，持有独立的 `LineEnding` 元数据，并随 `Snapshot` 传递；无 LF 的文件使用 LF。修改换行格式不推进文本版本，不改写正文或产生文本历史。文件边界保存时按快照的 LF／CRLF 格式输出；源坐标和 diff 修订正文始终使用规范化后的 LF。

`RopeStorage` 基于单棵 `SumTree<Chunk>` 承载文本内容与多维摘要（字节、字符、UTF-16、换行、最长行），其构造只接收 `Buffer` 已规范化的文本，变异只消费已规范化的 `EditList`；坐标换算与行尾逻辑按 LF 不变量实现。`TextRead` 不提供换行风格查询。通用移动与切片函数仍接受独立的只读适配器，因此保留原始 CRLF 所需的边界语义；这不改变 Markdown 块投影的复制文本。

`Snapshot` 可以只读规划保存时的行尾空白删除和最终换行编辑；是否执行由文件保存策略决定，结果必须通过普通 `Buffer` 事务提交。空文件不生成最终换行编辑。

## 版本、编辑日志与片段索引

一次文本修改必须经过带版本校验的事务；提交后同步推进两类追踪结构：

- **编辑日志（`EditLog`）**：以持久树保存带文本的净编辑，供 `edits_since` 增量同步与 undo/redo 回放使用；受 `max_edit_history_entries` / `max_edit_history_bytes` 从最老端裁剪。追加与裁剪共享未变化的旧节点。
- **片段索引（`InsertionIndex`）**：以单棵带版本摘要（`max_version`）的 `SumTree<Fragment>` 按稳定 `Locator` 顺序记录所有文本片段的插入/删除操作与撤销计数，永不裁剪。快照与旧版本共享未变子树；`Anchor` 稳定文档序比较、O(log F) `Anchor::resolve_in` 坐标解析、`coordinate_edits_since` 增量坐标合成，以及全局与锚点范围的 `has_edits_since` 查询统一由此单棵树服务。

外部文本更新先计算旧、新文本的差异，再作为普通事务提交；只有差异本身覆盖全文时，订阅才收到全文替换编辑。不存在独立的 `reset`、内容代际或重锚路径。`Anchor::resolve_in` 直接在 `SumTree<Fragment>` 中解析已绑定插入身份的锚点；目标快照比锚点更旧时返回显式错误（`AnchorError::TargetBeforeSource`）。

`edits_since` 的 `TextError::VersionEvicted` 只表示带文本批次已退出编辑日志窗口，不再影响长期锚点解析与坐标补丁合成。

## 历史可见性与派生快照

`Snapshot` 是唯一读取边界，提供 T-7 要求的版本查询：

- `has_edits_since`：按 fragment 可见性语义判断自旧版本以来可见片段集合是否变化（插入后删除判为无编辑）。
- `has_edits_since_in_range`：按源 `Anchor` 范围判断片段可见性是否变化，不依赖带文本编辑日志的保留窗口。
逆编辑在进入历史的事务与 undo/redo 回放中保留，放弃历史的事务不保留；目标版本退出编辑日志窗口时相关查询返回 `TextError::VersionEvicted`。

## 文本存储与多维摘要

`TextSummary` 是一段文本的多维长度摘要：字节、Unicode scalar、UTF-16 code unit、换行数、首行/末行字符数、末行 UTF-8 字节数与最长行，语义对齐 `text::TextSummary` 的 `longest_row` 维度。

`TextSummary` 直接作为 `RopeStorage` 中 `SumTree<Chunk>` 的节点摘要，随文本编辑同树单遍维护，不再维护独立的 `LineIndex`。`Snapshot::text_summary_for_range` 按 byte range 在 `SumTree<Chunk>` 上 O(log n) 聚合区间摘要，只切分首尾局部 chunk，中间子树直接复用预聚合摘要。

T-9 的基线派生入口是 `Buffer::snapshot_with_edits` 与 `Buffer::fast_forward`：前者在只读基线上规划出完整派生状态（存储、编辑日志、片段索引、历史与会话）并返回 `EditedBufferSnapshot`，不推进主文档；后者在主文档版本仍等于派生基线时整体换入该状态并发布订阅批次，版本已前进则返回 `TransactionError::VersionMismatch`，调用方丢弃过期结果。外部文本更新（`replace_text`）与 Git 修订刷新都经这条路径。

## 关键类型

- `Buffer`：文本内容、版本、事务管线与历史的唯一可写所有者；保存点与 dirty 归语言层 `LanguageBuffer`，文本层只提供 `has_edits_since` 查询。
- `Snapshot`：不可变、可廉价克隆的读取边界，携带版本；也是构造已绑定稳定身份 `Anchor` 的唯一入口（`anchor_before` / `anchor_after` / `anchor_range_inside` / `anchor_range_outside`）。
- `TextSummary`：文本多维长度摘要；`Snapshot::text_summary_for_range` 的返回类型。
- `EditedBufferSnapshot`：`snapshot_with_edits` 规划的完整派生状态，等待 `fast_forward` 版本校验后整体换入。
- `Anchor`：绑定版本、吸附方向与稳定插入身份的稳定位置，不持有 Buffer；支持 O(log F) 坐标解析与不解析文本坐标的文档序比较。
- `EditLog` / `InsertionIndex`：有界带文本编辑日志与单棵 `SumTree<Fragment>` 版本化片段索引，在同一次提交推进。

## 验证

```bash
cargo test -p zcv-text <相关测试过滤条件>
```
