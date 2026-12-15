//! Buffer 内部统一使用 UTF-8；编码元数据与纯内存编解码算法均内聚于本模块。

use std::str;

use encoding_rs::{EncoderResult, Encoding};

const UTF8_BOM: &[u8; 3] = b"\xEF\xBB\xBF";
const UTF16_LE_BOM: &[u8; 2] = b"\xFF\xFE";
const UTF16_BE_BOM: &[u8; 2] = b"\xFE\xFF";

/// 字节序列无法自动解码为受支持文本的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Binary,
    InvalidUtf8 {
        valid_up_to: usize,
        error_len: Option<usize>,
    },
}

/// 文档落盘与重开时使用的文本编码；不改变内存文本的 UTF-8 坐标。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gb18030,
    Big5,
    ShiftJis,
    EucKr,
    Windows1252,
    Iso88591,
}

impl TextEncoding {
    /// 支持在编码选择器中浏览和切换的全部编码，按常用程度排序。
    pub const ALL: &'static [Self] = &[
        Self::Utf8,
        Self::Utf8Bom,
        Self::Gb18030,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Big5,
        Self::ShiftJis,
        Self::EucKr,
        Self::Windows1252,
        Self::Iso88591,
    ];

    /// 状态栏与列表展示名称。
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Gb18030 => "GB18030",
            Self::Big5 => "Big5",
            Self::ShiftJis => "Shift_JIS",
            Self::EucKr => "EUC-KR",
            Self::Windows1252 => "Windows-1252",
            Self::Iso88591 => "ISO-8859-1",
        }
    }

    /// 供选择器搜索匹配的补充关键字（如常见别名和中文说明）。
    pub fn search_aliases(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8 unicode",
            Self::Utf8Bom => "utf8 bom with bom",
            Self::Utf16Le => "utf16le unicode",
            Self::Utf16Be => "utf16be unicode",
            Self::Gb18030 => "gbk gb2312 简体中文",
            Self::Big5 => "繁体中文 繁體",
            Self::ShiftJis => "sjis 日文",
            Self::EucKr => "韩文",
            Self::Windows1252 => "cp1252 ansi latin1 西欧",
            Self::Iso88591 => "latin1 西欧",
        }
    }

    /// 写入磁盘前需要前置的 BOM 字节序列。
    pub fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => UTF8_BOM,
            Self::Utf16Le => UTF16_LE_BOM,
            Self::Utf16Be => UTF16_BE_BOM,
            Self::Utf8
            | Self::Gb18030
            | Self::Big5
            | Self::ShiftJis
            | Self::EucKr
            | Self::Windows1252
            | Self::Iso88591 => b"",
        }
    }

    /// 自动识别 BOM、UTF-8 与无损 GB18030，返回解码后的文本与探测出的编码。
    pub fn detect_and_decode(bytes: &[u8]) -> Result<(String, Self), DecodeError> {
        if let Some(body) = bytes.strip_prefix(UTF8_BOM) {
            if body.contains(&0) {
                return Err(DecodeError::Binary);
            }
            return match str::from_utf8(body) {
                Ok(text) => Ok((text.to_owned(), Self::Utf8Bom)),
                Err(error) => Err(DecodeError::InvalidUtf8 {
                    valid_up_to: error.valid_up_to(),
                    error_len: error.error_len(),
                }),
            };
        }

        if let Some(body) = bytes.strip_prefix(UTF16_LE_BOM) {
            let text = decode_utf16_strict(body, false)?;
            return Ok((text, Self::Utf16Le));
        }

        if let Some(body) = bytes.strip_prefix(UTF16_BE_BOM) {
            let text = decode_utf16_strict(body, true)?;
            return Ok((text, Self::Utf16Be));
        }

        if bytes.contains(&0) {
            return Err(DecodeError::Binary);
        }

        match str::from_utf8(bytes) {
            Ok(text) => Ok((text.to_owned(), Self::Utf8)),
            Err(error) => {
                if let Some(decoded) =
                    encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes)
                    && !decoded.contains('\0')
                {
                    return Ok((decoded.into_owned(), Self::Gb18030));
                }
                Err(DecodeError::InvalidUtf8 {
                    valid_up_to: error.valid_up_to(),
                    error_len: error.error_len(),
                })
            }
        }
    }

    /// 按显式指定的编码解码原始字节（用于「通过编码重新打开」）。
    pub fn decode(self, bytes: &[u8]) -> String {
        let body = bytes.strip_prefix(self.bom()).unwrap_or(bytes);
        match self {
            Self::Iso88591 => body.iter().map(|&byte| char::from(byte)).collect(),
            _ => self
                .encoding_rs()
                .decode_without_bom_handling(body)
                .0
                .into_owned(),
        }
    }

    /// 校验一组 UTF-8 片段能否无损编码为当前编码；不可编码时返回首个不兼容字符。
    pub fn validate_encodable<'a>(
        self,
        chunks: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), char> {
        match self {
            Self::Utf8 | Self::Utf8Bom | Self::Utf16Le | Self::Utf16Be => Ok(()),
            Self::Iso88591 => {
                for chunk in chunks {
                    if let Some(ch) = chunk.chars().find(|&ch| u32::from(ch) > 0xFF) {
                        return Err(ch);
                    }
                }
                Ok(())
            }
            _ => {
                let mut encoder = self.encoding_rs().new_encoder();
                let mut scratch = [0u8; 4096];
                for chunk in chunks {
                    let mut rest = chunk;
                    while !rest.is_empty() {
                        let (result, read, _) =
                            encoder.encode_from_utf8_without_replacement(rest, &mut scratch, false);
                        match result {
                            EncoderResult::InputEmpty => break,
                            EncoderResult::OutputFull => rest = &rest[read..],
                            EncoderResult::Unmappable(ch) => return Err(ch),
                        }
                    }
                }
                loop {
                    let (result, _, _) =
                        encoder.encode_from_utf8_without_replacement("", &mut scratch, true);
                    match result {
                        EncoderResult::InputEmpty => return Ok(()),
                        EncoderResult::OutputFull => continue,
                        EncoderResult::Unmappable(ch) => return Err(ch),
                    }
                }
            }
        }
    }

    /// 将 UTF-8 文本片段无损编码并追加到 `out`；不含 BOM。
    pub fn encode_into(self, slice: &str, out: &mut Vec<u8>) -> Result<(), char> {
        if slice.is_empty() {
            return Ok(());
        }
        match self {
            Self::Utf8 | Self::Utf8Bom => {
                out.extend_from_slice(slice.as_bytes());
                Ok(())
            }
            Self::Utf16Le | Self::Utf16Be => {
                let big_endian = self == Self::Utf16Be;
                let mut units = [0u16; 2];
                for ch in slice.chars() {
                    for unit in ch.encode_utf16(&mut units) {
                        let bytes = if big_endian {
                            unit.to_be_bytes()
                        } else {
                            unit.to_le_bytes()
                        };
                        out.extend_from_slice(&bytes);
                    }
                }
                Ok(())
            }
            Self::Iso88591 => {
                for ch in slice.chars() {
                    let byte = u8::try_from(u32::from(ch)).map_err(|_| ch)?;
                    out.push(byte);
                }
                Ok(())
            }
            _ => {
                let mut encoder = self.encoding_rs().new_encoder();
                let mut scratch = [0u8; 4096];
                let mut rest = slice;
                while !rest.is_empty() {
                    let (result, read, written) =
                        encoder.encode_from_utf8_without_replacement(rest, &mut scratch, false);
                    out.extend_from_slice(&scratch[..written]);
                    match result {
                        EncoderResult::InputEmpty => break,
                        EncoderResult::OutputFull => rest = &rest[read..],
                        EncoderResult::Unmappable(ch) => return Err(ch),
                    }
                }
                loop {
                    let (result, _, written) =
                        encoder.encode_from_utf8_without_replacement("", &mut scratch, true);
                    out.extend_from_slice(&scratch[..written]);
                    match result {
                        EncoderResult::InputEmpty => return Ok(()),
                        EncoderResult::OutputFull => continue,
                        EncoderResult::Unmappable(ch) => return Err(ch),
                    }
                }
            }
        }
    }

    fn encoding_rs(self) -> &'static Encoding {
        match self {
            Self::Utf8 | Self::Utf8Bom => encoding_rs::UTF_8,
            Self::Utf16Le => encoding_rs::UTF_16LE,
            Self::Utf16Be => encoding_rs::UTF_16BE,
            Self::Gb18030 => encoding_rs::GB18030,
            Self::Big5 => encoding_rs::BIG5,
            Self::ShiftJis => encoding_rs::SHIFT_JIS,
            Self::EucKr => encoding_rs::EUC_KR,
            Self::Windows1252 | Self::Iso88591 => encoding_rs::WINDOWS_1252,
        }
    }
}

fn decode_utf16_strict(bytes: &[u8], big_endian: bool) -> Result<String, DecodeError> {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(DecodeError::Binary);
    }
    let units = pairs.iter().map(|&pair| {
        if big_endian {
            u16::from_be_bytes(pair)
        } else {
            u16::from_le_bytes(pair)
        }
    });
    let mut text = String::with_capacity(bytes.len() / 2);
    for decoded in char::decode_utf16(units) {
        let ch = decoded.map_err(|_| DecodeError::Binary)?;
        if ch == '\0' {
            return Err(DecodeError::Binary);
        }
        text.push(ch);
    }
    Ok(text)
}
