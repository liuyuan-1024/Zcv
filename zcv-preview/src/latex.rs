//! LaTeX 编译命令及工作区反馈。

mod build;
mod toolchain;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EntityId, Global, Subscription, Window,
};
use zcv_activity::{ActivityChanged, ActivityPhase, ActivitySource, BackgroundActivity};
use zcv_i18n::{fmt, key, t};
use zcv_ui::{ToastAction, ToastKind};
use zcv_workspace::{ExternalPreviewProvider, ItemHandle, Workspace, register_external_preview};

#[derive(Default)]
struct ActiveBuilds(Vec<(PathBuf, EntityId)>);

struct LatexBuildStore(Entity<ActiveBuilds>);

impl Global for LatexBuildStore {}

/// 注册 LaTeX 外部预览 Provider 与全局构建状态。可重复调用。
pub fn init(cx: &mut App) {
    let builds = cx.new(|_| ActiveBuilds::default());
    cx.set_global(LatexBuildStore(builds));
    register_external_preview(LatexPreviewProvider, cx);
}

/// 为指定工作区创建 LaTeX 编译活动源。
pub fn activity_source(workspace: EntityId, cx: &App) -> Option<Box<dyn ActivitySource>> {
    let builds = cx.try_global::<LatexBuildStore>()?.0.clone();
    Some(Box::new(LatexActivitySource { builds, workspace }))
}

struct LatexActivitySource {
    builds: Entity<ActiveBuilds>,
    workspace: EntityId,
}

impl ActivitySource for LatexActivitySource {
    fn observe(&self, changed: ActivityChanged, cx: &mut App) -> Subscription {
        cx.observe(&self.builds, move |_, cx| changed(cx))
    }

    fn collect(&self, activities: &mut Vec<BackgroundActivity>, cx: &App) {
        activities.extend(
            self.builds
                .read(cx)
                .0
                .iter()
                .filter(|(_, workspace)| *workspace == self.workspace)
                .map(|(path, _)| {
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    BackgroundActivity::new(
                        fmt::preview::latex_compile_activity(cx, name),
                        ActivityPhase::Running,
                    )
                }),
        );
    }
}

struct LatexPreviewProvider;

impl ExternalPreviewProvider for LatexPreviewProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        build::is_latex_path(path)
    }

    fn label(&self, cx: &App) -> &'static str {
        t(cx, key::preview::LATEX_COMPILE_LABEL)
    }

    fn open(
        &self,
        workspace: &mut Workspace,
        item: Box<dyn ItemHandle>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let active = cx.global::<LatexBuildStore>().0.clone();
        let owner = cx.entity().entity_id();
        let started = active.update(cx, |builds, cx| {
            if builds.0.iter().any(|(source, _)| source == &path) {
                return false;
            }
            builds.0.push((path.clone(), owner));
            cx.notify();
            true
        });
        if !started {
            workspace.show_toast(
                ToastKind::Info,
                t(cx, key::preview::LATEX_COMPILING_NOTICE),
                vec![],
                Some(Duration::from_secs(3)),
                cx,
            );
            return;
        }

        let save = workspace.save_preview_source(item.as_ref(), window, cx);
        cx.spawn(async move |workspace, cx| {
            let result = match save.await {
                Ok(()) => {
                    let source = path.clone();
                    cx.background_spawn(async move { build::compile(&source) })
                        .await
                }
                Err(error) => Err(error),
            };
            active.update(cx, |builds, cx| {
                builds.0.retain(|(source, _)| source != &path);
                cx.notify();
            });
            if let Some(workspace) = workspace.upgrade() {
                workspace.update(cx, |workspace, cx| match result {
                    Ok(path) => cx.open_with_system(&path),
                    Err(error) => {
                        log::error!("event=编译预览LaTeX失败");
                        let actions = error
                            .downcast_ref::<toolchain::CompilerError>()
                            .map_or_else(Vec::new, |error| {
                                let output = error.output.clone();
                                vec![ToastAction::new(
                                    t(cx, key::preview::LATEX_COPY_OUTPUT),
                                    move |_, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            output.clone(),
                                        ));
                                    },
                                )]
                            });
                        workspace.show_toast(
                            ToastKind::Error,
                            fmt::preview::latex_compile_failed(cx, format_args!("{error:#}")),
                            actions,
                            None,
                            cx,
                        );
                    }
                });
            }
        })
        .detach();
    }
}
