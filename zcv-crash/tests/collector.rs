//! 故意崩溃只发生在此测试可执行文件的子进程。
use std::{
    env, fs,
    process::Command,
    time::{Duration, Instant},
};
use zcv_log::{Policy, PreparedSession, Runtime, Session};
fn main() {
    let args: Vec<_> = env::args_os().collect();
    if args
        .get(1)
        .is_some_and(|arg| arg == "--zcv-crash-collector")
        && fs::read_to_string(std::path::Path::new(&args[2]).join("probe-case"))
            .is_ok_and(|case| case == "stalled-startup")
    {
        loop {
            std::thread::park();
        }
    }
    if let Some(result) = zcv_crash::run_collector_mode(&args) {
        result.unwrap();
        return;
    }
    if args.get(1).is_some_and(|arg| arg == "--probe") {
        let root = std::path::Path::new(&args[2]);
        let policy: Policy = serde_json::from_str(r#"{"level":"INFO","modules":{},"file_bytes":10485760,"event_bytes":65536,"log_budget_bytes":104857600,"log_days":14,"crash_budget_bytes":524288000,"crash_days":30,"repeat_interval_ms":1000}"#).unwrap();
        let prepared =
            PreparedSession::new(root, &Session::new("测试", "测试提交", "测试构建")).unwrap();
        let without_diagnostics = args[3] == "native-without-diagnostics";
        let directory = prepared.directory().to_path_buf();
        fs::write(directory.join("probe-case"), args[3].to_str().unwrap()).unwrap();
        let _log = if without_diagnostics {
            None
        } else {
            zcv_crash::prepare_emergency(&directory).unwrap();
            let log = Runtime::start(prepared.clone(), policy).unwrap();
            log.install().unwrap();
            Some(log)
        };
        if args[3] == "panic-without-collector" {
            panic!("敏感测试文档");
        }
        let started = Instant::now();
        let crash = match zcv_crash::Runtime::start(&directory) {
            Ok(crash) => crash,
            Err(error) => {
                if args[3] == "stalled-startup" {
                    assert!(format!("{error:#}").contains("超时"));
                    assert!(started.elapsed() < Duration::from_secs(12));
                    return;
                }
                eprintln!("采集器测试初始化失败：{error:#}");
                match fs::read_to_string(directory.join("collector.log")) {
                    Ok(details) => eprintln!("采集器诊断：{details}"),
                    Err(error) => eprintln!("无法读取采集器诊断：{error}"),
                }
                std::process::exit(1);
            }
        };
        match args[3].to_str().unwrap() {
            "normal" => {
                crash.shutdown().unwrap();
                return;
            }
            "native" | "native-without-diagnostics" => native::fault(),
            case => {
                // 测试 profile 使用 unwind；在 hook 完成后模拟发布构建的 abort。
                let hook = std::panic::take_hook();
                std::panic::set_hook(Box::new(move |info| {
                    hook(info);
                    std::process::abort();
                }));
                match case {
                    "unwrap" => {
                        let value = "敏感测试凭据".parse::<u32>().map_err(|_| "敏感测试凭据");
                        value.unwrap();
                    }
                    "assert" => assert!(env::var_os("ZCV_UNSET_PROBE").is_some(), "敏感测试文档"),
                    "index" => {
                        let values = [0];
                        let index = args.len();
                        std::hint::black_box(values[index]);
                    }
                    "panic-while-formatting" => {
                        struct PanicMessage;
                        impl std::fmt::Display for PanicMessage {
                            fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                                panic!("敏感测试文档");
                            }
                        }
                        log::info!("{}", PanicMessage);
                    }
                    _ => panic!("无效测试场景"),
                }
            }
        }
        panic!("崩溃探针不应返回");
    }
    let cases = [
        "panic-without-collector",
        "stalled-startup",
        "normal",
        "unwrap",
        "assert",
        "index",
        "native",
        "native-without-diagnostics",
        "panic-while-formatting",
    ];
    let selected: Vec<_> = args
        .iter()
        .skip(1)
        .map(|arg| arg.to_str().unwrap())
        .collect();
    assert!(
        selected.iter().all(|case| cases.contains(case)),
        "无效采集测试场景"
    );
    for case in cases
        .into_iter()
        .filter(|case| selected.is_empty() || selected.contains(case))
    {
        // 成功后显式删除；任何断言失败都保留现场。
        let temp = tempfile::tempdir().unwrap().keep();
        eprintln!("采集探针：{case}；材料目录：{}", temp.display());
        let mut child = Command::new(env::current_exe().unwrap())
            .arg("--probe")
            .arg(&temp)
            .arg(case)
            .spawn()
            .unwrap();
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if started.elapsed() > Duration::from_secs(30) {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("采集探针超时：{case}");
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        if case == "normal" || case == "stalled-startup" {
            assert!(
                status.success(),
                "正常关闭探针失败；材料目录：{}",
                temp.display()
            );
            fs::remove_dir_all(&temp).unwrap();
            continue;
        }
        assert!(!status.success());
        let directory = fs::read_dir(&temp)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.is_dir())
            .unwrap();
        if case == "panic-without-collector" {
            let panic = fs::read_to_string(directory.join("incident/panic.txt")).unwrap();
            assert!(panic.contains("Rust panic"));
            assert!(panic.contains("collector.rs"));
            assert!(!panic.contains("敏感测试"));
            assert!(!directory.join("incident/dump.dmp").exists());
            fs::remove_dir_all(&temp).unwrap();
            continue;
        }
        let summary = directory.join("incident/摘要.txt");
        let started = Instant::now();
        while !summary.exists() {
            if started.elapsed() >= Duration::from_secs(15) {
                let diagnostics = fs::read_to_string(directory.join("collector.log"))
                    .unwrap_or_else(|error| format!("无法读取采集器诊断：{error}"));
                let report_error = fs::read_to_string(directory.join("collector-error.txt"))
                    .unwrap_or_else(|error| format!("未取得摘要发布错误记录：{error}"));
                panic!(
                    "事故摘要未发布：{case}；探针退出状态：{status}；材料已保留：{}\n{diagnostics}\n{report_error}",
                    temp.display()
                );
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            fs::metadata(directory.join("incident/dump.dmp"))
                .unwrap()
                .len()
                > 0
        );
        let summary = fs::read_to_string(summary).unwrap();
        assert!(summary.contains("测试构建"));
        assert!(!summary.contains("敏感测试"));
        if case == "native-without-diagnostics" {
            assert!(summary.contains("类型：原生致命异常"));
            assert!(summary.contains("无法核对事故预算"));
            assert!(summary.contains("panic 元数据缺失"));
            assert!(!directory.join("app-000000.log").exists());
        } else if case == "native" {
            assert!(summary.contains("类型：原生致命异常"));
            assert!(
                fs::read(directory.join("incident/panic.txt"))
                    .unwrap()
                    .is_empty()
            );
        } else {
            assert!(summary.contains("类型：Rust panic"));
            assert!(summary.contains("collector.rs"));
            assert!(
                !fs::read(directory.join("incident/panic.txt"))
                    .unwrap()
                    .is_empty()
            );
        }
        fs::remove_dir_all(&temp).unwrap();
    }
}
#[cfg(unix)]
mod native {
    pub(super) fn fault() {
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        assert!(page_size > 0, "无法取得内存页大小");
        let page = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                page_size as usize,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        assert_ne!(
            page,
            libc::MAP_FAILED,
            "无法准备原生异常探针：{}",
            std::io::Error::last_os_error()
        );
        // 由 CPU 访问不可读页面，触发真实内存异常；不创建非法 Rust 引用或解引用。
        unsafe {
            read_protected_page(page);
            libc::munmap(page, page_size as usize);
        }
        panic!("访问受保护页面应产生原生异常");
    }
    #[cfg(target_arch = "aarch64")]
    unsafe fn read_protected_page(page: *mut libc::c_void) {
        unsafe {
            std::arch::asm!("ldr {value}, [{page}]", page = in(reg) page, value = out(reg) _, options(nostack, readonly));
        }
    }
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    unsafe fn read_protected_page(page: *mut libc::c_void) {
        unsafe {
            std::arch::asm!("mov {value}, [{page}]", page = in(reg) page, value = out(reg) _, options(nostack, readonly));
        }
    }
}
#[cfg(windows)]
mod native {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn RaiseException(code: u32, flags: u32, count: u32, args: *const usize);
    }
    pub(super) fn fault() {
        unsafe {
            RaiseException(0xc0000005, 1, 0, std::ptr::null());
        }
    }
}
