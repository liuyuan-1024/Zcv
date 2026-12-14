//! 文件文本边界：UTF-8/BOM 解码与 Buffer 的加载 / 保存。
//!
//! `zcv-text::Buffer` 在接收文本时统一换行；保存按快照的换行元数据写入。

use std::{
    error::Error,
    fmt::{self, Display, Formatter},
    io::{self, Write},
    path::PathBuf,
    str,
};
use zcv_language::{FileDiskState, FileHandle};

use zcv_text::{
    BufferVersion, ByteOffset, LineEnding, Snapshot, TextError, TextRange, TextRead,
    TransactionError,
};

/// 单次 `read` 系统调用最多吃多少字节。
const READ_BUFFER_SIZE: usize = 64 * 1024;

/// UTF-8 BOM 字节序列。
const UTF8_BOM: &[u8; 3] = b"\xEF\xBB\xBF";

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
        }
    }
}

impl Error for BufferSaveError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Text(error) => Some(error),
            Self::Conflict(_) => None,
        }
    }
}

impl BufferSaveError {
    pub(crate) fn diagnostic(&self) -> FileErrorDiagnostic {
        match self {
            Self::Io(error) => FileErrorDiagnostic::io(error),
            Self::Text(_) => FileErrorDiagnostic::category("文本模型校验失败"),
            Self::Conflict(_) => FileErrorDiagnostic::category("磁盘内容冲突"),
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

/// 流式解码 `reader` 为 UTF-8 文本，剥离 BOM 并拒绝非法 UTF-8；换行格式由 Buffer 识别。
///
/// 不完整 UTF-8 codepoint（最多 3 字节）保留在读缓冲首端，下一轮拼接。
pub(crate) fn decode_to_string<R: io::Read>(mut reader: R) -> Result<String, BufferLoadError> {
    let mut output = String::new();
    let mut buffer = vec![0u8; READ_BUFFER_SIZE];
    let mut fill_idx = 0usize;

    let mut consumed_bytes = 0usize;
    let mut pending_bom_check = true;

    loop {
        let read_count = reader.read(&mut buffer[fill_idx..])?;
        let eof = read_count == 0;
        fill_idx += read_count;

        // BOM 检查（first-time only）——必须在 UTF-8 校验之前。
        // 因为 BOM 本身是合法 UTF-8（U+FEFF），不剥离会让它落进文本首字符。
        if pending_bom_check {
            if fill_idx >= UTF8_BOM.len() {
                if buffer.starts_with(UTF8_BOM) {
                    buffer.copy_within(UTF8_BOM.len()..fill_idx, 0);
                    fill_idx -= UTF8_BOM.len();
                }
                pending_bom_check = false;
            } else if eof {
                pending_bom_check = false;
            } else {
                continue;
            }
        }

        if buffer[..fill_idx].contains(&0) {
            return Err(BufferLoadError::Binary);
        }

        let valid = classify_utf8(&buffer[..fill_idx]);
        if valid.valid_count > 0 {
            // SAFETY: 上一行已通过 `std::str::from_utf8` / `classify_utf8` 校验过这段字节是合法 UTF-8。
            let text = unsafe { str::from_utf8_unchecked(&buffer[..valid.valid_count]) };
            output.push_str(text);
            consumed_bytes += valid.valid_count;
        }

        match valid.tail_kind {
            TailKind::AllValid | TailKind::IncompleteCodepoint => {
                let remaining = fill_idx - valid.valid_count;
                if remaining > 0 {
                    buffer.copy_within(valid.valid_count..fill_idx, 0);
                }
                fill_idx = remaining;
            }
            TailKind::InvalidBytes(bad_len) => {
                return Err(BufferLoadError::InvalidUtf8 {
                    valid_up_to: consumed_bytes,
                    error_len: Some(bad_len),
                });
            }
        }

        if eof {
            if fill_idx > 0 {
                // 最后一段 incomplete codepoint 没有续命机会了。
                return Err(BufferLoadError::InvalidUtf8 {
                    valid_up_to: consumed_bytes,
                    error_len: None,
                });
            }
            break;
        }

        // 缓冲被一个迭代填满且无法消费——按 ropey 同样的逻辑视为非法（codepoint 不会到 64 KiB）。
        if fill_idx == READ_BUFFER_SIZE {
            return Err(BufferLoadError::InvalidUtf8 {
                valid_up_to: consumed_bytes,
                error_len: None,
            });
        }
    }

    Ok(output)
}

/// 按快照的换行格式写入 `writer`，先校验调用方持有的版本仍然新鲜。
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

    let range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).map_err(TextError::from)?;
    let chunks = snapshot.chunks(range)?;
    for chunk in chunks {
        match snapshot.line_ending() {
            LineEnding::Lf => writer.write_all(chunk.as_bytes())?,
            LineEnding::Crlf => {
                for part in chunk.split_inclusive('\n') {
                    if let Some(content) = part.strip_suffix('\n') {
                        writer.write_all(content.as_bytes())?;
                        writer.write_all(b"\r\n")?;
                    } else {
                        writer.write_all(part.as_bytes())?;
                    }
                }
            }
        }
    }
    writer.flush()?;
    Ok(())
}

struct ValidPrefix {
    valid_count: usize,
    tail_kind: TailKind,
}

enum TailKind {
    AllValid,
    /// 尾部是合法 UTF-8 多字节序列的开头（≤3 字节），等待下一 chunk 续命。
    IncompleteCodepoint,
    /// 尾部存在 `n` 字节不可恢复非法序列。
    InvalidBytes(usize),
}

#[cfg(test)]
#[path = "tests/text_file_tests.rs"]
mod tests;

fn classify_utf8(bytes: &[u8]) -> ValidPrefix {
    match str::from_utf8(bytes) {
        Ok(_) => ValidPrefix {
            valid_count: bytes.len(),
            tail_kind: TailKind::AllValid,
        },
        Err(error) => {
            let valid_count = error.valid_up_to();
            let tail_kind = match error.error_len() {
                None => TailKind::IncompleteCodepoint,
                Some(length) => TailKind::InvalidBytes(length),
            };
            ValidPrefix {
                valid_count,
                tail_kind,
            }
        }
    }
}

/// 本地文件元数据只在文件边界读取；缺失与读取失败具有不同语义。
pub(crate) fn local_file_handle(path: PathBuf) -> io::Result<FileHandle> {
    let state = match std::fs::metadata(&path) {
        Ok(metadata) => FileDiskState::Present {
            modified: metadata.modified().ok(),
            size: metadata.len(),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => FileDiskState::Deleted,
        Err(error) => return Err(error),
    };
    Ok(FileHandle::new(path, state))
}
