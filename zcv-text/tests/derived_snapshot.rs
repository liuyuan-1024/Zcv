//! 基线派生快照：在快照副本上应用编辑，并在版本校验后安装。

use zcv_text::*;

#[path = "support/buffer.rs"]
mod buffer;
#[path = "support/byte_range.rs"]
mod byte_range;
#[path = "support/full_text.rs"]
mod full_text;

use buffer::buffer;
use byte_range::{b, range};
use full_text::buffer_text;

#[test]
fn snapshot_with_edits_derives_installs_and_handles_no_op() {
    // 派生快照不修改主文档，且自带可查询增量版本链。
    let buf = buffer("abc");
    let v0 = buf.version();
    let edited = buf
        .snapshot_with_edits([Edit::replace(range(0, 1), "X")])
        .unwrap();
    assert!(edited.did_edit());
    assert_eq!(
        (edited.base_version(), edited.snapshot().version()),
        (v0, v0.next().unwrap())
    );
    assert_eq!(buffer_text(edited.snapshot()), "Xbc");
    let batch = edited.snapshot().edits_since(v0).unwrap();
    assert_eq!(batch.new_version(), Some(v0.next().unwrap()));
    assert!(!batch.patch().is_empty());
    assert_eq!(
        (buffer_text(&buf), buf.version(), buf.can_undo()),
        ("abc".to_string(), v0, false)
    );

    // fast_forward 通过事务管线安装并进入历史与订阅。
    let mut buf = buffer("abc");
    let (v0, sub) = (buf.version(), buf.subscribe());
    let edited = buf
        .snapshot_with_edits([
            Edit::replace(range(0, 1), "X"),
            Edit::insert(b(3), "!").unwrap(),
        ])
        .unwrap();
    buf.fast_forward(edited).unwrap();
    assert_eq!(
        (buffer_text(&buf), buf.version(), buf.can_undo()),
        ("Xbc!".to_string(), v0.next().unwrap(), true)
    );
    let batch = sub.consume();
    assert_eq!(
        (batch.old_version(), batch.new_version()),
        (Some(v0), Some(buf.version()))
    );
    assert!(!batch.patch().is_empty());

    // 空编辑派生为 no-op 安装。
    let mut buf = buffer("abc");
    let v0 = buf.version();
    let edited = buf.snapshot_with_edits(Vec::<Edit>::new()).unwrap();
    assert!(!edited.did_edit());
    assert_eq!(edited.snapshot().version(), v0);
    buf.fast_forward(edited).unwrap();
    assert_eq!(
        (buf.version(), buffer_text(&buf), buf.can_undo()),
        (v0, "abc".to_string(), false)
    );
}

#[test]
fn fast_forward_rejects_stale_derivation_and_invalid_edits() {
    let mut buf = buffer("abc");
    let v0 = buf.version();
    let edited = buf
        .snapshot_with_edits([Edit::replace(range(0, 1), "X")])
        .unwrap();
    buf.edit(
        [Edit::insert(b(3), "z").unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
    let current = buf.version();
    let err = buf.fast_forward(edited).unwrap_err();
    assert!(matches!(
        err,
        TextError::Transaction(TransactionError::VersionMismatch { expected, actual })
            if expected == current && actual == v0
    ));
    assert_eq!(buffer_text(&buf), "abcz");

    let buf = buffer("abc");
    let v0 = buf.version();
    assert!(matches!(
        buf.snapshot_with_edits([
            Edit::replace(range(0, 2), "X"),
            Edit::replace(range(1, 2), "Y")
        ]),
        Err(TextError::Edit(EditError::OverlappingEdits { .. }))
    ));
    assert!(matches!(
        buf.snapshot_with_edits([Edit::replace(range(1, 9), "X")]),
        Err(TextError::Edit(EditError::RangeOutOfBounds { .. }))
    ));
    assert_eq!(buf.version(), v0);
}
