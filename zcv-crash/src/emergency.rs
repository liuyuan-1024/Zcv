//! 预开的独立文件只记录最小 panic 元数据；线程堆栈由原生转储取得。
use anyhow::{Context as _, Result};
use std::{
    fmt::{self, Write as _},
    fs::{self, File},
    io::Write as _,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};
use zcv_log::create_file;

/// 在初始化完整日志后端之前调用一次，结果独立于运行日志与原生采集。
pub fn prepare_emergency(directory: &Path) -> Result<()> {
    let incident = directory.join("incident");
    fs::create_dir(&incident)
        .with_context(|| format!("创建事故材料目录失败：{}", incident.display()))?;
    let panic_file = create_file(&incident.join("panic.txt"))?;
    let mut instructions = create_file(&incident.join("分享说明.txt"))?;
    instructions.write_all("材料仅保存在本机，不自动上传。\n摘要与运行日志也请先检查再分享。\npanic.txt 包含线程、源码位置与消息分类；堆栈由原生转储取得，动态 panic 消息不保存。\n原生转储 dump.dmp 可能包含文档、密钥和其他内存数据，不宜直接公开到 GitHub。请检查后通过合适的私密渠道提供。\n".as_bytes())?;
    install_panic_hook(panic_file);
    Ok(())
}

// 不在 hook 中捕获和符号化堆栈，以免阻塞原生转储请求。
struct EmergencyText {
    bytes: [u8; 4096],
    len: usize,
}
impl fmt::Write for EmergencyText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut end = text.len().min(self.bytes.len() - self.len);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.bytes[self.len..self.len + end].copy_from_slice(&text.as_bytes()[..end]);
        self.len += end;
        Ok(())
    }
}
fn install_panic_hook(file: File) {
    let entered = AtomicBool::new(false);
    std::panic::set_hook(Box::new(move |info| {
        if entered.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut text = EmergencyText {
            bytes: [0; 4096],
            len: 0,
        };
        let thread = thread::current();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str));
        let kind = match message {
            Some(message) if message.starts_with("called `Result::unwrap()") => {
                "Result::unwrap 失败（错误值已省略）"
            }
            Some(message) if message.starts_with("called `Option::unwrap()") => {
                "Option::unwrap 失败"
            }
            Some(message) if message.starts_with("assertion") => "断言失败（动态内容已省略）",
            Some(message) if message.starts_with("index out of bounds") => "索引越界",
            _ => "panic（动态消息已省略，可能包含文档或凭据）",
        };
        let _ = writeln!(
            text,
            "Rust panic\n线程：{:?} / {}\n位置：{:?}\n消息分类：{kind}",
            thread.id(),
            thread.name().unwrap_or("未命名"),
            info.location()
        );
        let mut output = &file;
        if let Err(error) = output.write_all(&text.bytes[..text.len]) {
            eprintln!("应急 panic 元数据写入失败：{error}");
        }
    }));
}
