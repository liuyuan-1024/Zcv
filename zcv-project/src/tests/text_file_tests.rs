use std::io::Cursor;

use zcv_text::{
    Buffer, BufferConfig, ByteOffset, Edit, TextError, TransactionError, TransactionMetadata,
};

use super::*;

fn decode(bytes: &[u8]) -> Result<String, BufferLoadError> {
    decode_to_string(Cursor::new(bytes.to_vec()))
}

#[test]
fn bom_is_stripped() {
    let bytes = [0xEF, 0xBB, 0xBF, b'h', b'e', b'l', b'l', b'o', b'\r', b'\n'];
    assert_eq!(decode(&bytes).unwrap(), "hello\r\n");
}

#[test]
fn decoding_preserves_line_endings_across_read_boundaries() {
    let prefix_len = 64 * 1024 - 1;
    let mut bytes = vec![b'a'; prefix_len];
    bytes.extend_from_slice(b"\r\nb\rc");

    let decoded = decode(&bytes).expect("文本应可解码");
    assert_eq!(decoded, format!("{}\r\nb\rc", "a".repeat(prefix_len)));
}

#[test]
fn invalid_utf8_is_rejected() {
    let bytes = [b'a', b'b', b'c', 0xFF, b'd', b'e', b'f'];
    let error = decode(&bytes).unwrap_err();
    assert!(matches!(
        error,
        BufferLoadError::InvalidUtf8 {
            valid_up_to: 3,
            error_len: Some(1)
        }
    ));
}

#[test]
fn binary_content_is_rejected_even_when_utf8_is_valid() {
    let error = decode(b"text\0more text").unwrap_err();
    assert!(matches!(error, BufferLoadError::Binary));
}

#[test]
fn file_diagnostics_keep_failure_categories_without_private_payloads() {
    let error = BufferLoadError::Io(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "敏感文档路径与凭据",
    ));
    let diagnostic = error.diagnostic().to_string();
    assert!(diagnostic.contains("PermissionDenied"));
    assert!(!diagnostic.contains("敏感"));
    let error = BufferSaveError::Conflict("敏感文档路径".into());
    let diagnostic = error.diagnostic().to_string();
    assert!(diagnostic.contains("磁盘内容冲突"));
    assert!(!diagnostic.contains("敏感"));
    let error = BufferLoadError::Io(std::io::Error::from_raw_os_error(5));
    assert!(error.diagnostic().to_string().contains("os_code=Some(5)"));
}

#[test]
fn write_rejects_stale_version() {
    let mut buffer = Buffer::from_text("a\nb".to_string(), BufferConfig::default()).unwrap();
    let stale = buffer.version();
    buffer
        .edit(
            [Edit::insert(ByteOffset::new(3), "\r\nc").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();

    let mut output = Vec::new();
    let error = write_buffer_to(&buffer.snapshot(), stale, &mut output).unwrap_err();
    assert!(matches!(
        error,
        BufferSaveError::Text(TextError::Transaction(
            TransactionError::VersionMismatch { .. }
        ))
    ));
    assert!(output.is_empty());
}

#[test]
fn write_uses_the_detected_line_ending_with_normalized_internal_text() {
    let buffer = Buffer::from_text("a\nb\rc\r\nd".to_string(), BufferConfig::default()).unwrap();
    let snapshot = buffer.snapshot();
    let expected = snapshot
        .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
        .unwrap()
        .as_str()
        .to_owned();
    assert_eq!(expected, "a\nb\nc\nd");

    let mut output = Vec::new();
    write_buffer_to(&snapshot, buffer.version(), &mut output).unwrap();
    assert_eq!(String::from_utf8(output).unwrap(), expected);
}

#[test]
fn crlf_writer_converts_newlines_across_rope_chunks_without_changing_utf8() {
    let text = format!("{}\r\n尾行\r\n", "中\r\n".repeat(40_000));
    let buffer = Buffer::from_text(text.clone(), BufferConfig::default()).unwrap();
    let snapshot = buffer.snapshot();
    assert_eq!(snapshot.line_ending(), LineEnding::Crlf);
    let mut output = Vec::new();
    write_buffer_to(&snapshot, snapshot.version(), &mut output).unwrap();
    assert_eq!(output, text.as_bytes());
}

#[test]
fn encoding_roundtrip_supports_utf8_bom_utf16_and_gb18030() {
    for encoding in [
        TextEncoding::Utf8,
        TextEncoding::Utf8Bom,
        TextEncoding::Utf16Le,
        TextEncoding::Utf16Be,
        TextEncoding::Gb18030,
    ] {
        let buffer = Buffer::from_text_with_encoding(
            "你好，世界\r\n第二行\r\n".to_string(),
            encoding,
            BufferConfig::default(),
        )
        .unwrap();
        let snapshot = buffer.snapshot();
        let mut output = Vec::new();
        write_buffer_to(&snapshot, snapshot.version(), &mut output).unwrap();
        assert!(output.starts_with(encoding.bom()));
        let (decoded, detected) = decode_to_text(Cursor::new(output)).unwrap();
        assert_eq!(detected, encoding);
        assert_eq!(decoded, "你好，世界\r\n第二行\r\n");
    }
}

#[test]
fn write_rejects_unencodable_characters_without_writing_partial_output() {
    let buffer = Buffer::from_text_with_encoding(
        "hello 中文".to_string(),
        TextEncoding::Windows1252,
        BufferConfig::default(),
    )
    .unwrap();
    let snapshot = buffer.snapshot();
    let mut output = Vec::new();
    let error = write_buffer_to(&snapshot, snapshot.version(), &mut output).unwrap_err();
    assert!(matches!(
        error,
        BufferSaveError::UnencodableCharacter {
            encoding: TextEncoding::Windows1252,
            character: '中'
        }
    ));
    assert!(output.is_empty(), "不可无损编码时不得写出半截数据");
}

#[test]
fn decode_with_explicit_encoding_reinterprets_bytes() {
    let mut gbk_bytes = Vec::new();
    TextEncoding::Gb18030
        .encode_into("中文测试", &mut gbk_bytes)
        .unwrap();
    let decoded = decode_with_encoding(Cursor::new(gbk_bytes), TextEncoding::Gb18030)
        .expect("显式按 GB18030 解码应成功");
    assert_eq!(decoded, "中文测试");
}
