use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, Modifiers, ParentElement, Render, Styled,
    StyledText, TestAppContext, TextAlign, TextLayout, VisualTestContext, Window, div, point, px,
    size,
};
use zcv_actions::{SelectLeft, SelectRight};
use zcv_editor::Editor;
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::{
    FileDiskState, FileHandle, HighlightSpan, LanguageRegistry, SnippetHighlightCancellation,
};
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_theme::typography;
use zcv_workspace::{Item, PreviewDocument};

use super::{
    MarkdownPreviewView, OpenPathCallback,
    document_pipeline::MARKDOWN_REPARSE_DEBOUNCE,
    media::{
        MathImage, MathImages, highlight_code_blocks, render_math, render_mermaid,
        render_mermaid_svg,
    },
    render::{
        InlineText, MATH_PLACEHOLDER, MarkdownInlineText, MarkdownRenderContext, MathPlacement,
        heading_line_height, heading_size, inline_math_bounds, list_marker_char_count,
        render_block, resolve_markdown_file_link, visible_highlights_for_line,
    },
};
use crate::markdown::{
    document::{BlockKind, Inline, InlineStyle, code_lines, parse},
    selection::{SelectableText, SelectionLayout},
};

const SMALL_IMAGE_SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"></svg>"#;
const LARGE_IMAGE_SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"></svg>"#;

fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ))
}

struct TestWatcher;
impl Watcher for TestWatcher {
    fn add(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn remove(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn watch(&self, _: std::time::Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

fn plain(text: &str) -> Inline {
    Inline {
        text: text.into(),
        style: InlineStyle::default(),
    }
}

fn math_inline(source: &str) -> Inline {
    Inline {
        text: source.into(),
        style: InlineStyle {
            math: true,
            ..InlineStyle::default()
        },
    }
}

fn test_render_image(app: &mut gpui::App) -> Arc<gpui::RenderImage> {
    app.svg_renderer()
        .render_single_frame(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"></svg>"#,
            1.0,
        )
        .unwrap()
}

fn setup_editor(
    cx: &mut TestAppContext,
    path: PathBuf,
    source: &str,
    single_line: bool,
) -> (Entity<Project>, Entity<Editor>) {
    if !cx.update(|cx| cx.has_global::<SettingsStore>()) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    }
    let project =
        cx.new(|cx| Project::empty_with_watcher(test_registry(), Arc::new(TestWatcher), cx));
    let editor = cx.new(|cx| {
        if single_line {
            Editor::single_line(test_registry(), cx)
        } else {
            Editor::auto_height(1, None, test_registry(), cx)
        }
    });
    editor.update(cx, |editor, cx| {
        editor.set_text(source, cx);
        editor
            .multi_buffer()
            .read(cx)
            .singleton_source()
            .unwrap()
            .update(cx, |b, cx| {
                b.file_updated(FileHandle::new(path, FileDiskState::Historic), cx)
            });
    });
    (project, editor)
}

fn new_preview_view(
    cx: &mut TestAppContext,
    path: impl Into<PathBuf>,
    source: &str,
    single_line: bool,
) -> (Entity<Project>, Entity<Editor>, Entity<MarkdownPreviewView>) {
    let path = path.into();
    let (project, editor) = setup_editor(cx, path.clone(), source, single_line);
    let multi_buffer = cx.read_entity(&editor, |e, _| e.multi_buffer());
    let view = cx.new(|cx| {
        MarkdownPreviewView::new(
            PreviewDocument {
                path,
                source_item: Box::new(editor.clone()),
                multi_buffer,
                open_path: None,
                project: project.clone(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    (project, editor, view)
}

fn window_preview_view<'a>(
    cx: &'a mut TestAppContext,
    path: impl Into<PathBuf>,
    source: &str,
    open_path: Option<OpenPathCallback>,
) -> (
    Entity<Editor>,
    Entity<MarkdownPreviewView>,
    &'a mut VisualTestContext,
) {
    let path = path.into();
    let (project, editor) = setup_editor(cx, path.clone(), source, false);
    let multi_buffer = cx.read_entity(&editor, |e, _| e.multi_buffer());
    let (view, vcx) = cx.add_window_view({
        let editor = editor.clone();
        move |_, cx| {
            MarkdownPreviewView::new(
                PreviewDocument {
                    path,
                    source_item: Box::new(editor),
                    multi_buffer,
                    open_path,
                    project,
                },
                cx,
            )
        }
    });
    vcx.run_until_parked();
    (editor, view, vcx)
}

#[test]
fn pure_markdown_helpers_slugs_highlights_and_mermaid_svg() {
    // code_lines 保留空行且去掉末尾解析器换行
    assert_eq!(
        code_lines("let x = 1;\n").collect::<Vec<_>>(),
        ["let x = 1;"]
    );
    assert_eq!(
        code_lines("let x = 1;\n\n").collect::<Vec<_>>(),
        ["let x = 1;", ""]
    );

    // 相对文件链接解析
    let dir = Path::new("/project/docs");
    assert_eq!(
        resolve_markdown_file_link("../src/main.rs#main", Some(dir)),
        Some(PathBuf::from("/project/docs/../src/main.rs"))
    );
    assert_eq!(
        resolve_markdown_file_link("https://zcv.dev", Some(dir)),
        None
    );
    assert_eq!(resolve_markdown_file_link("#section", Some(dir)), None);

    // 中文/重复/嵌套标题 slug
    let blocks = parse("# 资料 2\n\n# 资料 2\n\n# Foo 1\n\n# Foo\n\n# **粗体** 和 `代码`\n");
    let slugs: Vec<_> = blocks
        .iter()
        .map(|b| match &b.kind {
            BlockKind::Heading { slug, .. } => slug.as_str(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(
        slugs,
        ["资料-2", "资料-2-1", "foo-1", "foo", "粗体-和-代码"]
    );
    let nested = parse("> # 引用标题\n\n- # 列表标题\n");
    let BlockKind::Quote(quote) = &nested[0].kind else {
        panic!()
    };
    assert!(matches!(&quote[0].kind, BlockKind::Heading { slug, .. } if slug == "引用标题"));
    let BlockKind::List { items, .. } = &nested[1].kind else {
        panic!()
    };
    assert!(matches!(&items[0][0].kind, BlockKind::Heading { slug, .. } if slug == "列表标题"));

    // 代码行高亮扫描与有序列表编号宽度
    let spans = [
        HighlightSpan {
            range: 2..5,
            capture: 1,
        },
        HighlightSpan {
            range: 8..14,
            capture: 2,
        },
        HighlightSpan {
            range: 15..17,
            capture: 3,
        },
    ];
    let mut index = 0;
    assert_eq!(
        visible_highlights_for_line(&spans, 0..4, &mut index),
        vec![(2..4, 1)]
    );
    assert_eq!(
        visible_highlights_for_line(&spans, 5..9, &mut index),
        vec![(3..4, 2)]
    );
    assert_eq!(
        visible_highlights_for_line(&spans, 10..14, &mut index),
        vec![(0..4, 2)]
    );
    assert_eq!(
        visible_highlights_for_line(&spans, 15..18, &mut index),
        vec![(0..2, 3)]
    );
    assert_eq!(index, spans.len());

    assert_eq!(list_marker_char_count(None, 3), 1);
    assert_eq!(list_marker_char_count(Some(1), 9), 2);
    assert_eq!(list_marker_char_count(Some(10), 11), 3);
    assert_eq!(list_marker_char_count(Some(98), 3), 4);

    // 代码块语法高亮与 Mermaid 中文 SVG
    let mut code = parse("```rust\nfn main() {}\n```");
    assert!(highlight_code_blocks(
        &mut code,
        &test_registry(),
        &SnippetHighlightCancellation::default()
    ));
    assert!(
        matches!(code[0].kind, BlockKind::Code { highlights: Some(ref h), .. } if !h.spans.is_empty())
    );

    let svg = render_mermaid_svg(
        "flowchart LR\nA[人机/手机/相机采集的衬砌影像] --> B[CNet：有无疑似缺陷初筛]",
    )
    .unwrap();
    for s in [
        "人机/手机/相机采",
        "集的衬砌影像",
        "CNet：有无疑似缺",
        "陷初筛",
    ] {
        assert!(svg.contains(s));
    }
    assert!(!svg.contains("merman-foreignobject-fallback-text"));
}

#[gpui::test]
fn typography_mermaid_and_math_rendering_scale(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        let type_scale = typography::current(cx);
        for level in 1..=6 {
            let sz = heading_size(level, type_scale);
            assert!(heading_line_height(level, sz, type_scale) >= sz * 1.2);
        }
        let renderer = cx.svg_renderer();
        let diagram = render_mermaid("graph TD; A-->B;", renderer.clone()).unwrap();
        assert!(diagram.size.width > px(0.) && diagram.size.height > px(0.));

        let small = render_math(
            "x^2",
            false,
            16.,
            ratex_types::color::Color::WHITE,
            renderer.clone(),
        )
        .unwrap();
        let large = render_math(
            "x^2",
            false,
            32.,
            ratex_types::color::Color::WHITE,
            renderer,
        )
        .unwrap();
        assert!(large.image.size(0).width > small.image.size(0).width);
        assert!(large.image.size(0).height > small.image.size(0).height);
        assert!(large.size.width > small.size.width && large.size.height > small.size.height);
    });
}

#[gpui::test]
fn navigating_to_a_heading_reveals_it_in_preview(cx: &mut TestAppContext) {
    let source = format!(
        "# 第一节\n\n{}# 目标标题\n\n尾部正文\n",
        "正文段落。\n\n".repeat(80)
    );
    let target_start = source.find("# 目标标题").unwrap();
    let target_end = target_start + "# 目标标题".len();
    let (_, view, cx) = window_preview_view(cx, "README.md", &source, None);

    cx.update(|_, app| {
        view.update(app, |v, cx| {
            assert!(v.navigate_to_byte_range(target_start..target_end, cx))
        });
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.run_until_parked();
    assert!(cx.read_entity(&view, |v, _| v.list_state.logical_scroll_top().item_ix) > 0);
    assert!(
        cx.read_entity(&view, |v, _| v
            .list_state
            .scroll_px_offset_for_scrollbar()
            .y)
            < px(0.)
    );
}

#[gpui::test]
fn long_markdown_document_virtualizes_offscreen_blocks(cx: &mut TestAppContext) {
    let source = (0..300)
        .map(|i| format!("第 {i} 段正文内容。\n\n"))
        .collect::<String>();
    let (_, view, cx) = window_preview_view(cx, "LONG.md", &source, None);
    cx.refresh().unwrap();
    cx.run_until_parked();
    cx.read_entity(&view, |v, _| {
        assert_eq!(v.document.blocks.len(), 300);
        assert!(v.list_state.bounds_for_item(0).is_some());
        // 尾部离屏块未被全量渲染测量，证明列表虚拟化生效。
        assert!(v.list_state.bounds_for_item(299).is_none());
    });
}

#[gpui::test]
fn idle_markdown_preview_without_selection_does_not_blink(cx: &mut TestAppContext) {
    let (_, view, cx) = window_preview_view(cx, "IDLE.md", "阅读正文段落。\n", None);
    let blink_notifications = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&blink_notifications);
    cx.update(|window, app| {
        let focus = view.read(app).focus_handle(app);
        window.focus(&focus, app);
        let blink_manager = view.read(app).interaction.blink_manager.clone();
        app.observe(&blink_manager, move |_, _| {
            counter.set(counter.get() + 1);
        })
        .detach();
    });
    cx.refresh().unwrap();
    cx.run_until_parked();
    // 聚焦但无选区锚点时，不应启动光标闪烁循环，避免阅读态每 500ms 空转重绘。
    let baseline = blink_notifications.get();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(blink_notifications.get(), baseline);
}

#[gpui::test]
fn inline_code_chip_outsets_text_and_uses_rounded_background(cx: &mut TestAppContext) {
    struct TestWindow;
    impl Render for TestWindow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_, cx) = cx.add_window_view(|_, _| TestWindow);
    let chip_color = gpui::red();
    let text = StyledText::new("a xxx b");
    let layout = text.layout().clone();
    let expected_layout = layout.clone();
    cx.draw(Default::default(), size(px(400.), px(100.)), |_, _| {
        MarkdownInlineText {
            text: text.into_any_element(),
            layout,
            code_ranges: std::iter::once(2..5).collect(),
            code_color: chip_color,
            math_placements: Vec::new(),
            selection: None,
            selection_color: gpui::black(),
            caret_color: gpui::black(),
        }
    });
    let content_width = expected_layout.position_for_index(5).unwrap().x
        - expected_layout.position_for_index(2).unwrap().x;
    let chip = cx.update(|w, _| {
        w.painted_quads()
            .into_iter()
            .find(|q| q.background == chip_color.into() && q.corner_radii.top_left.as_f32() > 0.)
            .unwrap()
    });
    assert!(chip.bounds.size.width.as_f32() > content_width.as_f32());
}

#[gpui::test]
fn preview_rebuilds_coalesces_exposes_editor_and_navigates_line_column(cx: &mut TestAppContext) {
    // 源变更防抖重建与合并高频变更
    let (_, editor, view) = new_preview_view(cx, "README.md", "# 初始标题", true);
    cx.read_entity(&view, |v, _| {
        assert_eq!(v.document.blocks.len(), 1);
        assert!(matches!(&v.document.blocks[0].kind, BlockKind::Heading { level: 1, content, slug } if content == &vec![plain("初始标题")] && slug == "初始标题"));
    });
    editor.update(cx, |e, cx| e.set_text("第一次修改", cx));
    editor.update(cx, |e, cx| e.set_text("最终内容", cx));
    cx.read_entity(&view, |v, _| {
        assert!(matches!(
            &v.document.blocks[0].kind,
            BlockKind::Heading { .. }
        ))
    });
    cx.executor().advance_clock(MARKDOWN_REPARSE_DEBOUNCE);
    cx.run_until_parked();
    cx.read_entity(&view, |v, _| {
        assert_eq!(
            v.document.blocks[0].kind,
            BlockKind::Paragraph(vec![plain("最终内容")])
        )
    });

    // 暴露关联的源码编辑器而非自身
    let item_id = view.entity_id();
    let handle: Box<dyn zcv_workspace::ItemHandle> = Box::new(view);
    cx.read(|cx| {
        assert!(handle.act_as::<Editor>(cx).is_some());
        let exposed = handle
            .as_preview_item(cx)
            .unwrap()
            .source_item(cx)
            .act_as::<Editor>(cx)
            .unwrap();
        assert_ne!(exposed.entity_id(), item_id);
    });

    // 行列导航同步源码选区并触发预览揭示
    let (_, editor, view) = new_preview_view(cx, "README.md", "# 标题\n\n正文", false);
    cx.update(|cx| {
        assert!(view.read(cx).can_navigate_to_line_column(cx));
        assert!(view.update(cx, |v, cx| v.navigate_to_line_column(2, 1, cx)));
    });
    cx.run_until_parked();
    let anchor = cx.read_entity(&editor, |e, _| e.cursor_anchor());
    assert_eq!(cx.read_entity(&view, |v, _| v.pending_reveal), Some(anchor));
    assert_eq!(cx.read_entity(&editor, |e, cx| e.cursor_text(cx)), "3:2");
}

type CapturedInlineLayout = Rc<RefCell<Option<(TextLayout, Vec<MathPlacement>)>>>;

#[gpui::test]
fn inline_math_width_wrapping_and_multiline_geometry(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let cx = cx.add_empty_window();

    // 1. 占位宽度预留且换行点不切入占位区内部
    cx.update(|window, app| {
        let type_scale = typography::current(app);
        let math_size = size(px(40.), px(20.));
        let selection_layout: Rc<RefCell<SelectionLayout>> = Rc::default();
        let mut math_images = MathImages::new();
        math_images.insert(
            "x^2".to_owned(),
            Ok(MathImage {
                image: test_render_image(app),
                size: math_size,
            }),
        );
        let image_documents = HashMap::new();
        let rctx = MarkdownRenderContext {
            image_documents: &image_documents,
            type_scale,
            math_images: &math_images,
            mermaid_images: &Default::default(),
            selection_layout: &selection_layout,
            selection: None,
            caret: None,
            window,
            cx: app,
        };
        let (prefix, suffix) = ("前前前", "后后后");
        let mut inline_text = InlineText::default();
        for inline in &[plain(prefix), math_inline("x^2"), plain(suffix)] {
            if inline.style.math {
                inline_text.push_math(&inline.text, &rctx);
            } else {
                inline_text.push(&inline.text, &inline.style, app);
            }
        }
        let count = inline_text.text.matches(MATH_PLACEHOLDER).count();
        let [placement] = inline_text.math_placements.as_slice() else {
            panic!()
        };
        let suffix_start = placement.byte_offset + count * MATH_PLACEHOLDER.len_utf8();
        assert_eq!(
            (placement.byte_offset, placement.size),
            (prefix.len(), math_size)
        );
        assert_eq!(
            (
                &inline_text.text[..placement.byte_offset],
                &inline_text.text[suffix_start..]
            ),
            (prefix, suffix)
        );
        let font_id = window
            .text_system()
            .resolve_font(&window.text_style().font());
        let space =
            window
                .text_system()
                .layout_width(font_id, type_scale.content_size(), MATH_PLACEHOLDER);
        assert_eq!(placement.reserved, space * count as f32);
        assert!(
            placement.reserved >= math_size.width && placement.reserved - math_size.width < space
        );
        let runs = vec![window.text_style().to_run(inline_text.text.len())];
        let wrapped = window
            .text_system()
            .shape_text(
                inline_text.text.clone().into(),
                type_scale.content_size(),
                &runs,
                Some(px(60.)),
                None,
            )
            .unwrap();
        for line in &wrapped {
            for b in line.wrap_boundaries() {
                let idx = line.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index;
                assert!(!(placement.byte_offset < idx && idx < suffix_start));
            }
        }
    });

    // 2. 占位从换行边界开始时画在新行
    let source = "例如，一个点对的距离和三个角度分别为 $(44\\text{ mm},32^\\circ,67^\\circ,114^\\circ)$，量化后得到键 $(5,1,3,6)$。另一个点对的数值如果略有不同，但仍落在这四个相同的格子里，也会得到同一个键，因而可以通过哈希表互相查到。";
    let BlockKind::Paragraph(content) = &parse(source)[0].kind else {
        panic!()
    };
    let content = content.clone();
    let captured: CapturedInlineLayout = Rc::default();
    let cap_in = captured.clone();
    cx.draw(
        Default::default(),
        size(px(560.), px(400.)),
        move |window, app| {
            let type_scale = typography::current(app);
            let mut math_images = MathImages::new();
            for (k, w) in [
                ("(44\\text{ mm},32^\\circ,67^\\circ,114^\\circ)", 220.),
                ("(5,1,3,6)", 100.),
            ] {
                math_images.insert(
                    k.to_owned(),
                    Ok(MathImage {
                        image: test_render_image(app),
                        size: size(px(w), px(24.)),
                    }),
                );
            }
            let selection_layout: Rc<RefCell<SelectionLayout>> = Rc::default();
            let image_documents = HashMap::new();
            let rctx = MarkdownRenderContext {
                image_documents: &image_documents,
                type_scale,
                math_images: &math_images,
                mermaid_images: &Default::default(),
                selection_layout: &selection_layout,
                selection: None,
                caret: None,
                window,
                cx: app,
            };
            let mut it = InlineText::default();
            for inline in &content {
                if inline.style.math {
                    it.push_math(&inline.text, &rctx);
                } else {
                    it.push(&inline.text, &inline.style, app);
                }
            }
            let text = StyledText::new(it.text).with_highlights(it.highlights);
            let layout = text.layout().clone();
            *cap_in.borrow_mut() = Some((layout.clone(), it.math_placements.clone()));
            MarkdownInlineText {
                text: text.into_any_element(),
                layout,
                code_ranges: Vec::new(),
                code_color: gpui::black(),
                math_placements: it.math_placements,
                selection: None,
                selection_color: gpui::black(),
                caret_color: gpui::black(),
            }
        },
    );
    let cap_ref = captured.borrow();
    let (layout, placements) = cap_ref.as_ref().unwrap();
    let boundaries: Vec<_> = layout
        .line_layouts()
        .iter()
        .flat_map(|l| {
            let u = &l.unwrapped_layout;
            l.wrap_boundaries()
                .iter()
                .map(move |b| u.runs[b.run_ix].glyphs[b.glyph_ix].index)
        })
        .collect();
    assert!(boundaries.contains(&placements[1].byte_offset));
    let first = inline_math_bounds(layout, &placements[0], TextAlign::Left).unwrap();
    let second = inline_math_bounds(layout, &placements[1], TextAlign::Left).unwrap();
    assert!(first.origin.y < layout.bounds().origin.y + layout.line_height());
    assert_eq!(second.origin.y - first.origin.y, layout.line_height());

    // 3. 多行与不同对齐方式下公式跟随占位几何
    for alignment in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
        let captured: CapturedInlineLayout = Rc::default();
        let cap_in = captured.clone();
        cx.draw(
            Default::default(),
            size(px(320.), px(600.)),
            move |_, app| {
                let mut text = String::from("首行\n\n前 32 维 ");
                let mut placements = Vec::new();
                for suffix in ["：条件向量\n后 8 维 ", "：频域滤波器"] {
                    placements.push(MathPlacement {
                        byte_offset: text.len(),
                        image: test_render_image(app),
                        size: size(px(30.), px(20.)),
                        reserved: px(40.),
                    });
                    text.extend(std::iter::repeat_n(MATH_PLACEHOLDER, 8));
                    text.push_str(suffix);
                }
                let text = StyledText::new(text);
                let layout = text.layout().clone();
                *cap_in.borrow_mut() = Some((layout.clone(), placements.clone()));
                div()
                    .w(px(180.))
                    .text_align(alignment)
                    .child(MarkdownInlineText {
                        text: text.into_any_element(),
                        layout,
                        code_ranges: Vec::new(),
                        code_color: gpui::black(),
                        math_placements: placements,
                        selection: None,
                        selection_color: gpui::black(),
                        caret_color: gpui::black(),
                    })
            },
        );
        let cap_ref = captured.borrow();
        let (layout, placements) = cap_ref.as_ref().unwrap();
        for p in placements {
            let bounds = inline_math_bounds(layout, p, alignment).unwrap();
            let pos = layout.position_for_index(p.byte_offset).unwrap();
            if alignment == TextAlign::Left {
                assert_eq!(bounds.left(), pos.x + px(5.));
            }
            assert!(
                bounds.left() >= layout.bounds().left()
                    && bounds.right() <= layout.bounds().right()
            );
            assert_eq!(
                bounds.top(),
                pos.y + (layout.line_height() - p.size.height) / 2.
            );
        }
    }
}

#[gpui::test]
fn list_marker_height_matches_the_first_line_of_a_wrapped_item(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let cx = cx.add_empty_window();
    let blocks = parse(
        "1. 前前前前前前前前前前前前前前前前前前前前 $x^2$ 后后后后后后后后后后后后后后后后后后后后",
    );
    let math_height = px(80.);
    cx.draw(
        Default::default(),
        size(px(400.), px(400.)),
        move |window, app| {
            let mut math_images = MathImages::new();
            math_images.insert(
                "x^2".to_owned(),
                Ok(MathImage {
                    image: test_render_image(app),
                    size: size(px(60.), math_height),
                }),
            );
            let selectable = SelectableText::from_blocks(&blocks);
            let selection_layout: Rc<RefCell<SelectionLayout>> = Rc::default();
            selection_layout
                .borrow_mut()
                .begin_frame(selectable.segments());
            let image_documents = HashMap::new();
            let rctx = MarkdownRenderContext {
                image_documents: &image_documents,
                type_scale: typography::current(app),
                math_images: &math_images,
                mermaid_images: &Default::default(),
                selection_layout: &selection_layout,
                selection: None,
                caret: None,
                window,
                cx: app,
            };
            let mut next_key = 0;
            div()
                .w(px(400.))
                .child(render_block(&blocks[0], &mut next_key, 0, 0, &rctx))
        },
    );
    let marker = cx.debug_bounds("markdown-list-marker").unwrap();
    let content = cx.debug_bounds("markdown-list-item-content").unwrap();
    let expected = cx.update(|_, app| typography::current(app).content_line().max(math_height));
    assert!(content.size.height > expected);
    assert_eq!((marker.size.height, marker.origin.y), (expected, px(0.)));
}

#[gpui::test]
fn selection_keyboard_extension_table_hit_and_link_click(cx: &mut TestAppContext) {
    // 1. 选区在呈现缓存更新后保持稳定
    let (_, view, cx) = window_preview_view(
        cx,
        "README.md",
        "前缀段落\n\n中间 $x^2$ 公式段落\n\n后缀段落\n",
        None,
    );
    let range = view.update(cx, |v, cx| {
        let start = v.interaction.selectable.text().find("中间").unwrap();
        let end = start + "中间".len();
        v.interaction
            .selection
            .begin_selection(&v.interaction.selectable, start, 1, false);
        v.interaction
            .selection
            .update_selection(&v.interaction.selectable, end);
        v.interaction.selection.end_selection();
        cx.notify();
        start..end
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    view.update(cx, |v, cx| {
        let mut m = MathImages::new();
        m.insert(
            "x^2".to_owned(),
            Ok(MathImage {
                image: test_render_image(cx),
                size: size(px(40.), px(20.)),
            }),
        );
        v.media.math_images = Arc::new(m);
        cx.notify();
    });
    cx.refresh().unwrap();
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(v.interaction.selection.range(), Some(range));
        assert_eq!(
            v.interaction
                .selection
                .selected_text(&v.interaction.selectable)
                .as_deref(),
            Some("中间")
        );
    });

    // 2. 键盘从单击锚点双向扩展选区
    let (_, view, cx) = window_preview_view(cx, "README.md", "hello world\n", None);
    cx.update(|w, cx| {
        let focus = view.read(cx).focus_handle(cx);
        w.focus(&focus, cx);
    });
    view.update(cx, |v, cx| {
        v.interaction
            .selection
            .begin_selection(&v.interaction.selectable, 5, 1, false);
        v.interaction.selection.end_selection();
        cx.notify();
    });
    cx.run_until_parked();
    cx.dispatch_action(SelectRight);
    cx.dispatch_action(SelectRight);
    view.update(cx, |v, _| {
        assert_eq!(v.interaction.selection.range(), Some(5..7))
    });
    for _ in 0..3 {
        cx.dispatch_action(SelectLeft);
    }
    view.update(cx, |v, _| {
        assert_eq!(v.interaction.selection.range(), Some(4..5));
        assert_eq!(v.interaction.selection.head(), 4);
        assert_eq!(
            v.interaction
                .selection
                .selected_text(&v.interaction.selectable)
                .as_deref(),
            Some("o")
        );
    });

    // 3. 表格并列单元格点击命中
    let (_, view, cx) = window_preview_view(
        cx,
        "TABLE.md",
        "前导段落文本\n\n| 甲列 | 乙列 |\n| -- | -- |\n| 丙格 | 丁格 |\n",
        None,
    );
    view.update(cx, |v, _| {
        let hit1 = v
            .interaction
            .layout
            .borrow()
            .index_for_position(point(px(20.), px(60.)))
            .unwrap();
        let hit2 = v
            .interaction
            .layout
            .borrow()
            .index_for_position(point(px(975.), px(60.)))
            .unwrap();
        assert!((19..=25).contains(&hit1));
        assert!((26..=32).contains(&hit2));
    });

    // 4. 点击文件链接触发打开回调且不落光标
    let opened = Rc::new(RefCell::new(None));
    let cb: OpenPathCallback = {
        let opened = opened.clone();
        Rc::new(move |p, _, _| *opened.borrow_mut() = Some(p))
    };
    let (_, view, cx) = window_preview_view(
        cx,
        "/project/docs/LINK.md",
        "[跳转目标](./target.md)\n",
        Some(cb),
    );
    cx.simulate_click(point(px(30.), px(30.)), Modifiers::none());
    assert_eq!(
        opened.borrow().as_deref(),
        Some(Path::new("/project/docs/./target.md"))
    );
    view.update(cx, |v, _| assert!(!v.interaction.selection.has_anchor()));
}

#[gpui::test]
fn local_markdown_images_resolve_to_reloadable_project_documents(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let image_path = dir.path().join("img.svg");
    std::fs::write(&image_path, SMALL_IMAGE_SVG).unwrap();
    let (project, _, view) =
        new_preview_view(cx, dir.path().join("doc.md"), "![图](img.svg)\n", false);

    let document = cx.read_entity(&view, |v, _| {
        v.images.documents.get("img.svg").cloned().unwrap()
    });
    let first_width = cx.read_entity(&document, |d, _| d.image().unwrap().size(0).width);

    std::fs::write(&image_path, LARGE_IMAGE_SVG).unwrap();
    project.update(cx, |p, cx| p.reload_images(vec![document.clone()], cx));
    cx.run_until_parked();

    let second_width = cx.read_entity(&document, |d, _| d.image().unwrap().size(0).width);
    assert!(second_width > first_width);
    assert_eq!(
        cx.read_entity(&view, |v, _| v
            .images
            .documents
            .get("img.svg")
            .map(Entity::entity_id)),
        Some(document.entity_id())
    );
}
