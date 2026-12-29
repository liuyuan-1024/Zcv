use std::sync::Arc;

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
mod common;
#[path = "common/injection_stress.rs"]
mod injection_stress;

use common::cached_rust_document;
use injection_stress::cached_injection_stress_document;
use zcv_language::{
    LanguageRegistry, SnippetHighlightCancellation, highlight_snippet_with_cancellation,
};

fn language_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ))
}

const DOCUMENT_SIZES: [usize; 3] = [64 * 1024, 1024 * 1024, 16 * 1024 * 1024];

/// 代表性 Rust 文档（宏密度贴近真实源码）的整块高亮，是解读高亮成本的默认档。
fn highlight_rust_document(c: &mut Criterion) {
    let mut group = c.benchmark_group("language/highlight_rust_document");
    let registry = language_registry();

    for size in DOCUMENT_SIZES {
        let text = cached_rust_document(size);
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(text.len()), &text, |b, text| {
            b.iter(|| {
                let highlights = highlight_snippet_with_cancellation(
                    &registry,
                    "rust",
                    black_box(text.as_ref()),
                    &SnippetHighlightCancellation::default(),
                )
                .unwrap();
                black_box(highlights.spans.len());
            });
        });
    }

    group.finish();
}

/// 注入压力测试：病态宏密集语料（约 88 字节/宏）刻意放大「宏 → 注入 rust 子解析」级联。
/// 用于压测注入引擎，非代表性负载；绝对数字须与 `highlight_rust_document` 对照解读。
fn highlight_injection_stress(c: &mut Criterion) {
    let mut group = c.benchmark_group("language/highlight_injection_stress");
    let registry = language_registry();

    for size in DOCUMENT_SIZES {
        let text = cached_injection_stress_document(size);
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(text.len()), &text, |b, text| {
            b.iter(|| {
                let highlights = highlight_snippet_with_cancellation(
                    &registry,
                    "rust",
                    black_box(text.as_ref()),
                    &SnippetHighlightCancellation::default(),
                )
                .unwrap();
                black_box(highlights.spans.len());
            });
        });
    }

    group.finish();
}

criterion_group!(
    language_benches,
    highlight_rust_document,
    highlight_injection_stress
);
criterion_main!(language_benches);
