//! 轻量同步内存 ZIP 读取器，仅支持自动更新所需的校验与 Stored/Deflate 解压。

use anyhow::{Context as _, Result, bail, ensure};

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_DIR_SIGNATURE: u32 = 0x0201_4b50;
#[cfg(any(target_os = "windows", test))]
const LOCAL_HEADER_SIGNATURE: u32 = 0x0403_4b50;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

pub(crate) struct ZipArchive<'a> {
    #[cfg(any(target_os = "windows", test))]
    bytes: &'a [u8],
    #[cfg(not(any(target_os = "windows", test)))]
    _bytes: std::marker::PhantomData<&'a [u8]>,
    entries: Vec<ZipEntry>,
}

pub(crate) struct ZipEntry {
    name: String,
    #[cfg(any(target_os = "windows", test))]
    compression_method: u16,
    #[cfg(any(target_os = "windows", test))]
    crc32: u32,
    #[cfg(any(target_os = "windows", test))]
    compressed_size: u64,
    uncompressed_size: u64,
    #[cfg(any(target_os = "windows", test))]
    local_header_offset: u64,
    unix_permissions: Option<u32>,
}

impl ZipEntry {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn uncompressed_size(&self) -> u64 {
        self.uncompressed_size
    }

    pub(crate) fn unix_permissions(&self) -> Option<u32> {
        self.unix_permissions
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

impl<'a> ZipArchive<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self> {
        let eocd_offset = find_eocd(bytes).context("更新产物不是合法 ZIP（缺少中央目录尾）")?;
        let disk_number = read_u16(bytes, eocd_offset + 4)?;
        let cd_disk = read_u16(bytes, eocd_offset + 6)?;
        ensure!(disk_number == 0 && cd_disk == 0, "不支持分卷 ZIP 压缩包");

        let entry_count = read_u16(bytes, eocd_offset + 10)? as usize;
        let cd_size = read_u32(bytes, eocd_offset + 12)? as usize;
        let cd_offset = read_u32(bytes, eocd_offset + 16)? as usize;
        ensure!(
            entry_count != u16::MAX as usize
                && cd_size != u32::MAX as usize
                && cd_offset != u32::MAX as usize,
            "不支持超过 4 GiB 的 ZIP64 中央目录"
        );
        let cd_end = cd_offset
            .checked_add(cd_size)
            .context("ZIP 中央目录范围溢出")?;
        ensure!(cd_end <= eocd_offset, "ZIP 中央目录超出文件边界");

        let mut entries = Vec::with_capacity(entry_count);
        let mut cursor = cd_offset;
        for _ in 0..entry_count {
            ensure!(
                cursor + 46 <= cd_end && read_u32(bytes, cursor)? == CENTRAL_DIR_SIGNATURE,
                "ZIP 中央目录项签名无效"
            );
            let version_made_by = read_u16(bytes, cursor + 4)?;
            let compression_method = read_u16(bytes, cursor + 10)?;
            #[cfg(any(target_os = "windows", test))]
            let crc32 = read_u32(bytes, cursor + 16)?;
            let compressed_size = read_u32(bytes, cursor + 20)? as u64;
            let uncompressed_size = read_u32(bytes, cursor + 24)? as u64;
            let name_len = read_u16(bytes, cursor + 28)? as usize;
            let extra_len = read_u16(bytes, cursor + 30)? as usize;
            let comment_len = read_u16(bytes, cursor + 32)? as usize;
            let external_attr = read_u32(bytes, cursor + 38)?;
            let local_header_offset = read_u32(bytes, cursor + 42)? as u64;

            let name_start = cursor + 46;
            let name_end = name_start + name_len;
            let extra_end = name_end + extra_len;
            let next = extra_end + comment_len;
            ensure!(next <= cd_end, "ZIP 中央目录项长度越界");

            let name = std::str::from_utf8(&bytes[name_start..name_end])
                .context("更新压缩包包含非 UTF-8 路径")?
                .to_owned();
            ensure!(
                compression_method == METHOD_STORED || compression_method == METHOD_DEFLATE,
                "更新压缩包包含不支持的压缩方式 {compression_method}"
            );

            let (uncompressed_size, _compressed_size, _local_header_offset) = resolve_zip64_extra(
                &bytes[name_end..extra_end],
                uncompressed_size,
                compressed_size,
                local_header_offset,
            )?;

            let unix_permissions = if (version_made_by >> 8) == 3 {
                Some(external_attr >> 16)
            } else {
                None
            };

            entries.push(ZipEntry {
                name,
                #[cfg(any(target_os = "windows", test))]
                compression_method,
                #[cfg(any(target_os = "windows", test))]
                crc32,
                #[cfg(any(target_os = "windows", test))]
                compressed_size: _compressed_size,
                uncompressed_size,
                #[cfg(any(target_os = "windows", test))]
                local_header_offset: _local_header_offset,
                unix_permissions,
            });
            cursor = next;
        }

        Ok(Self {
            #[cfg(any(target_os = "windows", test))]
            bytes,
            #[cfg(not(any(target_os = "windows", test)))]
            _bytes: std::marker::PhantomData,
            entries,
        })
    }

    pub(crate) fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn read_entry(&self, entry: &ZipEntry) -> Result<Vec<u8>> {
        let offset = usize::try_from(entry.local_header_offset).context("ZIP 偏移超出寻址范围")?;
        ensure!(
            offset + 30 <= self.bytes.len()
                && read_u32(self.bytes, offset)? == LOCAL_HEADER_SIGNATURE,
            "ZIP 本地文件头签名无效：{}",
            entry.name
        );
        let name_len = read_u16(self.bytes, offset + 26)? as usize;
        let extra_len = read_u16(self.bytes, offset + 28)? as usize;
        let data_start = offset
            .checked_add(30)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .context("ZIP 本地文件头长度溢出")?;
        let compressed_len = usize::try_from(entry.compressed_size).context("ZIP 条目大小溢出")?;
        let data_end = data_start
            .checked_add(compressed_len)
            .context("ZIP 数据边界溢出")?;
        ensure!(
            data_end <= self.bytes.len(),
            "ZIP 条目数据越界：{}",
            entry.name
        );

        let raw = &self.bytes[data_start..data_end];
        let output = match entry.compression_method {
            METHOD_STORED => raw.to_vec(),
            METHOD_DEFLATE => miniz_oxide::inflate::decompress_to_vec(raw)
                .map_err(|error| anyhow::anyhow!("解压 ZIP 条目 {} 失败：{error}", entry.name))?,
            method => bail!("不支持的 ZIP 压缩方式 {method}"),
        };
        ensure!(
            output.len() as u64 == entry.uncompressed_size,
            "ZIP 条目 {} 解压后大小不匹配",
            entry.name
        );
        ensure!(
            crc32_ieee(&output) == entry.crc32,
            "ZIP 条目 {} CRC-32 校验失败",
            entry.name
        );
        Ok(output)
    }
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 22 {
        return None;
    }
    let min_offset = bytes.len().saturating_sub(22 + u16::MAX as usize);
    let mut offset = bytes.len() - 22;
    loop {
        if read_u32(bytes, offset).ok() == Some(EOCD_SIGNATURE) {
            let comment_len = read_u16(bytes, offset + 20).ok()? as usize;
            if offset + 22 + comment_len == bytes.len() {
                return Some(offset);
            }
        }
        if offset == min_offset {
            return None;
        }
        offset -= 1;
    }
}

fn resolve_zip64_extra(
    extra: &[u8],
    mut uncompressed: u64,
    mut compressed: u64,
    mut offset: u64,
) -> Result<(u64, u64, u64)> {
    let need_uncompressed = uncompressed == u32::MAX as u64;
    let need_compressed = compressed == u32::MAX as u64;
    let need_offset = offset == u32::MAX as u64;
    if !need_uncompressed && !need_compressed && !need_offset {
        return Ok((uncompressed, compressed, offset));
    }

    let mut cursor = 0;
    while cursor + 4 <= extra.len() {
        let header_id = read_u16(extra, cursor)?;
        let size = read_u16(extra, cursor + 2)? as usize;
        let data_start = cursor + 4;
        let data_end = data_start + size;
        ensure!(data_end <= extra.len(), "ZIP 扩展字段长度越界");
        if header_id == 0x0001 {
            let mut pos = data_start;
            if need_uncompressed {
                uncompressed = read_u64(extra, pos)?;
                pos += 8;
            }
            if need_compressed {
                compressed = read_u64(extra, pos)?;
                pos += 8;
            }
            if need_offset {
                offset = read_u64(extra, pos)?;
            }
            return Ok((uncompressed, compressed, offset));
        }
        cursor = data_end;
    }
    bail!("ZIP64 条目缺少扩展字段")
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let slice = bytes
        .get(offset..offset + 2)
        .context("ZIP 数据被截断（u16）")?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .context("ZIP 数据被截断（u32）")?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64> {
    let slice = bytes
        .get(offset..offset + 8)
        .context("ZIP 数据被截断（u64）")?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[cfg(any(target_os = "windows", test))]
fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
