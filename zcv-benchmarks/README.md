# zcv-benchmarks

固定文本与组合规模，测量文本、显示投影和编辑帧的 CPU 与内存成本。基准不能代替原生窗口的帧率验证。

## 快速开始

### Criterion CPU 基准

- `zcv-benchmarks`：`text_buffer`、`language_highlighting`、`multi_buffer`、`editor_display`
- `zcv-text`：`insertion_index`、`history_index`

```bash
# 运行单个基准文件（--offline 避免联网检查）
cargo bench --offline -p zcv-benchmarks --bench text_buffer
cargo bench --offline -p zcv-benchmarks --bench language_highlighting
cargo bench --offline -p zcv-benchmarks --bench multi_buffer
cargo bench --offline -p zcv-benchmarks --bench editor_display
cargo bench --offline -p zcv-text --bench insertion_index

# 按名称过滤并快速采样
cargo bench --offline -p zcv-benchmarks --bench text_buffer -- 'text_buffer/create' --quick

# 保存与对比基线
cargo bench --offline -p zcv-benchmarks --bench text_buffer -- --save-baseline before
cargo bench --offline -p zcv-benchmarks --bench text_buffer -- --baseline before
```

### 内存与分配基准

```bash
# 运行全量内存基准（结果默认写入 .performance/memory/current.json）
cargo bench --offline -p zcv-benchmarks --bench memory

# 按子串过滤单个或部分场景
cargo bench --offline -p zcv-benchmarks --bench memory -- text_buffer/create

# 自定义输出目录与标签名
ZCV_MEMORY_BENCHMARK_HOME=.performance/memory ZCV_MEMORY_BENCHMARK_LABEL=before \
  cargo bench --offline -p zcv-benchmarks --bench memory

# zcv-text 底层索引分配计数
cargo bench --offline -p zcv-text --bench insertion_index_allocations
cargo bench --offline -p zcv-text --bench history_index_allocations
```

## 组合文档滚动

`editor_display` 的 `editor/diff_scroll_render_frame` 覆盖暂存、未暂存、词级差异及大新增块。GPUI 测试上下文默认关闭自动换行；`render_only` 只计绘制调用，`input_to_frame` 计滚轮输入到测试绘制。连续滚动交替改变方向，避免长期钳制在文首或文尾；`jump_to_warmed_region` 是反复跳入已经访问的区域，不能解释为首次进入的冷成本。

```bash
cargo bench --offline -p zcv-benchmarks --bench editor_display -- 'editor/diff_scroll_render_frame/word_diff/unstaged/16/input_to_frame' --quick
```

滚动和重排的正确性由 `zcv-editor` 的行为测试验证；耗时测量使用下面的真实执行器探针。耗时受机器负载影响，应在没有并行构建时重复运行，按相同构建、缓存状态和场景比较。

原生 release 验收需使用同一组文件、窗口宽度与字体，分别检查连续滚动、快速大跳转、编辑后滚动和调整窗口宽度，并用主线程采样与帧时间确认。

### 真实 dispatcher 原生探针

native_dispatcher_scroll_probe 用 Application::with_platform(current_platform(false)) 打开真实窗口，前后台任务由平台真实执行器调度，因此不会把测试调度器在 simulate_event 里排空后台重排的耗时误算成滚轮处理延迟。它分别报告注册下一帧回调、window.dispatch_event(ScrollWheel)、派发到绘制、测量到绘制的分布，并用一个只计数的滚动监听确认编辑器实际消费了滚动事件。

```bash
cargo bench --offline -p zcv-benchmarks --bench native_dispatcher_scroll_probe
ZCV_PROBE_FILES=300 ZCV_PROBE_INITIAL=10 cargo bench --offline -p zcv-benchmarks --bench native_dispatcher_scroll_probe
```

- ZCV_PROBE_FILES：组合文档文件数，默认 300。
- ZCV_PROBE_INITIAL：窗口打开时先挂载的文件数；其余文件在窗口打开后逐个 add_diff，用于复现边加载边滚动，默认等于 FILES（全部预置）。
- ZCV_PROBE_STAGED：true/1 使用只读暂存组合文档。

该探针把 dispatch_event 与真实帧回调分开计时，是判断「滚轮事件里是否发生重排」的准入门槛；它不覆盖 DiffView 宿主控件、Git 修订加载与语法高亮，完整产品链路仍需主线程采样确认。

## 正确性与生命周期

定向回归分别验证稳定 Anchor、局部块拼接、关闭软换行的行 patch、异步重排取消、滚动快照复用、批量折叠事件及高亮缓存的预算淘汰。换行器归还 GPUI 池后，字体宽度缓存由文本系统保留；释放检查应验证反复取消后池规模稳定、文档和任务输入释放，不能要求文本系统的引用计数恢复到创建池之前。
