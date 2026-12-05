//! 从转储的标准异常流生成可阅读事实，不在崩溃现场解析。
use anyhow::{Context as _, Result, bail, ensure};
use minidump_common::format::{
    MINIDUMP_DIRECTORY, MINIDUMP_EXCEPTION_STREAM, MINIDUMP_HEADER, MINIDUMP_SIGNATURE,
    MINIDUMP_STREAM_TYPE,
};
use scroll::{Pread as _, ctx::SizeWith as _};
use std::fs;
use std::{
    fs::File,
    io::{Read as _, Seek as _, SeekFrom, Write as _},
    path::Path,
};
use zcv_log::{Session, create_file};

pub(super) fn exception_summary(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut bytes = vec![0; MINIDUMP_HEADER::size_with(&scroll::LE)];
    file.read_exact(&mut bytes)?;
    let header: MINIDUMP_HEADER = bytes.pread_with(0, scroll::LE)?;
    ensure!(header.signature == MINIDUMP_SIGNATURE, "转储签名无效");
    let entry_size = MINIDUMP_DIRECTORY::size_with(&scroll::LE);
    let table_end =
        u64::from(header.stream_directory_rva) + u64::from(header.stream_count) * entry_size as u64;
    ensure!(
        table_end <= file.metadata()?.len(),
        "转储流目录超出文件边界"
    );
    for index in 0..header.stream_count {
        file.seek(SeekFrom::Start(
            u64::from(header.stream_directory_rva) + u64::from(index) * entry_size as u64,
        ))?;
        bytes.resize(entry_size, 0);
        file.read_exact(&mut bytes)?;
        let entry: MINIDUMP_DIRECTORY = bytes.pread_with(0, scroll::LE)?;
        if entry.stream_type != MINIDUMP_STREAM_TYPE::ExceptionStream as u32 {
            continue;
        }
        let size = MINIDUMP_EXCEPTION_STREAM::size_with(&scroll::LE);
        ensure!(entry.location.data_size as usize >= size, "异常流不完整");
        file.seek(SeekFrom::Start(u64::from(entry.location.rva)))?;
        bytes.resize(size, 0);
        file.read_exact(&mut bytes)?;
        let exception: MINIDUMP_EXCEPTION_STREAM = bytes.pread_with(0, scroll::LE)?;
        return Ok(format!(
            "故障线程：{}\n原生异常码：{:#x}\n异常标志：{:#x}\n异常地址：{:#x}（尚未符号化）",
            exception.thread_id,
            exception.exception_record.exception_code,
            exception.exception_record.exception_flags,
            exception.exception_record.exception_address
        ));
    }
    bail!("转储缺少异常流")
}
pub(super) fn publish_report(
    directory: &Path,
    dump: std::result::Result<(), String>,
) -> Result<()> {
    let session: Session = serde_json::from_slice(&fs::read(directory.join("session.json"))?)?;
    let (panic, panic_note) = match fs::read(directory.join("incident/panic.txt")) {
        Ok(bytes) => (
            String::from_utf8(bytes).unwrap_or_else(|error| {
                format!(
                    "panic 记录部分 UTF-8 不完整：\n{}",
                    String::from_utf8_lossy(error.as_bytes())
                )
            }),
            String::new(),
        ),
        Err(error) => (
            String::new(),
            format!("panic 元数据缺失，无法核对是否发生过 Rust panic：{error}"),
        ),
    };
    let dump_bytes =
        fs::metadata(directory.join("incident/dump.dmp")).map_or(0, |metadata| metadata.len());
    let budget_note = match fs::read(directory.join("logging-policy.json"))
        .context("读取会话日志策略失败")
        .and_then(|bytes| {
            serde_json::from_slice::<zcv_log::Policy>(&bytes).context("解析会话日志策略失败")
        }) {
        Ok(policy) if dump_bytes > policy.crash_budget_bytes => {
            "本事故超出崩溃预算，保留最近事故；活跃采集与最近事故可能暂时超额。".to_owned()
        }
        Ok(_) => "崩溃材料采用独立保留预算。".to_owned(),
        Err(error) => format!("会话日志策略不可用，无法核对事故预算：{error:#}"),
    };
    let exception = exception_summary(&directory.join("incident/dump.dmp"))
        .unwrap_or_else(|error| format!("原生异常详情缺失：{error:#}"));
    let stack_note = if dump.is_ok() {
        "堆栈：保存在原生转储中，须使用匹配的发布符号解析。"
    } else {
        "堆栈：未取得完整原生转储，panic 应急文件不包含堆栈。"
    };
    let mut file = create_file(&directory.join("incident/摘要.txt.partial"))?;
    writeln!(
        file,
        "事故：{}-incident\n会话：{}\n版本：{}\n提交：{}\n构建：{}\n系统：{} / {}\n时间（Unix 秒）：{}\n类型：{}\n{exception}\n转储：{}\n{stack_note}\n日志：会话目录下 app-*.log\n{budget_note}\n\n{}",
        session.id,
        session.id,
        session.version,
        session.commit,
        session.build,
        session.os,
        session.arch,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
        if panic.is_empty() {
            "原生致命异常"
        } else {
            "Rust panic（与原生终止为同一事故）"
        },
        match dump {
            Ok(()) => "dump.dmp（原始内存材料，尚未符号化）".into(),
            Err(error) => format!("采集失败，保留部分材料：{error}"),
        },
        format_args!("{panic_note}\n{panic}")
    )?;
    file.sync_all().context("同步事故摘要失败")?;
    drop(file);
    fs::rename(
        directory.join("incident/摘要.txt.partial"),
        directory.join("incident/摘要.txt"),
    )
    .with_context(|| format!("原子发布事故摘要失败：{}", directory.display()))?;
    Ok(())
}

#[cfg(test)]
#[path = "tests/report_tests.rs"]
mod tests;
