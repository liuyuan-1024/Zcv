use std::{fs, time::Instant};

use gpui::{AvailableSpace, Context, Modifiers, Pixels, TestAppContext, point, px, size};
use zcv_editor::{DiffHunkDelegate, HunkControlTarget};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};
use crate::test_support::test_project;

struct HunkControlProbe {
    delegate: ProjectDiffHunkDelegate,
    target: HunkControlTarget,
    editor: Entity<Editor>,
    line_height: Option<Pixels>,
}

impl Render for HunkControlProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line_height = self.line_height.unwrap_or_else(|| window.line_height());
        self.delegate
            .render_hunk_controls(&self.target, 0, line_height, &self.editor, window, cx)
            .expect("应绘制 hunk 控件")
    }
}

/// 单独测量真实宿主委托的控件构建与控件绘制，排除文档文本布局。
/// 固定每文件 1536 行、48 个修改块，30 组预热后的样本；耗时只用于人工比较。
#[gpui::test]
#[ignore]
fn project_diff_control_render_cost(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    for kind in [ProjectDiffKind::Staged, ProjectDiffKind::Unstaged] {
        for file_count in [2, 16] {
            let base = (0..1536)
                .map(|line| format!("let line_{line} = original_value;\n"))
                .collect::<String>();
            let working = (0..1536)
                .map(|line| {
                    if line % 32 < 8 {
                        format!("let line_{line} = changed_value;\n")
                    } else {
                        format!("let line_{line} = original_value;\n")
                    }
                })
                .collect::<String>();
            let names = (0..file_count)
                .map(|index| format!("file_{index:02}.rs"))
                .collect::<Vec<_>>();
            let initial_files = names
                .iter()
                .map(|name| (name.as_str(), base.as_bytes()))
                .collect::<Vec<_>>();
            let (_directory, root) = repository_with_files(&initial_files);
            for name in &names {
                fs::write(root.join(name), &working).unwrap();
            }
            if kind == ProjectDiffKind::Staged {
                run_in(&root, &["git", "add", "."]);
            }
            let project = test_project(root, cx);
            let view = cx.new(|cx| DiffView::new(kind, project, cx));
            cx.run_until_parked();
            let hunk = cx.update_entity(&view, |view, cx| {
                let snapshot = view
                    .multi_buffer
                    .update(cx, |buffer, cx| buffer.snapshot(cx));
                snapshot
                    .diff_hunks_in_lines(
                        snapshot.line_count().saturating_sub(20)..snapshot.line_count(),
                    )
                    .pop()
                    .expect("应有可见 hunk")
                    .1
                    .source
            });
            let editor = cx.read_entity(&view, |view, _| view.editor.clone());
            let (probe, visual) = cx.add_window_view(|_, _| HunkControlProbe {
                delegate: ProjectDiffHunkDelegate {
                    view: view.downgrade(),
                },
                target: HunkControlTarget::Diff(hunk),
                editor,
                line_height: None,
            });
            let mut render = || {
                visual.draw(
                    point(px(0.), px(0.)),
                    size(AvailableSpace::MinContent, AvailableSpace::MinContent),
                    |_, _| probe.clone().into_any_element(),
                );
            };
            for _ in 0..10 {
                render();
            }
            let mut samples = Vec::new();
            for _ in 0..30 {
                let start = Instant::now();
                for _ in 0..10 {
                    render();
                }
                samples.push(start.elapsed().as_secs_f64() * 1000.0 / 10.0);
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "宿主控件 {kind:?}/{file_count} 文件：中位数 {:.6} ms，范围 {:.6}..{:.6} ms",
                samples[15], samples[0], samples[29]
            );
        }
    }
}

#[gpui::test]
fn hunk_actions_fit_one_code_line_and_annotate_is_clickable(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for kind in [ProjectDiffKind::Unstaged, ProjectDiffKind::Staged] {
        let (_directory, root) = repository_with_files(&[("demo.rs", b"old\n")]);
        fs::write(root.join("demo.rs"), "new\n").unwrap();
        if kind == ProjectDiffKind::Staged {
            run_in(&root, &["git", "add", "."]);
        }
        let project = test_project(root, cx);
        let (view, visual) = cx.add_window_view(move |_, cx| DiffView::new(kind, project, cx));
        visual.run_until_parked();
        visual.refresh().unwrap();
        let header = visual.debug_bounds("file-header").unwrap();
        let line = visual
            .update(|window, cx| zcv_workspace::typography_for_window(window, cx).content_line());
        visual.simulate_mouse_move(
            point(header.center().x, header.bottom() + line / 2.),
            None,
            Modifiers::default(),
        );
        visual.refresh().unwrap();
        let bar = visual
            .debug_bounds("project-diff-hunk-actions")
            .expect("悬停应显示差异块操作条");
        assert!(
            bar.top() == header.bottom() && bar.size.height == line,
            "操作条应与首行等高且对齐，标题 {header:?}，行高 {line:?}，操作条 {bar:?}"
        );
        if kind == ProjectDiffKind::Unstaged {
            visual.simulate_click(
                point(bar.left() + bar.size.width / 5., bar.bottom() - px(2.)),
                Modifiers::default(),
            );
            visual.run_until_parked();
            visual.refresh().unwrap();
            assert!(
                visual.debug_bounds("annotation-draft").is_some(),
                "点击标注按钮应打开行内标注草稿"
            );
            assert!(
                view.read_with(visual, |view, cx| view.overall_annotation_summary(cx).total) == 0,
                "未提交草稿不应计入已保存标注"
            );
        }
    }
}

#[gpui::test]
fn hunk_actions_follow_editor_line_height_instead_of_window_line_height(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    let (_directory, root) = repository_with_files(&[("demo.rs", b"old\n")]);
    fs::write(root.join("demo.rs"), "new\n").unwrap();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    let hunk = cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        snapshot
            .diff_hunks_in_lines(0..snapshot.line_count())
            .pop()
            .expect("应有可见 hunk")
            .1
            .source
    });
    let editor = cx.read_entity(&view, |view, _| view.editor.clone());
    let custom_line_height = px(28.);
    let (probe, visual) = cx.add_window_view(|window, _| {
        assert_ne!(
            window.line_height(),
            custom_line_height,
            "测试应使用不同于窗口默认行高的编辑器行高"
        );
        HunkControlProbe {
            delegate: ProjectDiffHunkDelegate {
                view: view.downgrade(),
            },
            target: HunkControlTarget::Diff(hunk),
            editor,
            line_height: Some(custom_line_height),
        }
    });
    visual.draw(
        point(px(0.), px(0.)),
        size(AvailableSpace::MinContent, AvailableSpace::MinContent),
        |_, _| probe.clone().into_any_element(),
    );
    let bar = visual
        .debug_bounds("project-diff-hunk-actions")
        .expect("应渲染差异块操作条");
    assert_eq!(
        bar.size.height, custom_line_height,
        "操作条高度应严格等于传入的编辑器行高"
    );
}
