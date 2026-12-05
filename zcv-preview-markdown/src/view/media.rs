//! 异步富媒体渲染器：统一管理代码围栏高亮、KaTeX 数学公式与 Mermaid 图表的后台任务、代次取消与结果缓存。

use std::{collections::HashMap, sync::Arc};

use gpui::{
    AppContext as _, Context, Image, ImageFormat, Pixels, RenderImage, Rgba,
    SMOOTH_SVG_SCALE_FACTOR, Size, SvgRenderer, Task, px, size,
};
use zcv_language::{
    LanguageRegistry, SnippetHighlightCancellation, highlight_snippet_with_cancellation,
};

use crate::document::{Block, BlockKind, Inline};

use super::MarkdownPreviewView;

/// 渲染后的公式或图表：光栅图像与其逻辑尺寸。
///
/// 逻辑尺寸用于在文本流中预留宽度，使公式后的文字继续排在同一行而不是整体换行。
#[derive(Clone)]
pub(super) struct MathImage {
    pub(super) image: Arc<RenderImage>,
    pub(super) size: Size<Pixels>,
}

pub(super) type MathImages = HashMap<String, Result<MathImage, String>>;
pub(super) type MermaidImages = HashMap<String, Result<MathImage, String>>;

pub(super) struct MediaRenderer {
    /// 代码围栏高亮使用的语言注册表；与源码 MultiBuffer 共享同一份。
    language_registry: Arc<LanguageRegistry>,
    code_highlight_generation: u64,
    code_highlight_cancellation: Option<SnippetHighlightCancellation>,
    code_highlight_task: Option<Task<()>>,
    pub(super) math_images: Arc<MathImages>,
    math_content_size: Option<Pixels>,
    math_color: Option<Rgba>,
    math_render_generation: u64,
    math_render_task: Option<Task<()>>,
    pub(super) mermaid_images: Arc<MermaidImages>,
    mermaid_render_generation: u64,
    mermaid_render_task: Option<Task<()>>,
}

impl MediaRenderer {
    pub(super) fn new(language_registry: Arc<LanguageRegistry>) -> Self {
        Self {
            language_registry,
            code_highlight_generation: 0,
            code_highlight_cancellation: None,
            code_highlight_task: None,
            math_images: Arc::new(HashMap::new()),
            math_content_size: None,
            math_color: None,
            math_render_generation: 0,
            math_render_task: None,
            mermaid_images: Arc::new(HashMap::new()),
            mermaid_render_generation: 0,
            mermaid_render_task: None,
        }
    }

    /// 文档块树重建后调用：取消旧任务、重置数学公式缓存并启动新的 Mermaid 与代码高亮后台任务。
    pub(super) fn restart_for_blocks(
        &mut self,
        blocks: &Arc<Vec<Block>>,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        if let Some(cancellation) = self.code_highlight_cancellation.take() {
            cancellation.cancel();
        }
        self.invalidate_math();
        self.start_mermaid_render(blocks, cx);
        self.start_code_highlight(blocks, cx);
    }

    fn invalidate_math(&mut self) {
        self.math_render_generation = self.math_render_generation.wrapping_add(1);
        self.math_content_size = None;
        self.math_color = None;
        self.math_images = Arc::new(HashMap::new());
        self.math_render_task.take();
    }

    fn start_code_highlight(
        &mut self,
        blocks: &Arc<Vec<Block>>,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        self.code_highlight_generation = self.code_highlight_generation.wrapping_add(1);
        let generation = self.code_highlight_generation;
        let cancellation = SnippetHighlightCancellation::default();
        self.code_highlight_cancellation = Some(cancellation.clone());
        let mut blocks = (**blocks).clone();
        let language_registry = Arc::clone(&self.language_registry);
        let highlights = cx.background_spawn(async move {
            highlight_code_blocks(&mut blocks, &language_registry, &cancellation).then_some(blocks)
        });
        self.code_highlight_task = Some(cx.spawn(async move |this, cx| {
            let Some(blocks) = highlights.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                if view.media.code_highlight_generation != generation {
                    return;
                }
                view.document.install_highlighted_blocks(blocks);
                view.media.code_highlight_cancellation = None;
                view.media.code_highlight_task = None;
                cx.notify();
            });
        }));
    }

    fn start_mermaid_render(&mut self, blocks: &[Block], cx: &mut Context<MarkdownPreviewView>) {
        self.mermaid_render_generation = self.mermaid_render_generation.wrapping_add(1);
        let generation = self.mermaid_render_generation;
        let sources = collect_mermaid_sources(blocks);
        self.mermaid_images = Arc::new(MermaidImages::new());
        self.mermaid_render_task.take();
        if sources.is_empty() {
            return;
        }
        let renderer = cx.svg_renderer();
        let render_task = cx.background_spawn(async move {
            sources
                .into_iter()
                .map(|source| {
                    let result = render_mermaid(&source, renderer.clone());
                    (source, result)
                })
                .collect::<MermaidImages>()
        });
        self.mermaid_render_task = Some(cx.spawn(async move |this, cx| {
            let images = render_task.await;
            let _ = this.update(cx, |view, cx| {
                if view.media.mermaid_render_generation != generation {
                    return;
                }
                view.media.mermaid_images = Arc::new(images);
                view.media.mermaid_render_task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn ensure_math_render(
        &mut self,
        blocks: &[Block],
        content_size: Pixels,
        math_color: Rgba,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        if self.math_content_size == Some(content_size) && self.math_color == Some(math_color) {
            return;
        }

        self.math_content_size = Some(content_size);
        self.math_color = Some(math_color);
        self.math_render_generation = self.math_render_generation.wrapping_add(1);
        let generation = self.math_render_generation;
        let math_sources = collect_math_sources(blocks);
        if math_sources.is_empty() {
            self.math_images = Arc::new(MathImages::new());
            self.math_render_task = None;
            return;
        }

        self.math_render_task.take();
        let math_font_size = f64::from(content_size.as_f32());
        let math_color =
            ratex_types::color::Color::new(math_color.r, math_color.g, math_color.b, math_color.a);
        let renderer = cx.svg_renderer();
        let math_task = cx.background_spawn(async move {
            math_sources
                .into_iter()
                .map(|(source, display)| {
                    let result = render_math(
                        &source,
                        display,
                        math_font_size,
                        math_color,
                        renderer.clone(),
                    );
                    (source, result)
                })
                .collect::<MathImages>()
        });
        self.math_render_task = Some(cx.spawn(async move |this, cx| {
            let images = math_task.await;
            let _ = this.update(cx, |view, cx| {
                if view.media.math_render_generation != generation {
                    return;
                }
                view.media.math_images = Arc::new(images);
                view.media.math_render_task = None;
                cx.notify();
            });
        }));
    }
}

pub(super) fn collect_math_sources(blocks: &[Block]) -> HashMap<String, bool> {
    let mut sources = HashMap::new();
    fn collect_inline(inlines: &[Inline], sources: &mut HashMap<String, bool>) {
        for inline in inlines {
            if inline.style.math {
                sources.entry(inline.text.clone()).or_insert(false);
            }
        }
    }
    fn visit(blocks: &[Block], sources: &mut HashMap<String, bool>) {
        for block in blocks {
            match &block.kind {
                BlockKind::Math { source, display } => {
                    sources.entry(source.clone()).or_insert(*display);
                }
                BlockKind::Heading { content, .. } | BlockKind::Paragraph(content) => {
                    collect_inline(content, sources);
                }
                BlockKind::Table { header, rows, .. } => {
                    for cell in header {
                        collect_inline(cell, sources);
                    }
                    for row in rows {
                        for cell in row {
                            collect_inline(cell, sources);
                        }
                    }
                }
                BlockKind::Quote(children) => visit(children, sources),
                BlockKind::List { items, .. } => {
                    for item in items {
                        visit(item, sources);
                    }
                }
                _ => {}
            }
        }
    }
    visit(blocks, &mut sources);
    sources
}

pub(super) fn render_math(
    source: &str,
    _display: bool,
    font_size: f64,
    color: ratex_types::color::Color,
    renderer: SvgRenderer,
) -> Result<MathImage, String> {
    let nodes = ratex_parser::parse(source).map_err(|error| error.to_string())?;
    let layout_options = ratex_layout::LayoutOptions {
        color,
        ..Default::default()
    };
    let layout = ratex_layout::layout(&nodes, &layout_options);
    let list = ratex_layout::to_display_list(&layout);
    let svg = ratex_svg::render_to_svg(
        &list,
        &ratex_svg::SvgOptions {
            font_size,
            padding: 0.0,
            embed_glyphs: true,
            ..Default::default()
        },
    );
    let image = Image::from_bytes(ImageFormat::Svg, svg.as_bytes().to_vec())
        .to_image_data(renderer)
        .map_err(|error| error.to_string())?;
    // SVG 光栅化时按 SMOOTH_SVG_SCALE_FACTOR 放大，逻辑宽度需还原后再用于文本流占位。
    let raw = image.size(0);
    let size = size(
        px(raw.width.0 as f32 / SMOOTH_SVG_SCALE_FACTOR),
        px(raw.height.0 as f32 / SMOOTH_SVG_SCALE_FACTOR),
    );
    Ok(MathImage { image, size })
}

pub(super) fn collect_mermaid_sources(blocks: &[Block]) -> Vec<String> {
    fn visit(blocks: &[Block], sources: &mut Vec<String>) {
        for block in blocks {
            match &block.kind {
                BlockKind::Mermaid { source } if !sources.contains(source) => {
                    sources.push(source.clone())
                }
                BlockKind::Quote(children) => visit(children, sources),
                BlockKind::List { items, .. } => {
                    for item in items {
                        visit(item, sources);
                    }
                }
                _ => {}
            }
        }
    }
    let mut sources = Vec::new();
    visit(blocks, &mut sources);
    sources
}

pub(super) fn render_mermaid(source: &str, renderer: SvgRenderer) -> Result<MathImage, String> {
    let svg = render_mermaid_svg(source)?;
    let image = Image::from_bytes(ImageFormat::Svg, svg.as_bytes().to_vec())
        .to_image_data(renderer)
        .map_err(|error| error.to_string())?;
    let raw = image.size(0);
    let size = size(
        px(raw.width.0 as f32 / SMOOTH_SVG_SCALE_FACTOR),
        px(raw.height.0 as f32 / SMOOTH_SVG_SCALE_FACTOR),
    );
    Ok(MathImage { image, size })
}

pub(super) fn render_mermaid_svg(source: &str) -> Result<String, String> {
    let config = merman::MermaidConfig::from_value(serde_json::json!({
        "htmlLabels": false,
        "flowchart": { "htmlLabels": false },
    }));
    let output = merman::Renderer::new()
        .with_engine(merman::Engine::new().with_site_config(config))
        .render(merman::RenderRequest::svg(
            source,
            merman::OperationControl::new(),
            merman::SvgRequest {
                pipeline: Some(merman::svg::SvgPipeline::resvg_safe()),
                ..Default::default()
            },
        ))
        .map_err(|error| error.to_string())?;
    let merman::RenderOutput::Svg(Some(svg)) = output else {
        return Err("Mermaid 未生成图表".to_owned());
    };
    Ok(svg.svg().to_owned())
}

pub(super) fn highlight_code_blocks(
    blocks: &mut [Block],
    language_registry: &Arc<LanguageRegistry>,
    cancellation: &SnippetHighlightCancellation,
) -> bool {
    for block in blocks {
        if cancellation.is_cancelled() {
            return false;
        }
        match &mut block.kind {
            BlockKind::Code {
                language: Some(language),
                text,
                highlights,
            } => {
                *highlights = highlight_snippet_with_cancellation(
                    language_registry,
                    language,
                    text,
                    cancellation,
                )
            }
            BlockKind::Quote(blocks) => {
                if !highlight_code_blocks(blocks, language_registry, cancellation) {
                    return false;
                }
            }
            BlockKind::List { items, .. } => {
                for item in items {
                    if !highlight_code_blocks(item, language_registry, cancellation) {
                        return false;
                    }
                }
            }
            BlockKind::Heading { .. }
            | BlockKind::Paragraph(_)
            | BlockKind::Code { language: None, .. }
            | BlockKind::Table { .. }
            | BlockKind::Image { .. }
            | BlockKind::Math { .. }
            | BlockKind::Mermaid { .. }
            | BlockKind::Rule => {}
        }
    }
    !cancellation.is_cancelled()
}
