#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod app_menus;
mod appearance;
mod auto_update;
mod feedback;
mod harness;
mod locale;
mod open_with;
mod reliability;
mod settings_window;
#[cfg(target_os = "windows")]
mod single_instance;
mod workspace;

use std::{ffi::OsString, path::PathBuf, sync::Arc};

use futures::{StreamExt, channel::mpsc};
use gpui::{App, Application};
use workspace::{
    default_file_watcher_factory, handle_open_paths, open_empty_workspace, open_project_window,
};
use zcv_assets::Assets;
use zcv_i18n::fmt;
use zcv_language::LanguageRegistry;
use zcv_workspace::{WorkspaceStorage, most_recent_valid_project};

#[derive(Debug, PartialEq, Eq)]
enum InitialOpen {
    Project(Vec<PathBuf>),
    File(Vec<PathBuf>),
    Empty,
}

/// 解析启动参数：全部参数按首项分类 —— 首项为文件时按文件打开，否则按工作区根集合打开；
/// 混入的另一类参数由对应打开路径报出可见错误。无参数时回落到最近的有效工作区。
fn initial_open(
    args: impl Iterator<Item = OsString>,
    recent_project: Option<Vec<PathBuf>>,
) -> InitialOpen {
    let paths: Vec<PathBuf> = args.skip(1).map(PathBuf::from).collect();
    match paths.first() {
        Some(first) if first.is_file() => InitialOpen::File(paths),
        Some(_) => InitialOpen::Project(paths),
        None => match recent_project {
            Some(roots) => InitialOpen::Project(roots),
            None => InitialOpen::Empty,
        },
    }
}

fn open_initial(
    initial: InitialOpen,
    languages: Arc<LanguageRegistry>,
    watcher_factory: workspace::FileWatcherFactory,
    cx: &mut App,
) {
    match initial {
        InitialOpen::Project(roots) => {
            let task = open_project_window(
                roots,
                Arc::clone(&languages),
                Arc::clone(&watcher_factory),
                cx,
            );
            cx.spawn(async move |cx| {
                if let Err(error) = task.await {
                    log::error!("event=打开项目失败");
                    let fallback = cx.update(|cx| {
                        open_empty_workspace(
                            Some(fmt::workspace::open_project_failed(
                                cx,
                                format!("{error:#}"),
                            )),
                            languages,
                            watcher_factory,
                            cx,
                        )
                    });
                    fallback.await.expect("空工作区窗口应能创建");
                }
            })
            .detach();
        }
        InitialOpen::File(paths) => {
            handle_open_paths(paths, vec![], languages, watcher_factory, cx);
        }
        InitialOpen::Empty => {
            let task = open_empty_workspace(None, languages, watcher_factory, cx);
            cx.spawn(async move |_| {
                task.await.expect("空工作区窗口应能创建");
            })
            .detach();
        }
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if let Some(result) = zcv_crash::run_collector_mode(&args) {
        if let Err(error) = result {
            eprintln!("崩溃采集器失败：{error:#}");
            std::process::exit(1);
        }
        return;
    }
    let diagnostics = match reliability::Reliability::start() {
        Ok(runtime) => runtime,
        Err(error) => {
            reliability::startup_error(&format!("初始化诊断系统失败：{error:#}"));
            return;
        }
    };
    #[cfg(target_os = "windows")]
    let request = initial_open(args.iter().cloned(), None);
    #[cfg(target_os = "windows")]
    let instance = if single_instance::enforce_single_instance(
        cfg!(debug_assertions),
        std::env::var_os("ZCV_STATELESS").is_some(),
    ) {
        match single_instance::start(&request) {
            Ok(Some(instance)) => Some(instance),
            Ok(None) => {
                if let Err(error) = diagnostics.shutdown() {
                    reliability::startup_error(&format!("关闭诊断系统失败：{error:#}"));
                }
                return;
            }
            Err(error) => panic!("转交文件打开请求失败：{error:#}"),
        }
    } else {
        // 开发构建允许新旧二进制并存：不创建互斥体，也不接管文件打开请求。
        None
    };

    open_with::ensure_open_with_registration();

    let http_client = auto_update::new_http_client();
    let update_error = http_client.as_ref().err().map(|error| format!("{error:#}"));
    let mut application =
        Application::with_platform(gpui_platform::current_platform(false)).with_assets(Assets);
    if let Ok(http_client) = http_client {
        application = application.with_http_client(http_client);
    }
    let languages = Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ));
    let watcher_factory = default_file_watcher_factory();
    let (open_urls_tx, mut open_urls_rx) = mpsc::unbounded::<Vec<String>>();
    #[cfg(target_os = "windows")]
    let (instance_tx, mut instance_rx) = mpsc::unbounded::<InitialOpen>();
    #[cfg(target_os = "windows")]
    if let Some(instance) = &instance {
        instance.listen(instance_tx);
    }
    application.on_open_urls(move |urls| {
        open_urls_tx
            .unbounded_send(urls)
            .expect("文件打开事件接收任务应保持运行");
    });
    application.on_reopen({
        let languages = Arc::clone(&languages);
        let watcher_factory = Arc::clone(&watcher_factory);
        move |cx| {
            open_initial(
                initial_open(std::iter::empty(), most_recent_valid_project(cx)),
                Arc::clone(&languages),
                Arc::clone(&watcher_factory),
                cx,
            );
            cx.activate(true);
        }
    });
    let launch_diagnostics = diagnostics.clone();
    application.run(move |cx: &mut App| {
        cx.set_global(WorkspaceStorage::new(
            zcv_settings::config_dir().to_path_buf(),
        ));
        let initial = initial_open(args.into_iter(), most_recent_valid_project(cx));
        Assets.load_fonts(cx).expect("内置字体应能注册");

        zcv_settings::init(cx);
        locale::init(cx);
        appearance::init(cx);
        // 应用级唯一语言注册表：预览 Provider 与工作区内的 Project 共享同一份。
        zcv_preview::init_markdown(Arc::clone(&languages), cx);
        zcv_preview::init_svg(cx);
        zcv_preview::init_latex(cx);
        zcv_preview::init_html(cx);
        zcv_editor::init(cx, Arc::clone(&languages));
        zcv_preview::init_image(cx);
        zcv_find::init(cx);
        zcv_version_control::init(cx);
        zcv_keymap::init(cx).expect("内置快捷键应能注册");
        workspace::install_open_actions(Arc::clone(&languages), Arc::clone(&watcher_factory), cx);
        cx.on_action(|_: &zcv_actions::Quit, cx| zcv_workspace::Workspace::request_quit(cx));
        app_menus::install(cx);
        settings_window::install(cx, Arc::clone(&languages), Arc::clone(&watcher_factory));
        auto_update::init(cx, update_error);

        // 更新 helper 需要在有限时间内确认新版本已经启动；
        // 项目恢复和窗口创建可能较慢，不能把它们放在启动确认之前。
        if let Err(error) = auto_update::acknowledge_started_update() {
            log::error!("event=更新启动确认失败");
            feedback::report_error(fmt::update::ack_failed(cx, format!("{error:#}")), cx);
        }

        open_initial(
            initial,
            Arc::clone(&languages),
            Arc::clone(&watcher_factory),
            cx,
        );

        launch_diagnostics.install(cx);

        #[cfg(target_os = "windows")]
        cx.spawn({
            let languages = Arc::clone(&languages);
            let watcher_factory = Arc::clone(&watcher_factory);
            async move |cx| {
                while let Some(request) = instance_rx.next().await {
                    cx.update(|cx| match request {
                        InitialOpen::Empty => {
                            if let Some(window) = cx
                                .active_window()
                                .or_else(|| cx.windows().into_iter().next())
                            {
                                window
                                    .update(cx, |_, window, _| window.activate_window())
                                    .ok();
                            }
                            cx.activate(true);
                        }
                        request => open_initial(
                            request,
                            Arc::clone(&languages),
                            Arc::clone(&watcher_factory),
                            cx,
                        ),
                    });
                }
            }
        })
        .detach();

        cx.spawn({
            let languages = Arc::clone(&languages);
            let watcher_factory = Arc::clone(&watcher_factory);
            async move |cx| {
                while let Some(urls) = open_urls_rx.next().await {
                    cx.update(|cx| {
                        workspace::handle_open_urls(
                            urls,
                            Arc::clone(&languages),
                            Arc::clone(&watcher_factory),
                            cx,
                        )
                    });
                }
            }
        })
        .detach();

        cx.activate(true);
    });
    if let Err(error) = diagnostics.shutdown() {
        reliability::startup_error(&format!("关闭诊断系统失败：{error:#}"));
    }
}

#[cfg(test)]
#[path = "tests/support.rs"]
mod test_support;

#[cfg(test)]
#[path = "tests/main_tests.rs"]
mod tests;
