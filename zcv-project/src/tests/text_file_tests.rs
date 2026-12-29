use std::io::Cursor;

use zcv_text::{
    Buffer, BufferConfig, ByteOffset, Edit, TextError, TransactionError, TransactionMetadata,
};

use super::*;

fn decode(bytes: &[u8]) -> Result<String, BufferLoadError> {
    decode_to_string(Cursor::new(bytes.to_vec()))
}

#[test]
fn decode_handles_bom_boundaries_explicit_encoding_and_rejects_invalid() {
    assert_eq!(
        decode(&[0xEF, 0xBB, 0xBF, b'h', b'i', b'\r', b'\n']).unwrap(),
        "hi\r\n"
    );

    let prefix_len = 64 * 1024 - 1;
    let mut bytes = vec![b'a'; prefix_len];
    bytes.extend_from_slice(b"\r\nb\rc");
    assert_eq!(
        decode(&bytes).unwrap(),
        format!("{}\r\nb\rc", "a".repeat(prefix_len))
    );

    assert!(matches!(
        decode(&[b'a', b'b', b'c', 0xFF, b'd']).unwrap_err(),
        BufferLoadError::InvalidUtf8 {
            valid_up_to: 3,
            error_len: Some(1)
        }
    ));
    assert!(matches!(
        decode(b"text\0more text").unwrap_err(),
        BufferLoadError::Binary
    ));

    let mut gbk_bytes = Vec::new();
    TextEncoding::Gb18030
        .encode_into("中文测试", &mut gbk_bytes)
        .unwrap();
    assert_eq!(
        decode_with_encoding(Cursor::new(gbk_bytes), TextEncoding::Gb18030).unwrap(),
        "中文测试"
    );
}

#[test]
fn file_diagnostics_keep_failure_categories_without_private_payloads() {
    let io_diag = BufferLoadError::Io(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "敏感文档路径与凭据",
    ))
    .diagnostic()
    .to_string();
    assert!(io_diag.contains("PermissionDenied") && !io_diag.contains("敏感"));

    let conflict_diag = BufferSaveError::Conflict("敏感文档路径".into())
        .diagnostic()
        .to_string();
    assert!(conflict_diag.contains("磁盘内容冲突") && !conflict_diag.contains("敏感"));

    let os_diag = BufferLoadError::Io(std::io::Error::from_raw_os_error(5))
        .diagnostic()
        .to_string();
    assert!(os_diag.contains("os_code=Some(5)"));
}

#[test]
fn write_rejects_stale_version_and_unencodable_characters() {
    let mut buffer = Buffer::from_text("a\nb".to_string(), BufferConfig::default()).unwrap();
    let stale = buffer.version();
    buffer
        .edit(
            [Edit::insert(ByteOffset::new(3), "\r\nc").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    let mut output = Vec::new();
    assert!(matches!(
        write_buffer_to(&buffer.snapshot(), stale, &mut output).unwrap_err(),
        BufferSaveError::Text(TextError::Transaction(
            TransactionError::VersionMismatch { .. }
        ))
    ));
    assert!(output.is_empty());

    let latin = Buffer::from_text_with_encoding(
        "hello 中文".to_string(),
        TextEncoding::Windows1252,
        BufferConfig::default(),
    )
    .unwrap();
    let snap = latin.snapshot();
    assert!(matches!(
        write_buffer_to(&snap, snap.version(), &mut output).unwrap_err(),
        BufferSaveError::UnencodableCharacter {
            encoding: TextEncoding::Windows1252,
            character: '中'
        }
    ));
    assert!(output.is_empty());
}

#[test]
fn write_preserves_line_endings_across_chunks_and_roundtrips_encodings() {
    // 混合换行在内部归一为 LF，按检测到的行尾写出。
    let mixed = Buffer::from_text("a\nb\rc\r\nd".to_string(), BufferConfig::default()).unwrap();
    let snap = mixed.snapshot();
    let mut output = Vec::new();
    write_buffer_to(&snap, mixed.version(), &mut output).unwrap();
    assert_eq!(String::from_utf8(output).unwrap(), "a\nb\nc\nd");

    // 跨 rope chunk 的大体积 CRLF 写出无损。
    let text = format!("{}\r\n尾行\r\n", "中\r\n".repeat(40_000));
    let crlf = Buffer::from_text(text.clone(), BufferConfig::default()).unwrap();
    let snap = crlf.snapshot();
    assert_eq!(snap.line_ending(), LineEnding::Crlf);
    let mut output = Vec::new();
    write_buffer_to(&snap, snap.version(), &mut output).unwrap();
    assert_eq!(output, text.as_bytes());

    for encoding in [
        TextEncoding::Utf8,
        TextEncoding::Utf8Bom,
        TextEncoding::Utf16Le,
        TextEncoding::Utf16Be,
        TextEncoding::Gb18030,
    ] {
        let buf = Buffer::from_text_with_encoding(
            "你好，世界\r\n第二行\r\n".to_string(),
            encoding,
            BufferConfig::default(),
        )
        .unwrap();
        let snap = buf.snapshot();
        let mut output = Vec::new();
        write_buffer_to(&snap, snap.version(), &mut output).unwrap();
        assert!(output.starts_with(encoding.bom()));
        let (decoded, detected) = decode_to_text(Cursor::new(output)).unwrap();
        assert_eq!(
            (detected, decoded.as_str()),
            (encoding, "你好，世界\r\n第二行\r\n")
        );
    }
}
