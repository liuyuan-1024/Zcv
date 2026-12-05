use gpui::{AvailableSpace, Context, TestAppContext, px};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};
use crate::test_support::test_project;

/// 单独测量真实宿主委托的控件构建与控件绘制，排除文档文本布局。
/// 固定每文件 1536 行、48 个修改块，30 组预热后的样本；耗时只用于人工比较。
#[gpui::test]
#[ignore]
fn project_diff_control_render_cost(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use std::time::Instant;

    struct ControlProbe {
        delegate: ProjectDiffHunkDelegate,
        target: HunkControlTarget,
        editor: Entity<Editor>,
    }

    impl Render for ControlProbe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.delegate
                .render_hunk_controls(&self.target, 0, &self.editor, window, cx)
                .expect("应绘制 hunk 控件")
        }
    }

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
                std::fs::write(root.join(name), &working).unwrap();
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
            let (probe, visual) = cx.add_window_view(|_, _| ControlProbe {
                delegate: ProjectDiffHunkDelegate {
                    view: view.downgrade(),
                },
                target: HunkControlTarget::Diff(hunk),
                editor,
            });
            let mut render = || {
                visual.draw(
                    gpui::point(px(0.), px(0.)),
                    gpui::size(AvailableSpace::MinContent, AvailableSpace::MinContent),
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
