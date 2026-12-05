//! 从转储的标准异常流生成可阅读事实，不在崩溃现场解析。
use anyhow::{Result, bail, ensure};
use minidump_common::format::{
    MINIDUMP_DIRECTORY, MINIDUMP_EXCEPTION_STREAM, MINIDUMP_HEADER, MINIDUMP_SIGNATURE,
    MINIDUMP_STREAM_TYPE,
};
use scroll::{Pread as _, ctx::SizeWith as _};
use std::{
    fs::File,
    io::{Read as _, Seek as _, SeekFrom},
    path::Path,
};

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
#[cfg(test)]
#[path = "tests/report_tests.rs"]
mod tests;
