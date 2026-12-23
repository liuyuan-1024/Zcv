use std::{
    alloc::{GlobalAlloc, Layout, System},
    env, fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System as ProcessSystem, get_current_pid};
mod common;
#[path = "common/injection_stress.rs"]
mod injection_stress;

use common::cached_rust_document;
use injection_stress::cached_injection_stress_document;
use zcv_language::{
    LanguageRegistry, SnippetHighlightCancellation, highlight_snippet_with_cancellation,
};
use zcv_text::{Buffer, BufferConfig, SearchQuery, WordBoundaryPolicy};

struct CountingAllocator;

static MEASURING: AtomicBool = AtomicBool::new(false);
static ALLOCATION_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
static PEAK_LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);

const RELEASE_STABILITY_WINDOW: Duration = Duration::from_millis(100);
const RELEASE_SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
const RELEASE_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            record_allocation(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
        record_deallocation(layout.size());
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(pointer, layout, new_size) };
        if !next.is_null() && MEASURING.load(Ordering::Relaxed) {
            if new_size >= layout.size() {
                record_allocation(new_size - layout.size());
            } else {
                record_deallocation(layout.size() - new_size);
            }
        }
        next
    }
}

fn record_allocation(size: usize) {
    if !MEASURING.load(Ordering::Relaxed) {
        return;
    }
    ALLOCATION_COUNT.fetch_add(1, Ordering::Relaxed);
    ALLOCATED_BYTES.fetch_add(size, Ordering::Relaxed);
    let live = LIVE_BYTES.fetch_add(size, Ordering::Relaxed) + size;
    PEAK_LIVE_BYTES.fetch_max(live, Ordering::Relaxed);
}

fn record_deallocation(size: usize) {
    if !MEASURING.load(Ordering::Relaxed) {
        return;
    }
    let _ = LIVE_BYTES.try_update(Ordering::Relaxed, Ordering::Relaxed, |live| {
        Some(live.saturating_sub(size))
    });
}

#[derive(Serialize)]
struct MemorySample {
    name: String,
    input_bytes: usize,
    rss_before_bytes: u64,
    rss_with_result_bytes: u64,
    rss_after_settle_bytes: u64,
    allocation_count: usize,
    allocated_bytes: usize,
    peak_live_allocation_bytes: usize,
    live_allocation_with_result_bytes: usize,
    live_allocation_after_settle_bytes: usize,
    release_settled: bool,
}

struct RssMeter {
    process_system: ProcessSystem,
    pid: sysinfo::Pid,
}

impl RssMeter {
    fn new() -> Self {
        Self {
            process_system: ProcessSystem::new(),
            pid: get_current_pid().expect("应获取当前进程 PID"),
        }
    }

    fn current(&mut self) -> u64 {
        self.process_system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        self.process_system
            .process(self.pid)
            .map_or(0, sysinfo::Process::memory)
    }
}

/// 等待释放路径中的活跃分配稳定，覆盖语法树等异步释放的结果。
///
/// RSS 是否下降取决于系统分配器是否向操作系统归还页；活跃分配才用于判断结果本身是否仍被保留。
fn wait_for_release_settle() -> bool {
    let deadline = Instant::now() + RELEASE_SETTLE_TIMEOUT;
    let mut previous_live = LIVE_BYTES.load(Ordering::SeqCst);
    let mut stable_since = Instant::now();

    loop {
        if stable_since.elapsed() >= RELEASE_STABILITY_WINDOW {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }

        thread::sleep(RELEASE_POLL_INTERVAL);
        let live = LIVE_BYTES.load(Ordering::SeqCst);
        if live != previous_live {
            previous_live = live;
            stable_since = Instant::now();
        }
    }
}

fn measure<T>(
    rss: &mut RssMeter,
    name: impl Into<String>,
    input_bytes: usize,
    operation: impl FnOnce() -> T,
) -> MemorySample {
    let rss_before_bytes = rss.current();
    ALLOCATION_COUNT.store(0, Ordering::Relaxed);
    ALLOCATED_BYTES.store(0, Ordering::Relaxed);
    LIVE_BYTES.store(0, Ordering::Relaxed);
    PEAK_LIVE_BYTES.store(0, Ordering::Relaxed);
    MEASURING.store(true, Ordering::SeqCst);
    let result = operation();
    let live_allocation_with_result_bytes = LIVE_BYTES.load(Ordering::SeqCst);
    MEASURING.store(false, Ordering::SeqCst);
    let rss_with_result_bytes = rss.current();

    // `SyntaxSnapshot` 等值会把大对象移交后台线程释放；必须在丢弃后继续观测，
    // 否则紧随其后的 RSS 采样只能反映队列尚未消费或分配器保留的页。
    MEASURING.store(true, Ordering::SeqCst);
    drop(result);
    let release_settled = wait_for_release_settle();
    let live_allocation_after_settle_bytes = LIVE_BYTES.load(Ordering::SeqCst);
    MEASURING.store(false, Ordering::SeqCst);

    MemorySample {
        name: name.into(),
        input_bytes,
        rss_before_bytes,
        rss_with_result_bytes,
        rss_after_settle_bytes: rss.current(),
        allocation_count: ALLOCATION_COUNT.load(Ordering::Relaxed),
        allocated_bytes: ALLOCATED_BYTES.load(Ordering::Relaxed),
        peak_live_allocation_bytes: PEAK_LIVE_BYTES.load(Ordering::Relaxed),
        live_allocation_with_result_bytes,
        live_allocation_after_settle_bytes,
        release_settled,
    }
}

fn main() {
    let mut rss = RssMeter::new();
    let mut samples = Vec::new();
    let language_registry = Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ));

    for size in [64 * 1024, 1024 * 1024, 16 * 1024 * 1024] {
        let text = cached_rust_document(size);
        let input_bytes = text.len();
        samples.push(measure(
            &mut rss,
            format!("text_buffer/create/{input_bytes}"),
            input_bytes,
            || Buffer::from_text(text.to_string(), BufferConfig::default()).expect("应创建 Buffer"),
        ));

        let snapshot = Buffer::from_text(text.to_string(), BufferConfig::default())
            .expect("应创建搜索快照")
            .snapshot();
        let literal_query = SearchQuery {
            query: "render_document".to_string(),
            ..Default::default()
        }
        .prepare()
        .expect("搜索查询应能预编译");
        samples.push(measure(
            &mut rss,
            format!("text_buffer/search_literal/{input_bytes}"),
            input_bytes,
            || {
                literal_query
                    .search(&snapshot, WordBoundaryPolicy::default())
                    .expect("搜索应成功")
            },
        ));

        samples.push(measure(
            &mut rss,
            format!("language/highlight_rust_document/{input_bytes}"),
            input_bytes,
            || {
                highlight_snippet_with_cancellation(
                    &language_registry,
                    "rust",
                    text.as_ref(),
                    &SnippetHighlightCancellation::default(),
                )
                .expect("Rust 高亮应成功")
            },
        ));

        // 注入压力测试：病态宏密集语料放大「宏 → 注入 rust 子解析」级联，RSS 峰值主要是 tree-sitter 的 C 侧嵌套子树，非代表性负载，须与代表档对照解读。
        let stress_text = cached_injection_stress_document(size);
        let stress_bytes = stress_text.len();
        samples.push(measure(
            &mut rss,
            format!("language/highlight_injection_stress/{stress_bytes}"),
            stress_bytes,
            || {
                highlight_snippet_with_cancellation(
                    &language_registry,
                    "rust",
                    stress_text.as_ref(),
                    &SnippetHighlightCancellation::default(),
                )
                .expect("注入压力高亮应成功")
            },
        ));
    }

    let output_dir = env::var_os("ZCV_MEMORY_BENCHMARK_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".performance/memory"));
    fs::create_dir_all(&output_dir).expect("应创建内存基准结果目录");
    let label = env::var("ZCV_MEMORY_BENCHMARK_LABEL").unwrap_or_else(|_| "current".to_owned());
    assert!(
        label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "内存基准记录名只能包含 ASCII 字母、数字、连字符和下划线"
    );
    let output_path = output_dir.join(format!("{label}.json"));
    fs::write(
        &output_path,
        serde_json::to_vec_pretty(&samples).expect("应序列化内存基准结果"),
    )
    .expect("应写入内存基准结果");

    for sample in &samples {
        println!(
            "{}: RSS {} -> {} -> {} MiB, 活跃分配 {} -> {} MiB（稳定：{}）, 分配 {} 次 / {} MiB, 峰值活跃分配 {} MiB",
            sample.name,
            sample.rss_before_bytes / 1024 / 1024,
            sample.rss_with_result_bytes / 1024 / 1024,
            sample.rss_after_settle_bytes / 1024 / 1024,
            sample.live_allocation_with_result_bytes / 1024 / 1024,
            sample.live_allocation_after_settle_bytes / 1024 / 1024,
            if sample.release_settled { "是" } else { "否" },
            sample.allocation_count,
            sample.allocated_bytes / 1024 / 1024,
            sample.peak_live_allocation_bytes / 1024 / 1024,
        );
    }
    println!("内存基准结果已写入 {}", output_path.display());
}
