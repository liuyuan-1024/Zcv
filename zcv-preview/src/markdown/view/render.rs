//! Markdown 块元素、行内文本（含选区/光标/行内公式绘制）、代码行、公式与图表渲染。

use std::{
    cell::RefCell,
    collections::HashMap,
    ops::Range,
    panic::Location,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, App, Bounds, Corners, Element, ElementId, Entity, FontStyle, FontWeight,
    GlobalElementId, HighlightStyle, Hsla, InspectorElementId, InteractiveText, LayoutId,
    ObjectFit, Pixels, RenderImage, Size, StatefulInteractiveElement, StrikethroughStyle,
    StyledImage, StyledText, TextAlign, TextLayout, UnderlineStyle, Window, div, fill, img, point,
    prelude::*, px, size,
};
use pulldown_cmark::Alignment;
use zcv_language::{HighlightSpan, SnippetHighlights};
use zcv_multi_buffer::MultiBufferAnchor;
use zcv_project::ImageDocument;
use zcv_theme::{color, fixed, scale, syntax, typography};
use zcv_ui::{
    Surface, Text,
    selection::{
        SelectionContourLine, paint_selection_segment, selection_corner_radius,
        selection_line_end_overshoot, selection_segment_shapes,
    },
};
use zcv_workspace::OpenPathCallback;

use crate::markdown::{
    document::{Block, BlockKind, Inline, InlineStyle},
    selection::{PlaceholderMap, RenderSelection, RunLink, SelectionLayout},
};

use super::media::{MathImages, MermaidImages};
use zcv_i18n::{fmt, t};

const INLINE_CODE_CHIP_VERTICAL_INSET: f32 = 0.1;
const INLINE_CODE_CHIP_CORNER_RADIUS: Pixels = px(4.);
/// 行内公式在文本流中预留宽度时使用的不可断行空格。
pub(super) const MATH_PLACEHOLDER: char = '\u{00A0}';

pub(super) struct MarkdownRenderContext<'a> {
    /// 本地图片源字符串到图片文档的解析结果；渲染只读取文档内容句柄。
    pub(super) image_documents: &'a HashMap<String, Entity<ImageDocument>>,
    pub(super) type_scale: typography::Typography,
    pub(super) math_images: &'a MathImages,
    pub(super) mermaid_images: &'a MermaidImages,
    pub(super) selection_layout: &'a Rc<RefCell<SelectionLayout>>,
    /// 本帧的选区快照；绘制只读，不写回选择状态。
    pub(super) selection: Option<Range<usize>>,
    /// 本帧的光标偏移快照（活动端）；有焦点且闪烁可见时为 Some。
    pub(super) caret: Option<usize>,
    pub(super) window: &'a Window,
    pub(super) cx: &'a App,
}

pub(super) fn render_block(
    block: &Block,
    next_key: &mut usize,
    list_depth: usize,
    namespace: usize,
    render_context: &MarkdownRenderContext<'_>,
) -> AnyElement {
    let type_scale = render_context.type_scale;
    let math_images = render_context.math_images;
    let cx = render_context.cx;
    let key = *next_key;
    *next_key += 1;
    match &block.kind {
        BlockKind::Heading { level, content, .. } => {
            let size = heading_size(*level, type_scale);
            let line_height = heading_line_height(*level, size, type_scale)
                .max(inline_math_height(content, math_images).unwrap_or(Pixels::ZERO));
            div()
                .text_size(size)
                .line_height(line_height)
                .font_weight(FontWeight::BOLD)
                .child(render_inline(content, key, render_context))
                .into_any_element()
        }
        BlockKind::Paragraph(content) => div()
            .whitespace_normal()
            .line_height(
                type_scale
                    .content_line()
                    .max(inline_math_height(content, math_images).unwrap_or(Pixels::ZERO)),
            )
            .child(render_inline(content, key, render_context))
            .into_any_element(),
        BlockKind::Code {
            language,
            text,
            highlights,
        } => {
            let mut code = Surface::inline(cx)
                .bg(color::current(cx).canvas_secondary)
                .border_color(color::current(cx).border_variant)
                .control_shell()
                .p(scale::S12)
                .font(typography::content_font())
                .text_size(type_scale.content_size())
                .flex()
                .flex_col();
            if let Some(language) = language {
                code = code.child(
                    Text::sm_muted(render_context.window, cx)
                        .mb(scale::S8)
                        .child(language.clone()),
                );
            }
            let styles = highlights
                .as_ref()
                .map(|highlights| syntax::style_table(&highlights.capture_names, cx));
            let mut line_start = 0;
            let mut highlight_index = 0;
            for line in crate::markdown::document::code_lines(text) {
                let line_end = line_start + line.len();
                code = code.child(div().child(render_code_line(
                    line,
                    line_start..line_end,
                    highlights.as_ref(),
                    styles.as_deref(),
                    &mut highlight_index,
                    render_context,
                )));
                line_start = line_end + 1;
            }
            code.into_any_element()
        }
        BlockKind::Quote(blocks) => {
            let children = blocks
                .iter()
                .map(|block| render_block(block, next_key, list_depth, namespace, render_context))
                .collect::<Vec<_>>();
            div()
                .border_l_2()
                .border_color(color::current(cx).border)
                .pl(scale::S12)
                .flex()
                .flex_col()
                .gap(scale::S16)
                .text_color(color::current(cx).text_muted)
                .children(children)
                .into_any_element()
        }
        BlockKind::List { start, items } => {
            let marker_width = list_marker_width(*start, items.len(), type_scale);
            let children = items
                .iter()
                .enumerate()
                .map(|(item_index, item)| {
                    let marker_text = start.map_or_else(
                        || "•".to_owned(),
                        |start| format!("{}.", start + item_index as u64),
                    );
                    // 项头只占第一行的高度并顶端对齐，避免多行内容的项头被垂直居中。
                    let first_line_height = item
                        .first()
                        .map(|block| block_line_height(block, type_scale, math_images))
                        .unwrap_or_else(|| type_scale.content_line());
                    let mut item_children = item
                        .iter()
                        .map(|block| {
                            render_block(block, next_key, list_depth + 1, namespace, render_context)
                        })
                        .collect::<Vec<_>>()
                        .into_iter();
                    let marker_gap = scale::to_pixels(scale::S4, render_context.window);
                    let mut content = div().flex().flex_col().gap(scale::S4);
                    if let Some(first_child) = item_children.next() {
                        // 项头绝对定位到项首行顶端，避免被 flex 拉伸后垂直居中到多行内容中间。
                        content = content.child(
                            div()
                                .relative()
                                .w_full()
                                .flex()
                                .line_height(first_line_height)
                                .child(
                                    div()
                                        .debug_selector(|| "markdown-list-marker".into())
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .w(marker_width)
                                        .h(first_line_height)
                                        .line_height(first_line_height)
                                        .text_left()
                                        .text_color(color::current(cx).text_muted)
                                        .child(marker_text.clone()),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "markdown-list-item-content".into())
                                        .flex_1()
                                        .min_w_0()
                                        .pl(marker_width + marker_gap)
                                        .child(first_child),
                                ),
                        );
                    } else {
                        content = content.child(
                            div()
                                .w(marker_width)
                                .flex_none()
                                .line_height(first_line_height)
                                .text_left()
                                .text_color(color::current(cx).text_muted)
                                .child(marker_text.clone()),
                        );
                    }
                    content.children(item_children)
                })
                .collect::<Vec<_>>();
            div()
                .when(list_depth > 0, |list| list.pl(scale::S16))
                .flex()
                .flex_col()
                .gap(scale::S4)
                .children(children)
                .into_any_element()
        }
        BlockKind::Table {
            alignments,
            header,
            rows,
        } => {
            let mut table = Surface::inline(cx)
                .transparent_bg()
                .control_shell()
                .id(ElementId::named_usize(
                    format!("markdown-table-{namespace}"),
                    key,
                ))
                .w_full()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .flex()
                .flex_col();
            if !header.is_empty() {
                table = table.child(render_table_row(
                    header,
                    alignments,
                    true,
                    next_key,
                    render_context,
                ));
            }
            for row in rows {
                table = table.child(render_table_row(
                    row,
                    alignments,
                    false,
                    next_key,
                    render_context,
                ));
            }
            table.into_any_element()
        }
        BlockKind::Image { source, alt } => {
            render_image(source, alt, render_context.image_documents, cx)
        }
        BlockKind::Math { source, display } => {
            render_math_block(source, *display, key, math_images, cx)
        }
        BlockKind::Mermaid { source } => {
            render_mermaid_block(source, namespace, key, render_context.mermaid_images, cx)
        }
        BlockKind::Rule => div()
            .h(fixed::HAIRLINE)
            .w_full()
            .bg(color::current(cx).border)
            .into_any_element(),
    }
}

/// 行内公式的最大逻辑高度。
///
/// 公式图像高于正文行高时需要把所在行撑高，否则相邻行会重叠。
pub(super) fn inline_math_height(content: &[Inline], math_images: &MathImages) -> Option<Pixels> {
    content
        .iter()
        .filter(|inline| inline.style.math)
        .filter_map(|inline| math_images.get(&inline.text))
        .filter_map(|result| result.as_ref().ok())
        .map(|math| math.size.height)
        .max()
}

/// 块首行的有效行高；列表项头据此对齐到首行。
pub(super) fn block_line_height(
    block: &Block,
    type_scale: typography::Typography,
    math_images: &MathImages,
) -> Pixels {
    match &block.kind {
        BlockKind::Heading { level, content, .. } => {
            let size = heading_size(*level, type_scale);
            heading_line_height(*level, size, type_scale)
                .max(inline_math_height(content, math_images).unwrap_or(Pixels::ZERO))
        }
        BlockKind::Paragraph(content) => type_scale
            .content_line()
            .max(inline_math_height(content, math_images).unwrap_or(Pixels::ZERO)),
        _ => type_scale.content_line(),
    }
}

fn list_marker_width(
    start: Option<u64>,
    item_count: usize,
    type_scale: typography::Typography,
) -> Pixels {
    let marker_char_count = list_marker_char_count(start, item_count);
    // 标记列按字符数预留，正文与编号之间只保留布局间距。
    type_scale.content_size() * (marker_char_count as f32 * 0.6)
}

pub(super) fn list_marker_char_count(start: Option<u64>, item_count: usize) -> usize {
    start.map_or(1, |start| {
        let last_marker = start.saturating_add(item_count.saturating_sub(1) as u64);
        last_marker.to_string().len() + 1
    })
}

fn render_image(
    source: &str,
    alt: &str,
    image_documents: &HashMap<String, Entity<ImageDocument>>,
    cx: &App,
) -> AnyElement {
    let fallback_alt = alt.to_owned();
    let muted = color::current(cx).text_muted;
    let image: AnyElement = if source.starts_with("http://")
        || source.starts_with("https://")
        || source.starts_with("data:")
    {
        img(source.to_owned())
            .max_w_full()
            .object_fit(ObjectFit::Contain)
            .with_fallback({
                let fallback_alt = fallback_alt.clone();
                let failed_msg = fmt::preview::markdown_image_failed(cx, fallback_alt);
                move || {
                    div()
                        .text_color(muted)
                        .child(failed_msg.clone())
                        .into_any_element()
                }
            })
            .into_any_element()
    } else if let Some(document) = image_documents.get(source) {
        let document = document.read(cx);
        if let Some(image) = document.image() {
            img(image)
                .max_w_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else if let Some(error) = document.error() {
            div()
                .text_color(muted)
                .child(fmt::preview::markdown_image_failed_detail(
                    cx,
                    fallback_alt,
                    error,
                ))
                .into_any_element()
        } else {
            div()
                .text_color(muted)
                .child(t(cx, zcv_i18n::key::preview::MARKDOWN_IMAGE_LOADING))
                .into_any_element()
        }
    } else {
        div()
            .text_color(muted)
            .child(fmt::preview::markdown_image_failed(cx, fallback_alt))
            .into_any_element()
    };
    div()
        .w_full()
        .flex()
        .justify_center()
        .flex_none()
        .child(image)
        .into_any_element()
}

fn render_table_row(
    cells: &[Vec<Inline>],
    alignments: &[Alignment],
    is_header: bool,
    next_key: &mut usize,
    render_context: &MarkdownRenderContext<'_>,
) -> AnyElement {
    let cx = render_context.cx;
    let colors = color::current(cx);
    div()
        .flex()
        .w_full()
        .when(is_header, |row| row.bg(colors.canvas_secondary))
        .when(!is_header, |row| {
            row.border_t_1().border_color(colors.border_variant)
        })
        .children(cells.iter().enumerate().map(|(cell_index, cell_content)| {
            let cell = div()
                .flex_1()
                .min_w(scale::S32)
                .px(scale::S10)
                .py(scale::S6)
                .line_height(
                    render_context.type_scale.content_line().max(
                        inline_math_height(cell_content, render_context.math_images)
                            .unwrap_or(Pixels::ZERO),
                    ),
                )
                .when(cell_index > 0, |cell| {
                    cell.border_l_1().border_color(colors.border_variant)
                })
                .when(is_header, |cell| cell.font_weight(FontWeight::SEMIBOLD));
            let cell = match alignments
                .get(cell_index)
                .copied()
                .unwrap_or(Alignment::None)
            {
                Alignment::Left | Alignment::None => cell,
                Alignment::Center => cell.text_center(),
                Alignment::Right => cell.text_right(),
            };
            let key = *next_key;
            *next_key += 1;
            cell.child(render_inline(cell_content, key, render_context))
        }))
        .into_any_element()
}

/// 行内文本的构建结果：一段连续文本，加上叠绘在文本布局上的装饰。
#[derive(Default)]
pub(super) struct InlineText {
    /// 渲染文本（公式以占位符或错误消息呈现）。
    pub(super) text: String,
    /// 选择文本的局部长度（公式按 LaTeX 源码计）。
    selectable_len: usize,
    pub(super) highlights: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<String>,
    link_ranges: Vec<Range<usize>>,
    code_ranges: Vec<Range<usize>>,
    pub(super) math_placements: Vec<MathPlacement>,
    /// 渲染文本与选择文本的区间差异（公式占位/错误消息 vs LaTeX 源码）。
    placeholders: Vec<PlaceholderMap>,
}

/// 光标竖线宽度；与 Editor 的 bar 光标一致。
const CARET_WIDTH: Pixels = px(2.);

/// 行内公式在文本流中的位置、图像与逻辑尺寸。
#[derive(Clone)]
pub(super) struct MathPlacement {
    /// 公式占位符在文本中的起始字节偏移。
    pub(super) byte_offset: usize,
    pub(super) image: Arc<RenderImage>,
    pub(super) size: Size<Pixels>,
    /// 占位符预留宽度；不小于公式宽度，用于把公式居中绘制在占位区域内。
    pub(super) reserved: Pixels,
}

impl InlineText {
    pub(super) fn push(&mut self, text: &str, style: &InlineStyle, cx: &App) {
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if start == end {
            return;
        }
        self.selectable_len += text.len();
        if style.code {
            self.code_ranges.push(start..end);
        }
        if style.emphasis || style.strong || style.strikethrough || style.link.is_some() {
            self.highlights
                .push((start..end, inline_highlight(style, cx)));
        }
        if let Some(url) = &style.link {
            self.link_ranges.push(start..end);
            self.links.push(url.clone());
        }
    }

    /// 公式以不可断行空格预留宽度，绘制阶段再把图像覆盖到占位区域。
    ///
    /// 这样公式后的文字会继续排在同一行并按容器宽度换行，而不是整体掉到下一行。
    /// 渲染文本与选择文本（LaTeX 源码）长度不同时记录占位映射，
    /// 命中与选区绘制经它双向换算；未加载时两者同为源码，无需映射。
    pub(super) fn push_math(&mut self, source: &str, render_context: &MarkdownRenderContext<'_>) {
        let selectable_start = self.selectable_len;
        self.selectable_len += source.len();
        match render_context.math_images.get(source) {
            Some(Ok(math)) => {
                let space =
                    math_placeholder_advance(render_context.window, render_context.type_scale);
                // 向上取整保证占位宽度不小于公式宽度，避免公式右侧被后续文字覆盖。
                let count = if space > Pixels::ZERO {
                    (math.size.width / space).ceil().max(1.) as usize
                } else {
                    1
                };
                let byte_offset = self.text.len();
                self.text
                    .extend(std::iter::repeat_n(MATH_PLACEHOLDER, count));
                self.math_placements.push(MathPlacement {
                    byte_offset,
                    image: math.image.clone(),
                    size: math.size,
                    reserved: space * count as f32,
                });
                self.placeholders.push(PlaceholderMap {
                    render: byte_offset..byte_offset + count * MATH_PLACEHOLDER.len_utf8(),
                    selectable: selectable_start..self.selectable_len,
                });
            }
            Some(Err(error)) => {
                let render_start = self.text.len();
                self.push_muted(
                    &fmt::preview::markdown_math_failed(render_context.cx, error),
                    render_context.cx,
                );
                self.placeholders.push(PlaceholderMap {
                    render: render_start..self.text.len(),
                    selectable: selectable_start..self.selectable_len,
                });
            }
            None => {
                self.push_muted(source, render_context.cx);
            }
        }
    }

    fn push_muted(&mut self, text: &str, cx: &App) {
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if start < end {
            self.highlights.push((
                start..end,
                HighlightStyle {
                    color: Some(color::current(cx).text_muted.into()),
                    ..Default::default()
                },
            ));
        }
    }

    fn finish(self, key: usize, render_context: &MarkdownRenderContext<'_>) -> AnyElement {
        let InlineText {
            text,
            selectable_len,
            highlights,
            links,
            link_ranges,
            code_ranges,
            math_placements,
            placeholders,
        } = self;
        let rendered_text = text.clone();
        let text = StyledText::new(text).with_highlights(highlights);
        let layout = text.layout().clone();
        // 空文本不产生可选片段（选择投影同样跳过），不注册命中几何。
        let selection = (!rendered_text.is_empty() || selectable_len > 0).then(|| {
            let run_index = render_context
                .selection_layout
                .borrow_mut()
                .register_next_run(rendered_text.len(), placeholders, layout.clone());
            let run_links = link_ranges
                .iter()
                .cloned()
                .zip(links.iter().cloned())
                .map(|(range, target)| RunLink { range, target })
                .collect();
            render_context
                .selection_layout
                .borrow_mut()
                .set_run_links(run_index, run_links);
            InlineSelectionContext {
                layout: Rc::clone(render_context.selection_layout),
                run_index,
                selection: render_context.selection.clone(),
                caret: render_context.caret,
            }
        });
        let text = if links.is_empty() {
            text.into_any_element()
        } else {
            // 手型光标依赖 gpui 的可点击区间 hover 逻辑（click_listener 存在时设置）。
            // 跳转不在这里合成 click：up 监听要等下一帧注册，快速点击会丢失；
            // 由事件面在 mouse down 时经命中几何直接判定。
            InteractiveText::new(("markdown-link", key), text)
                .on_click(link_ranges, |_, _, _| {})
                .into_any_element()
        };
        MarkdownInlineText {
            text,
            layout,
            code_ranges,
            code_color: color::current(render_context.cx).border_variant.into(),
            math_placements,
            selection,
            selection_color: color::current(render_context.cx)
                .editor_selection_background
                .into(),
            caret_color: color::current(render_context.cx).editor_cursor.into(),
        }
        .into_any_element()
    }
}

fn inline_highlight(style: &InlineStyle, cx: &App) -> HighlightStyle {
    HighlightStyle {
        font_style: style.emphasis.then_some(FontStyle::Italic),
        font_weight: style.strong.then_some(FontWeight::BOLD),
        strikethrough: style.strikethrough.then_some(StrikethroughStyle {
            thickness: px(2.),
            color: Some(color::current(cx).text.into()),
        }),
        color: style
            .link
            .as_ref()
            .map(|_| color::current(cx).icon_accent.into()),
        underline: style.link.as_ref().map(|_| UnderlineStyle {
            thickness: px(2.),
            color: Some(color::current(cx).icon_accent.into()),
            wavy: false,
        }),
        ..Default::default()
    }
}

fn math_placeholder_advance(window: &Window, type_scale: typography::Typography) -> Pixels {
    let font = window.text_style().font();
    let font_id = window.text_system().resolve_font(&font);
    window
        .text_system()
        .layout_width(font_id, type_scale.content_size(), MATH_PLACEHOLDER)
}

fn render_inline(
    content: &[Inline],
    key: usize,
    render_context: &MarkdownRenderContext<'_>,
) -> AnyElement {
    if content.iter().any(|inline| inline.style.math) {
        let mut inline_text = InlineText::default();
        for inline in content {
            if inline.style.math {
                inline_text.push_math(&inline.text, render_context);
            } else {
                inline_text.push(&inline.text, &inline.style, render_context.cx);
            }
        }
        return inline_text.finish(key, render_context);
    }
    render_text_inline(content, key, render_context)
}

fn render_text_inline(
    content: &[Inline],
    key: usize,
    render_context: &MarkdownRenderContext<'_>,
) -> AnyElement {
    let mut inline_text = InlineText::default();
    for inline in content {
        inline_text.push(&inline.text, &inline.style, render_context.cx);
    }
    inline_text.finish(key, render_context)
}

/// 处理预览内链接目标的跳转：
/// 文档内锚点滚动揭示，文件路径交给工作区打开，其余交给系统浏览器。
pub(super) fn open_markdown_link(
    target: &str,
    source_directory: Option<&Path>,
    open_path: Option<&OpenPathCallback>,
    heading_anchors: &HashMap<String, MultiBufferAnchor>,
    view: &Entity<super::MarkdownPreviewView>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(slug) = target.strip_prefix('#') {
        if let Some(anchor) = heading_anchors.get(slug).copied() {
            view.update(cx, |view, cx| {
                view.pending_reveal = Some(anchor);
                cx.notify();
            });
        }
        return;
    }
    if let Some(path) = resolve_markdown_file_link(target, source_directory)
        && let Some(open_path) = open_path
    {
        open_path(path, window, cx);
    } else {
        cx.open_url(target);
    }
}

pub(super) fn resolve_markdown_file_link(
    link: &str,
    source_directory: Option<&Path>,
) -> Option<PathBuf> {
    let (link, _) = link.split_once('#').unwrap_or((link, ""));
    if link.is_empty() || link.contains("://") || link.starts_with("mailto:") {
        return None;
    }
    let source_directory = source_directory?;
    let path = Path::new(link);
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        source_directory.join(path)
    })
}

/// 内联文本元素携带的选择渲染上下文：命中几何、run 索引与选区、光标快照。
pub(super) struct InlineSelectionContext {
    layout: Rc<RefCell<SelectionLayout>>,
    run_index: usize,
    selection: Option<Range<usize>>,
    caret: Option<usize>,
}

/// 在文本布局上叠加绘制行内代码背景、行内公式图像、选区高亮与光标。
pub(super) struct MarkdownInlineText {
    pub(super) text: AnyElement,
    pub(super) layout: TextLayout,
    pub(super) code_ranges: Vec<Range<usize>>,
    pub(super) code_color: Hsla,
    pub(super) math_placements: Vec<MathPlacement>,
    pub(super) selection: Option<InlineSelectionContext>,
    pub(super) selection_color: Hsla,
    pub(super) caret_color: Hsla,
}

impl Element for MarkdownInlineText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.text.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text.prepaint(window, cx);
        if let Some(context) = &self.selection {
            context
                .layout
                .borrow_mut()
                .set_run_bounds(context.run_index, self.layout.bounds());
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        paint_inline_code_chips(&self.layout, &self.code_ranges, self.code_color, window);
        paint_inline_math(&self.layout, &self.math_placements, window);
        if let Some(context) = &self.selection {
            let selection_layout = context.layout.borrow();
            if let Some(selection) = &context.selection
                && let Some(render_selection) =
                    selection_layout.render_range_for(context.run_index, selection)
            {
                paint_text_selection(
                    &self.layout,
                    &render_selection,
                    self.selection_color,
                    window,
                );
            }
            // 光标画在所属 run（含段尾间隙）内：2px 竖线，高为一个行高。
            if let Some(caret) = context.caret
                && let Some(render_offset) =
                    selection_layout.render_offset_for(context.run_index, caret)
                && let Some(position) = self.layout.position_for_index(render_offset)
            {
                window.paint_quad(fill(
                    Bounds::new(position, size(CARET_WIDTH, self.layout.line_height())),
                    self.caret_color,
                ));
            }
        }
        self.text.paint(window, cx);
    }
}

/// 绘制选区高亮：连续行轮廓走共享形状原语（圆角、阶梯、行尾延伸），与 Editor 视觉一致。
fn paint_text_selection(
    layout: &TextLayout,
    selection: &RenderSelection,
    color: Hsla,
    window: &mut Window,
) {
    let text_align = window.text_style().text_align;
    let line_height = layout.line_height();
    let corner_radius = selection_corner_radius(line_height);
    let overshoot = selection_line_end_overshoot(corner_radius);
    let mut rows = Vec::new();
    for_each_text_range_row(
        layout,
        selection.range.clone(),
        text_align,
        |row, start_x, end_x| {
            rows.push((row, start_x, end_x));
        },
    );
    // 选区继续到后续块时，本块末行也做行尾延伸，保持跨块视觉衔接。
    let last_row = selection
        .ends_here
        .then(|| rows.last().map(|row| row.0))
        .flatten();
    let contour = rows
        .iter()
        .map(|&(row, start_x, end_x)| SelectionContourLine {
            index: row,
            start_x,
            end_x: if Some(row) == last_row {
                end_x
            } else {
                end_x + overshoot
            },
        })
        .collect::<Vec<_>>();
    let origin_y = layout.bounds().origin.y;
    for shape in selection_segment_shapes(&contour, corner_radius) {
        let y = origin_y + line_height * shape.index as f32;
        paint_selection_segment(
            Bounds::from_corners(point(shape.start_x, y), point(shape.end_x, y + line_height)),
            shape.corners,
            corner_radius,
            color,
            window,
        );
    }
}

fn for_each_text_range_bounds(
    layout: &TextLayout,
    range: Range<usize>,
    text_align: TextAlign,
    mut paint: impl FnMut(Bounds<Pixels>),
) {
    let line_height = layout.line_height();
    let origin_y = layout.bounds().origin.y;
    for_each_text_range_row(layout, range, text_align, |row, start_x, end_x| {
        let row_top = origin_y + line_height * row as f32;
        paint(Bounds::from_corners(
            point(start_x, row_top),
            point(end_x, row_top + line_height),
        ));
    });
}

/// 遍历区间覆盖的显示行片段：全局行索引（自布局顶部按行高累计）与行内水平区间。
fn for_each_text_range_row(
    layout: &TextLayout,
    range: Range<usize>,
    text_align: TextAlign,
    mut visit: impl FnMut(usize, Pixels, Pixels),
) {
    // GPUI 将软换行边界索引归到前一行；按塑形后的行片段裁范围，才能正确覆盖下一行首字。
    let line_bounds = layout.bounds();
    let mut row_index = 0;
    let mut line_start = 0;

    for line in layout.line_layouts() {
        let line_end = line_start + line.len();
        let unwrapped_layout = &line.unwrapped_layout;
        let mut row_start = line_start;
        let mut row_start_x = Pixels::ZERO;
        let row_ends = line
            .wrap_boundaries()
            .iter()
            .map(|boundary| {
                let glyph = &unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
                (line_start + glyph.index, glyph.position.x)
            })
            .chain([(line_end, unwrapped_layout.width)]);

        for (row_end, row_end_x) in row_ends {
            let selected_start = range.start.max(row_start);
            let selected_end = range.end.min(row_end);
            if selected_start < selected_end {
                let alignment_offset = match text_align {
                    TextAlign::Left => Pixels::ZERO,
                    TextAlign::Center => {
                        ((line_bounds.size.width - (row_end_x - row_start_x)) / 2.).max(px(0.))
                    }
                    TextAlign::Right => {
                        (line_bounds.size.width - (row_end_x - row_start_x)).max(px(0.))
                    }
                };
                let x_for_index = |index| {
                    line_bounds.left()
                        + alignment_offset
                        + unwrapped_layout.x_for_index(index - line_start)
                        - row_start_x
                };
                visit(
                    row_index,
                    x_for_index(selected_start),
                    x_for_index(selected_end),
                );
            }

            row_start = row_end;
            row_start_x = row_end_x;
            row_index += 1;
        }

        line_start = line_end + 1;
    }
}

fn paint_inline_code_chips(
    layout: &TextLayout,
    code_ranges: &[Range<usize>],
    color: Hsla,
    window: &mut Window,
) {
    let text_align = window.text_style().text_align;
    for code_range in code_ranges {
        for_each_text_range_bounds(layout, code_range.clone(), text_align, |bounds| {
            let vertical_inset = bounds.size.height * INLINE_CODE_CHIP_VERTICAL_INSET;
            let chip_outset = scale::to_pixels(scale::S2, window);
            window.paint_quad(
                fill(
                    Bounds::from_corners(
                        point(bounds.left() - chip_outset, bounds.top() + vertical_inset),
                        point(
                            bounds.right() + chip_outset,
                            bounds.bottom() - vertical_inset,
                        ),
                    ),
                    color,
                )
                .corner_radii(INLINE_CODE_CHIP_CORNER_RADIUS),
            );
        });
    }
}

/// 公式与选区、代码背景共享渲染文本区间的几何投影。
/// 占位首字符决定所属显示行，避免边界光标位置归到上一行末尾。
pub(super) fn inline_math_bounds(
    layout: &TextLayout,
    placement: &MathPlacement,
    text_align: TextAlign,
) -> Option<Bounds<Pixels>> {
    let mut bounds = None;
    for_each_text_range_bounds(
        layout,
        placement.byte_offset..placement.byte_offset + MATH_PLACEHOLDER.len_utf8(),
        text_align,
        |anchor| {
            bounds = Some(Bounds {
                origin: point(
                    anchor.left() + (placement.reserved - placement.size.width) / 2.,
                    anchor.top() + (anchor.size.height - placement.size.height) / 2.,
                ),
                size: placement.size,
            });
        },
    );
    bounds
}

/// 把行内公式图像覆盖到文本流中预留的占位区域。
///
/// 占位宽度由不可断行空格近似公式宽度，图像在占位区域内垂直居中，
/// 因此公式与前后文字共享同一套换行与行高逻辑。
fn paint_inline_math(layout: &TextLayout, placements: &[MathPlacement], window: &mut Window) {
    let text_align = window.text_style().text_align;
    for placement in placements {
        let Some(bounds) = inline_math_bounds(layout, placement, text_align) else {
            continue;
        };
        // 图像已在渲染阶段成功光栅化，绘制失败只可能来自图集分配；预览不做额外恢复。
        let _ = window.paint_image(
            bounds,
            bounds,
            Corners::default(),
            placement.image.clone(),
            0,
            false,
        );
    }
}

fn render_math_inline(source: &str, math_images: &MathImages, cx: &App) -> AnyElement {
    match math_images.get(source) {
        Some(Ok(math)) => img(math.image.clone())
            .object_fit(ObjectFit::Contain)
            .max_w_full()
            .flex_none()
            .into_any_element(),
        Some(Err(error)) => div()
            .text_color(color::current(cx).status_error)
            .child(fmt::preview::markdown_math_failed(cx, error))
            .into_any_element(),
        None => div()
            .text_color(color::current(cx).text_muted)
            .child(t(cx, zcv_i18n::key::preview::MARKDOWN_MATH_LOADING))
            .into_any_element(),
    }
}

fn render_math_block(
    source: &str,
    display: bool,
    key: usize,
    math_images: &MathImages,
    cx: &App,
) -> AnyElement {
    div()
        .id(("markdown-math-block", key))
        .w_full()
        .flex()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .when(display, |element| element.justify_center())
        .child(render_math_inline(source, math_images, cx))
        .into_any_element()
}

fn render_mermaid_block(
    source: &str,
    namespace: usize,
    key: usize,
    images: &MermaidImages,
    cx: &App,
) -> AnyElement {
    let content = match images.get(source) {
        Some(Ok(diagram)) => img(diagram.image.clone())
            .w(diagram.size.width)
            .h(diagram.size.height)
            .flex_none()
            .into_any_element(),
        Some(Err(error)) => div()
            .text_color(color::current(cx).status_error)
            .child(fmt::preview::markdown_mermaid_failed(cx, error))
            .into_any_element(),
        None => div()
            .text_color(color::current(cx).text_muted)
            .child(t(cx, zcv_i18n::key::preview::MARKDOWN_MERMAID_LOADING))
            .into_any_element(),
    };
    div()
        .id(ElementId::named_usize(
            format!("markdown-mermaid-{namespace}"),
            key,
        ))
        .w_full()
        .flex()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .child(content)
        .into_any_element()
}

fn render_code_line(
    line: &str,
    line_range: Range<usize>,
    highlights: Option<&SnippetHighlights>,
    styles: Option<&[HighlightStyle]>,
    highlight_index: &mut usize,
    render_context: &MarkdownRenderContext<'_>,
) -> AnyElement {
    let line_highlights: Vec<(Range<usize>, HighlightStyle)> = highlights
        .zip(styles)
        .map(|(highlights, styles)| {
            visible_highlights_for_line(&highlights.spans, line_range, highlight_index)
                .into_iter()
                .filter_map(|(range, capture)| {
                    styles
                        .get(capture as usize)
                        .copied()
                        .map(|style| (range, style))
                })
                .collect()
        })
        .unwrap_or_default();
    let text = StyledText::new(line.to_owned()).with_highlights(line_highlights);
    let layout = text.layout().clone();
    // 空行不产生可选片段（选择投影同样跳过），不注册命中几何。
    let selection = (!line.is_empty()).then(|| {
        let run_index = render_context
            .selection_layout
            .borrow_mut()
            .register_next_run(line.len(), Vec::new(), layout.clone());
        InlineSelectionContext {
            layout: Rc::clone(render_context.selection_layout),
            run_index,
            selection: render_context.selection.clone(),
            caret: render_context.caret,
        }
    });
    let selection_color = color::current(render_context.cx)
        .editor_selection_background
        .into();
    MarkdownInlineText {
        text: text.into_any_element(),
        layout,
        code_ranges: Vec::new(),
        code_color: selection_color,
        math_placements: Vec::new(),
        selection,
        selection_color,
        caret_color: color::current(render_context.cx).editor_cursor.into(),
    }
    .into_any_element()
}

/// 返回与当前行相交的高亮，并将游标推进到后续行无需再次检查的位置。
///
/// 高亮跨度按文档顺序且互不重叠。
/// 跨行跨度会保留在游标位置，直到其末行处理完毕。
pub(super) fn visible_highlights_for_line(
    spans: &[HighlightSpan],
    line_range: Range<usize>,
    index: &mut usize,
) -> Vec<(Range<usize>, u32)> {
    while spans
        .get(*index)
        .is_some_and(|span| span.range.end <= line_range.start)
    {
        *index += 1;
    }

    let mut line_highlights = Vec::new();
    let mut current = *index;
    while let Some(span) = spans.get(current) {
        if span.range.start >= line_range.end {
            break;
        }
        let start = span.range.start.max(line_range.start);
        let end = span.range.end.min(line_range.end);
        if start < end {
            line_highlights.push((
                start - line_range.start..end - line_range.start,
                span.capture,
            ));
        }
        if span.range.end > line_range.end {
            break;
        }
        current += 1;
    }
    *index = current;
    line_highlights
}

pub(super) fn heading_size(level: u8, type_scale: typography::Typography) -> Pixels {
    type_scale.content_size() * heading_scale(level)
}

pub(super) fn heading_line_height(
    level: u8,
    size: Pixels,
    type_scale: typography::Typography,
) -> Pixels {
    // 标题继承用户的正文行高比例，但至少为自身字号保留可读的自然行距。
    (type_scale.content_line() * heading_scale(level)).max(size * 1.2)
}

fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.8,
        2 => 1.5,
        3 => 1.3,
        _ => 1.1,
    }
}
