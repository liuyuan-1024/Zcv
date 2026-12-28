//! 文件文本边界：文件 IO 与 Buffer 的加载 / 保存。
//!
//! 编码算法与元数据归属 `zcv-text::TextEncoding`；本模块只负责文件读写、版本校验与错误分类。

use std::{
    error::Error,
    fmt::{self, Display, Formatter},
    io::{self, Write},
    path::PathBuf,
};

use zcv_language::{FileDiskState, FileHandle};
use zcv_text::{
    BufferVersion, ByteOffset, DecodeError, LineEnding, Snapshot, TextEncoding, TextError,
    TextRange, TextRead, TransactionError,
};

/// 文件内容不能进入文本管线的原因；工作区与 Git 修订共享同一解码边界。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsupportedTextReason {
    Binary,
    InvalidUtf8 {
        valid_up_to: usize,
        error_len: Option<usize>,
    },
}

impl Display for UnsupportedTextReason {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Binary => write!(f, "内容为二进制"),
            Self::InvalidUtf8 {
                valid_up_to,
                error_len,
            } => write!(
                f,
                "内容不是合法 UTF-8（字节位置 {valid_up_to}，错误长度 {error_len:?}）"
            ),
        }
    }
}

/// 文件加载失败的统一错误类型。
#[derive(Debug)]
pub enum BufferLoadError {
    Io(io::Error),
    Binary,
    InvalidUtf8 {
        valid_up_to: usize,
        error_len: Option<usize>,
    },
    Text(TextError),
}

impl From<io::Error> for BufferLoadError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<TextError> for BufferLoadError {
    fn from(value: TextError) -> Self {
        Self::Text(value)
    }
}

impl From<DecodeError> for BufferLoadError {
    fn from(value: DecodeError) -> Self {
        match value {
            DecodeError::Binary => Self::Binary,
            DecodeError::InvalidUtf8 {
                valid_up_to,
                error_len,
            } => Self::InvalidUtf8 {
                valid_up_to,
                error_len,
            },
        }
    }
}

impl Display for BufferLoadError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "文件加载 IO 失败：{error}"),
            Self::Binary => write!(f, "二进制文件不能作为文本打开"),
            Self::InvalidUtf8 {
                valid_up_to,
                error_len,
            } => write!(
                f,
                "文件不是合法 UTF-8：valid_up_to {valid_up_to}，error_len {error_len:?}"
            ),
            Self::Text(error) => write!(f, "文件解码失败：{error}"),
        }
    }
}

impl Error for BufferLoadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Text(error) => Some(error),
            Self::Binary | Self::InvalidUtf8 { .. } => None,
        }
    }
}

impl BufferLoadError {
    pub(crate) fn diagnostic(&self) -> FileErrorDiagnostic {
        match self {
            Self::Io(error) => FileErrorDiagnostic::io(error),
            Self::Binary => FileErrorDiagnostic::category("二进制文件"),
            Self::InvalidUtf8 { .. } => FileErrorDiagnostic::category("非法 UTF-8"),
            Self::Text(_) => FileErrorDiagnostic::category("文本模型校验失败"),
        }
    }

    pub fn unsupported_reason(&self) -> Option<UnsupportedTextReason> {
        match self {
            Self::Binary => Some(UnsupportedTextReason::Binary),
            Self::InvalidUtf8 {
                valid_up_to,
                error_len,
            } => Some(UnsupportedTextReason::InvalidUtf8 {
                valid_up_to: *valid_up_to,
                error_len: *error_len,
            }),
            Self::Io(_) | Self::Text(_) => None,
        }
    }
}

/// 文件保存失败的统一错误类型。
#[derive(Debug)]
pub enum BufferSaveError {
    Io(io::Error),
    Text(TextError),
    Conflict(PathBuf),
    UnencodableCharacter {
        encoding: TextEncoding,
        character: char,
    },
}

impl From<io::Error> for BufferSaveError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<TextError> for BufferSaveError {
    fn from(value: TextError) -> Self {
        Self::Text(value)
    }
}

impl Display for BufferSaveError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "文件保存 IO 失败：{error}"),
            Self::Text(error) => write!(f, "文件保存校验失败：{error}"),
            Self::Conflict(path) => write!(f, "文件在磁盘上已改动：{}", path.display()),
            Self::UnencodableCharacter {
                encoding,
                character,
            } => write!(
                f,
                "内容包含无法使用 {} 编码保存的字符 '{}'（U+{:04X}）",
                encoding.label(),
                character,
                u32::from(*character)
            ),
        }
    }
}

impl Error for BufferSaveError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Text(error) => Some(error),
            Self::Conflict(_) | Self::UnencodableCharacter { .. } => None,
        }
    }
}

impl BufferSaveError {
    pub(crate) fn diagnostic(&self) -> FileErrorDiagnostic {
        match self {
            Self::Io(error) => FileErrorDiagnostic::io(error),
            Self::Text(_) => FileErrorDiagnostic::category("文本模型校验失败"),
            Self::Conflict(_) => FileErrorDiagnostic::category("磁盘内容冲突"),
            Self::UnencodableCharacter { .. } => FileErrorDiagnostic::category("编码不兼容"),
        }
    }
}

/// 只格式化文件边界已分类的事实，不读取错误消息、路径或动态载荷。
pub(crate) struct FileErrorDiagnostic {
    category: &'static str,
    io_kind: Option<io::ErrorKind>,
    os_code: Option<i32>,
}

impl FileErrorDiagnostic {
    fn category(category: &'static str) -> Self {
        Self {
            category,
            io_kind: None,
            os_code: None,
        }
    }

    fn io(error: &io::Error) -> Self {
        Self {
            category: "文件 IO",
            io_kind: Some(error.kind()),
            os_code: error.raw_os_error(),
        }
    }
}

impl Display for FileErrorDiagnostic {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "category={} io_kind={:?} os_code={:?}",
            self.category, self.io_kind, self.os_code
        )
    }
}

/// 读取并自动探测编码解码 `reader`，返回文本与探测出的编码。
pub(crate) fn decode_to_text<R: io::Read>(
    mut reader: R,
) -> Result<(String, TextEncoding), BufferLoadError> {
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    Ok(TextEncoding::detect_and_decode(&bytes)?)
}

/// 解码 `reader` 为文本（仅返回正文，供不需要保留编码元数据的消费方使用）。
pub(crate) fn decode_to_string<R: io::Read>(reader: R) -> Result<String, BufferLoadError> {
    decode_to_text(reader).map(|(text, _)| text)
}

/// 按用户显式指定的编码重新解码 `reader`（用于「通过编码重新打开」）。
pub(crate) fn decode_with_encoding<R: io::Read>(
    mut reader: R,
    encoding: TextEncoding,
) -> Result<String, BufferLoadError> {
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    Ok(encoding.decode(&bytes))
}

/// 按快照的编码与换行格式写入 `writer`，先校验版本与无损可编码性，避免写盘中途失败损毁原文件。
///
/// 只消费只读快照；宿主完成真实写盘后由文档实体标记保存点。
pub(crate) fn write_buffer_to<W: Write>(
    snapshot: &Snapshot,
    expected_version: BufferVersion,
    writer: &mut W,
) -> Result<(), BufferSaveError> {
    if expected_version != snapshot.version() {
        return Err(BufferSaveError::Text(TextError::Transaction(
            TransactionError::VersionMismatch {
                expected: snapshot.version(),
                actual: expected_version,
            },
        )));
    }

    let encoding = snapshot.encoding();
    let range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).map_err(TextError::from)?;
    encoding
        .validate_encodable(snapshot.chunks(range)?)
        .map_err(|character| BufferSaveError::UnencodableCharacter {
            encoding,
            character,
        })?;

    let bom = encoding.bom();
    if !bom.is_empty() {
        writer.write_all(bom)?;
    }

    let mut encoded = Vec::new();
    let mut write_slice = |slice: &str| -> Result<(), BufferSaveError> {
        encoded.clear();
        encoding
            .encode_into(slice, &mut encoded)
            .map_err(|character| BufferSaveError::UnencodableCharacter {
                encoding,
                character,
            })?;
        writer.write_all(&encoded)?;
        Ok(())
    };

    for chunk in snapshot.chunks(range)? {
        match snapshot.line_ending() {
            LineEnding::Lf => write_slice(chunk)?,
            LineEnding::Crlf => {
                for part in chunk.split_inclusive('\n') {
                    if let Some(content) = part.strip_suffix('\n') {
                        write_slice(content)?;
                        write_slice("\r\n")?;
                    } else {
                        write_slice(part)?;
                    }
                }
            }
        }
    }
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
#[path = "tests/text_file_tests.rs"]
mod tests;

/// 本地文件元数据只在文件边界读取；缺失与读取失败具有不同语义。
pub(crate) fn local_file_handle(path: PathBuf) -> io::Result<FileHandle> {
    let state = match std::fs::metadata(&path) {
        Ok(metadata) => FileDiskState::Present {
            modified: metadata.modified().ok(),
            size: metadata.len(),
        },
        Err(error) if crate::project_store::is_missing_io_error(&error) => FileDiskState::Deleted,
        Err(error) => return Err(error),
    };
    Ok(FileHandle::new(path, state))
}
