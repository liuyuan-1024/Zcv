use std::{path::PathBuf, sync::Arc};

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};

use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, SoftWrapMode, UserSettings};
use zcv_text::{Buffer, BufferConfig, Edit, Line, TransactionMetadata};

use super::{
    super::{
        test_support::{diff_hunks, inject_editor_diff, test_buffer, test_file},
        *,
    },
    support::*,
};
use crate::display_map::{DisplayColumn, DisplayPoint, DisplayRow, test_support::TextBlockSource};

fn named_buffer(path: &str, text: &str, cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
    let buffer = test_buffer(cx, text);
    buffer.update(cx, |b, cx| {
        b.file_updated(test_file(PathBuf::from(path)), cx)
    });
    buffer
}

fn full_file_multibuffer(
    files: &[(&str, &str)],
    cx: &mut TestAppContext,
) -> (Vec<Entity<LanguageBuffer>>, Entity<MultiBuffer>) {
    let buffers: Vec<_> = files.iter().map(|(p, t)| named_buffer(p, t, cx)).collect();
    let combined = cx.new(MultiBuffer::empty);
    for buf in &buffers {
        let len = cx.read_entity(buf, |b, _| b.len_bytes());
        combined.update(cx, |mb, cx| {
            mb.set_excerpts_for_path(
                vec![ExcerptRange::new(
                    buf.clone(),
                    MultiBufferRange::new(MultiBufferOffset::ZERO, len)
                        .unwrap()
                        .into(),
                    Vec::new(),
                )],
                cx,
            );
        });
    }
    (buffers, combined)
}

fn block_header_rows(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<(usize, PathBuf)> {
    cx.read_entity(editor, |editor, cx| {
        let snap = editor.display_snapshot(cx);
        let mut rows = snap.rows(DisplayRow::ZERO, snap.line_count());
        let mut result = Vec::new();
        while let Some(row) = rows.next() {
            if let Some(block) = row.block() {
                result.push((
                    row.index().get(),
                    block.source.text_excerpt().path().to_path_buf(),
                ));
            }
        }
        result
    })
}

fn primary_and_point(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
) -> (Selection, DisplayPoint) {
    cx.read_entity(editor, |editor, cx| {
        let primary = *editor.selections(cx).primary();
        let pt = editor
            .display_snapshot(cx)
            .selection_head_display_point(primary)
            .unwrap();
        (primary, pt)
    })
}

#[gpui::test]
fn soft_wrap_diff_rebuild_staging_and_cjk_crlf_keep_wrap_invariants(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 压力回归：200 次带 diff 的编辑重建保持 Wrap 输入覆盖
    let text: String = (0..200).map(|r| format!("s{r:03}\n")).collect();
    let buffer = named_buffer("src/a.rs", &text, cx);
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    editor.update(cx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    let base: String = (0..200)
        .map(|r| {
            if r % 13 == 0 {
                format!("b{r:03}\n")
            } else {
                format!("s{r:03}\n")
            }
        })
        .collect();
    inject_editor_diff(
        &editor,
        &buffer,
        Vec::new(),
        Some(Arc::from(base.as_str())),
        cx,
    );
    cx.run_until_parked();
    let mut len = text.len();
    for round in 0..200usize {
        let offset = (round * 13) % len.max(1);
        editor.update(cx, |e, cx| {
            e.multi_buffer.update(cx, |mb, cx| {
                mb.edit(
                    vec![Edit::insert(MultiBufferOffset::new(offset).into(), "n\n").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
            });
        });
        len += 2;
        cx.run_until_parked();
    }
    cx.refresh().expect("压力编辑后的软换行帧应能完成布局");

    // 2. 暂存修改型与删除型 hunk 时 Wrap 变换树保持自洽且维持软换行
    let fill = "x".repeat(120);
    for deleted_hunk in [false, true] {
        let (mut working, mut base) = (String::new(), String::new());
        for i in 0..1500 {
            if i == 750 {
                if deleted_hunk {
                    base.push_str(&format!("deleted {i} {fill}\r\n"));
                } else {
                    working.push_str(&format!("new {i} {fill}\r\n"));
                    base.push_str(&format!("old {i} {fill}\r\n"));
                }
            } else {
                working.push_str(&format!("line {i} {fill}\r\n"));
                base.push_str(&format!("line {i} {fill}\r\n"));
            }
        }
        let buf = named_buffer("src/a.rs", &working, cx);
        let (ed, vcx) = cx.add_window_view({
            let buf = buf.clone();
            move |_, cx| Editor::from_language_buffer(buf, EditorMode::Full, cx)
        });
        vcx.run_until_parked();
        vcx.update_entity(&ed, |e, cx| {
            e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
        });
        vcx.run_until_parked();
        vcx.refresh().unwrap();
        assert!(vcx.read_entity(&ed, |e, cx| e.display_snapshot(cx).is_wrapped()));
        inject_editor_diff(&ed, &buf, Vec::new(), Some(Arc::from(base)), vcx);
        assert!(vcx.read_entity(&ed, |e, cx| !diff_hunks(e, cx).is_empty()));
        ed.update(vcx, |e, cx| e.toggle_diff_hunk_at(0, cx));
        vcx.run_until_parked();
        vcx.refresh().unwrap();
        assert!(vcx.read_entity(&ed, |e, cx| e.display_snapshot(cx).is_wrapped()));
        inject_editor_diff(&ed, &buf, Vec::new(), Some(Arc::from(working)), vcx);
        vcx.run_until_parked();
        vcx.refresh().unwrap();
        assert!(vcx.read_entity(&ed, |e, cx| e.display_snapshot(cx).is_wrapped()));
    }

    // 3. 中文 CRLF 归一化后展开 hunk，全范围坐标映射落在行内容内
    let cjk_fill = "中文注释内容".repeat(40);
    let (mut working, mut base) = (String::new(), String::new());
    for i in 0..12 {
        if i == 6 {
            working.push_str("新增\t中文交内容\r\n");
            base.push_str("旧\t中文交内容\r\n");
        } else {
            working.push_str(&format!("行 {i} {cjk_fill}\r\n"));
            base.push_str(&format!("行 {i} {cjk_fill}\r\n"));
        }
    }
    let buf = named_buffer("src/a.rs", &working, cx);
    let (ed, vcx) = cx.add_window_view({
        let buf = buf.clone();
        move |_, cx| Editor::from_language_buffer(buf, EditorMode::Full, cx)
    });
    vcx.run_until_parked();
    vcx.update_entity(&ed, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    vcx.run_until_parked();
    vcx.refresh().unwrap();
    inject_editor_diff(&ed, &buf, Vec::new(), Some(Arc::from(base)), vcx);
    ed.update(vcx, |e, cx| e.toggle_diff_hunk_at(0, cx));
    vcx.run_until_parked();
    vcx.refresh().unwrap();
    vcx.read_entity(&ed, |e, cx| {
        let display = e.display_snapshot(cx);
        let len = display.buffer_snapshot().len_bytes().get();
        for offset in 0..len {
            let _ = display.offset_to_display_point_with_bias(
                MultiBufferOffset::new(offset),
                DisplayBias::Right,
            );
            if let Ok(range) = MultiBufferRange::new(
                MultiBufferOffset::new(offset),
                MultiBufferOffset::new((offset + 1).min(len)),
            ) {
                let _ = display.project_text_range(range);
            }
        }
    });
}

#[gpui::test]
fn soft_wrap_continuation_click_row_end_navigation_and_horizontal_arrows(cx: &mut TestAppContext) {
    use zcv_actions::{
        MoveLeft, MoveRight, MoveToBeginningOfLine, MoveToEndOfLine, MoveUp, SelectRight,
    };

    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 续行点击命中续行起点
    let buf = test_buffer(cx, "    aaaa bbbb cccc dddd eeee ".repeat(10));
    let (ed, vcx) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buf, cx));
    ed.update(vcx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    vcx.run_until_parked();
    let continuation_offset = vcx.read_entity(&ed, |e, cx| {
        let snap = e.display_snapshot(cx);
        assert!(snap.line_count() > 1);
        snap.display_point_to_offset(DisplayPoint::new(DisplayRow::new(1), DisplayColumn::ZERO))
            .unwrap()
    });
    vcx.simulate_click(point(px(80.), px(30.)), Modifiers::default());
    vcx.read_entity(&ed, |e, cx| {
        assert_eq!(e.selections(cx).primary().head(), continuation_offset)
    });

    // 2. 软换行行尾点击、Home、End、带大 goal_x 上移与左右方向键/选区折叠
    let cjk_buf = test_buffer(cx, "中文软换行第一行末尾光标测试文本".repeat(30));
    let (ed, vcx) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(cjk_buf, cx));
    ed.update(vcx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    vcx.run_until_parked();

    let (row0_end, row1_end, prev_char, next_char) = vcx.read_entity(&ed, |e, cx| {
        let snap = e.display_snapshot(cx);
        assert!(snap.line_count() >= 3);
        let (r0, b0) = snap.end_of_row(DisplayPoint::ZERO).unwrap();
        assert_eq!(b0, DisplayBias::Left);
        let (r1, _) = snap
            .end_of_row(DisplayPoint::new(DisplayRow::new(1), DisplayColumn::ZERO))
            .unwrap();
        let ch = snap.buffer_snapshot().byte_to_char(r0).unwrap();
        let prev = snap
            .buffer_snapshot()
            .char_to_byte(zcv_text::CharOffset::new(ch.get() - 1))
            .unwrap();
        let next = snap
            .buffer_snapshot()
            .char_to_byte(zcv_text::CharOffset::new(ch.get() + 1))
            .unwrap();
        (r0, r1, prev, next)
    });

    // 点击第 1 行末尾空白 -> 留在第 1 行末尾（Left）
    let right_x = vcx.update(|w, _| w.viewport_size().width - px(24.));
    vcx.simulate_click(point(right_x, px(10.)), Modifiers::default());
    let (sel, pt) = primary_and_point(&ed, vcx);
    assert_eq!(
        (sel.head(), sel.bias(), pt.row()),
        (row0_end, DisplayBias::Left, DisplayRow::ZERO)
    );
    assert!(pt.column().get() > 0);

    // Home -> 行首（Right），End -> 第 1 行末尾（Left）
    ed.update_in(vcx, |e, w, cx| {
        e.handle_move_to_beginning_of_line(&MoveToBeginningOfLine, w, cx)
    });
    let (sel, _) = primary_and_point(&ed, vcx);
    assert_eq!(
        (sel.head(), sel.bias()),
        (MultiBufferOffset::ZERO, DisplayBias::Right)
    );

    ed.update_in(vcx, |e, w, cx| {
        e.handle_move_to_end_of_line(&MoveToEndOfLine, w, cx)
    });
    let (sel, pt) = primary_and_point(&ed, vcx);
    assert_eq!(
        (sel.head(), sel.bias(), pt.row()),
        (row0_end, DisplayBias::Left, DisplayRow::ZERO)
    );

    // 第 2 行末尾大 goal_x 按 ↑ -> 第 1 行末尾（Left）
    ed.update_in(vcx, |e, w, cx| {
        e.set_selections(
            SelectionSet::new(vec![
                Selection::caret(row1_end)
                    .with_bias(DisplayBias::Left)
                    .with_goal(Some(10_000.0)),
            ]),
            cx,
        );
        e.handle_move_up(&MoveUp, w, cx);
    });
    let (sel, pt) = primary_and_point(&ed, vcx);
    assert_eq!(
        (sel.head(), sel.bias(), pt.row()),
        (row0_end, DisplayBias::Left, DisplayRow::ZERO)
    );

    // 水平方向键双向跨软换行断点：prev -> row0_end(Left) -> row0_end(Right) -> next -> 对称返回
    ed.update_in(vcx, |e, w, cx| {
        e.set_selections(SelectionSet::caret(prev_char), cx);
        e.handle_move_right(&MoveRight, w, cx);
    });
    let (sel, pt) = primary_and_point(&ed, vcx);
    assert_eq!(
        (sel.head(), sel.bias(), pt.row()),
        (row0_end, DisplayBias::Left, DisplayRow::ZERO)
    );

    ed.update_in(vcx, |e, w, cx| e.handle_move_right(&MoveRight, w, cx));
    let (sel, pt) = primary_and_point(&ed, vcx);
    assert_eq!(
        (sel.head(), sel.bias(), pt.row()),
        (row0_end, DisplayBias::Right, DisplayRow::new(1))
    );

    ed.update_in(vcx, |e, w, cx| e.handle_move_right(&MoveRight, w, cx));
    assert_eq!(primary_and_point(&ed, vcx).0.head(), next_char);

    ed.update_in(vcx, |e, w, cx| e.handle_move_left(&MoveLeft, w, cx));
    let (sel, _) = primary_and_point(&ed, vcx);
    assert_eq!((sel.head(), sel.bias()), (row0_end, DisplayBias::Right));

    ed.update_in(vcx, |e, w, cx| e.handle_move_left(&MoveLeft, w, cx));
    let (sel, pt) = primary_and_point(&ed, vcx);
    assert_eq!(
        (sel.head(), sel.bias(), pt.row()),
        (row0_end, DisplayBias::Left, DisplayRow::ZERO)
    );

    ed.update_in(vcx, |e, w, cx| e.handle_move_left(&MoveLeft, w, cx));
    assert_eq!(primary_and_point(&ed, vcx).0.head(), prev_char);

    // Shift+→ 选到行尾（Left）-> → 折叠留在行尾 -> Shift+→ 直接选中第 2 行首字符
    ed.update_in(vcx, |e, w, cx| e.handle_select_right(&SelectRight, w, cx));
    let sel = primary_and_point(&ed, vcx).0;
    assert_eq!(
        (sel.start(), sel.end(), sel.bias()),
        (prev_char, row0_end, DisplayBias::Left)
    );

    ed.update_in(vcx, |e, w, cx| e.handle_move_right(&MoveRight, w, cx));
    let sel = primary_and_point(&ed, vcx).0;
    assert!(sel.is_caret() && sel.head() == row0_end && sel.bias() == DisplayBias::Left);

    ed.update_in(vcx, |e, w, cx| e.handle_select_right(&SelectRight, w, cx));
    let sel = primary_and_point(&ed, vcx).0;
    assert_eq!(
        (sel.start(), sel.end(), sel.bias()),
        (row0_end, next_char, DisplayBias::Right)
    );
}

#[gpui::test]
fn vertical_movement_skips_excerpt_boundary_and_single_line_never_wraps(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 跨 ExcerptBoundary 上下移动与点击间隙行尾、文首按 ↑
    let content: String = (0..20).map(|i| format!("line {i}\n")).collect();
    let buffer = test_buffer(cx, content);
    let multi = cx.new(MultiBuffer::empty_tree_ordered);
    multi.update(cx, |mb, cx| {
        mb.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(buffer.clone(), 0..3, cx),
                ExcerptRange::line_range(buffer.clone(), 10..13, cx),
            ],
            cx,
        );
    });
    let (ed, vcx) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(multi, cx));
    vcx.run_until_parked();

    let (first_end_row, second_start_row, first_last_start, first_content_end) =
        vcx.read_entity(&ed, |e, cx| {
            let snap = e.display_snapshot(cx);
            let mut ex = snap.buffer_snapshot().excerpts();
            let (first, second) = (ex.next().unwrap(), ex.next().unwrap());
            let first_end =
                MultiBufferOffset::new(first.output_range().end().get().saturating_sub(1));
            let last_line = snap.buffer_snapshot().byte_to_line(first_end).unwrap();
            let last_start = snap.buffer_snapshot().line_start_byte(last_line).unwrap();
            let r1 = snap
                .offset_to_display_point_with_bias(first_end, DisplayBias::Left)
                .unwrap()
                .row();
            let r2 = snap
                .offset_to_display_point_with_bias(
                    second.output_range().start(),
                    DisplayBias::Right,
                )
                .unwrap()
                .row();
            assert!(r2.get() > r1.get() + 1);
            assert_eq!(snap.buffer_snapshot().line_count(), 6);
            (r1, r2, last_start, first_end)
        });

    ed.update_in(vcx, |e, w, cx| {
        let start = e
            .display_snapshot(cx)
            .buffer_snapshot()
            .excerpts()
            .nth(1)
            .unwrap()
            .output_range()
            .start();
        e.set_selections(SelectionSet::new(vec![Selection::caret(start)]), cx);
        e.handle_move_up(&MoveUp, w, cx);
    });
    let (sel, pt) = primary_and_point(&ed, vcx);
    assert_eq!((sel.head(), pt.row()), (first_last_start, first_end_row));

    ed.update_in(vcx, |e, w, cx| e.handle_move_down(&MoveDown, w, cx));
    assert_eq!(primary_and_point(&ed, vcx).1.row(), second_start_row);

    ed.update(vcx, |e, cx| {
        e.begin_selection(
            DisplayPoint::new(first_end_row, DisplayColumn::new(6)),
            1,
            false,
            cx,
        )
    });
    assert_eq!(primary_and_point(&ed, vcx).0.head(), first_content_end);

    ed.update_in(vcx, |e, w, cx| {
        e.set_selections(
            SelectionSet::new(vec![Selection::caret(MultiBufferOffset::ZERO)]),
            cx,
        );
        e.handle_move_up(&MoveUp, w, cx);
    });
    assert_eq!(
        primary_and_point(&ed, vcx).0.head(),
        MultiBufferOffset::ZERO
    );

    // 2. 单行编辑器免疫软换行并水平跟随光标
    let single = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let (_host, vcx) = cx.add_window_view({
        let editor = single.clone();
        |_, _| NarrowSingleLineHost { editor }
    });
    single.update(vcx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
        e.set_text("抗突发错误光子太赫兹通信.md", cx);
    });
    vcx.run_until_parked();
    vcx.read_entity(&single, |e, cx| {
        assert_eq!(e.display_snapshot(cx).line_count(), 1);
        assert!(e.scroll_offset().x > Pixels::ZERO);
    });
}

#[gpui::test]
fn multibuffer_soft_wrap_block_reuse_relocation_and_folding(cx: &mut TestAppContext) {
    // 1. MultiBuffer 走常规 WrapMap 管线，整文件折叠/展开恢复行数
    cx.set_global(SettingsStore::new(UserSettings {
        soft_wrap: SoftWrapMode::None,
        ..UserSettings::default()
    }));
    let long = "    引擎内容很长，需要在多文件编辑器中正常软换行。".repeat(30);
    let (bufs, combined) = full_file_multibuffer(&[("文档/引擎.md", &long)], cx);
    let source_path = cx.read_entity(&bufs[0], |b, _| b.file_path().unwrap());
    let (ed, vcx) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(combined, cx));
    vcx.run_until_parked();
    let unwrapped = vcx.read_entity(&ed, |e, cx| e.display_snapshot(cx).line_count());
    ed.update(vcx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    vcx.run_until_parked();
    let wrapped = vcx.read_entity(&ed, |e, cx| e.display_snapshot(cx).line_count());
    assert!(wrapped > unwrapped);
    ed.update(vcx, |e, cx| e.toggle_file_fold(&source_path, cx));
    assert_eq!(
        vcx.read_entity(&ed, |e, cx| e.display_snapshot(cx).line_count()),
        2
    );
    ed.update(vcx, |e, cx| e.toggle_file_fold(&source_path, cx));
    assert_eq!(
        vcx.read_entity(&ed, |e, cx| e.display_snapshot(cx).line_count()),
        wrapped
    );

    // 2. 软换行 MultiBuffer：行内等宽编辑复用块行，插入换行重定位后续文件头
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (bufs, combined) = full_file_multibuffer(
        &[
            ("a.rs", "let alpha = 1;\nlet beta = 2;\n"),
            ("b.rs", "let gamma = 3;\n"),
        ],
        cx,
    );
    let (ed, vcx) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(combined, cx));
    vcx.run_until_parked();
    ed.update(vcx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    vcx.run_until_parked();

    let before = block_header_rows(&ed, vcx);
    assert_eq!(
        before,
        vec![(0, PathBuf::from("a.rs")), (5, PathBuf::from("b.rs"))]
    );

    vcx.update_entity(&bufs[0], |s, cx| {
        s.edit(
            [Edit::replace(
                MultiBufferRange::new(MultiBufferOffset::new(4), MultiBufferOffset::new(9))
                    .unwrap()
                    .into(),
                "ALPHA",
            )],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    vcx.run_until_parked();
    assert_eq!(block_header_rows(&ed, vcx), before);

    vcx.update_entity(&bufs[0], |s, cx| {
        s.edit(
            [Edit::insert(MultiBufferOffset::new(14).into(), "\n").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    vcx.run_until_parked();
    assert_eq!(
        block_header_rows(&ed, vcx),
        vec![(0, PathBuf::from("a.rs")), (6, PathBuf::from("b.rs"))]
    );

    // 3. 软换行下折叠 Markdown 标题章节保持 Wrap 变换树不变量
    let md_buf = Buffer::from_text(
        "# 架构决策记录\n\n第一段正文。\n\n第二段正文。\n\n第三段正文。\n".to_owned(),
        BufferConfig::default(),
    )
    .unwrap();
    let md_src = cx.new(|cx| {
        LanguageBuffer::new(
            md_buf,
            Some(test_file(PathBuf::from("docs/架构决策记录.md"))),
            crate::test_support::test_registry(),
            cx,
        )
    });
    let (ed, vcx) =
        cx.add_window_view(move |_, cx| Editor::from_language_buffer(md_src, EditorMode::Full, cx));
    vcx.run_until_parked();
    vcx.update_entity(&ed, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    vcx.run_until_parked();
    vcx.update_entity(&ed, |e, cx| e.toggle_fold_at_line(Line::ZERO, cx));
    vcx.run_until_parked();
    assert!(vcx.read_entity(&ed, |e, cx| {
        e.display_snapshot(cx)
            .fold_anchor_lines()
            .contains(&Line::ZERO)
    }));
}
