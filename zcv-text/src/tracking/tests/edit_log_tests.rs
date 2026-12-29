use super::*;
use crate::{ByteOffset, Edit};

fn v(n: u64) -> BufferVersion {
    BufferVersion::new(n)
}

fn append(log: &EditLog, old: u64, replacement: &str, undo: Option<&str>) -> EditLog {
    let forward =
        EditList::new(vec![Edit::insert(ByteOffset::ZERO, replacement).unwrap()]).unwrap();
    let undo =
        undo.map(|t| EditList::new(vec![Edit::insert(ByteOffset::ZERO, t).unwrap()]).unwrap());
    log.appended(v(old), v(old + 1), forward, undo)
}

#[test]
fn old_log_remains_readable_after_append_count_and_byte_budget_trimming() {
    let first = append(&EditLog::default(), 0, "a", None);
    let second = append(&first, 1, "b", Some("old"));
    let third = append(&second, 2, "ccc", None);

    // 旧副本可读，按条数裁剪保留前缀之后的版本。
    let trimmed = third.truncated(2, 0);
    assert!(second.batch_since(v(0), v(2)).is_ok());
    assert!(matches!(
        second.batch_since(v(0), v(3)),
        Err(TextError::VersionEvicted { .. })
    ));
    assert_eq!(trimmed.earliest_version(), Some(v(1)));
    assert!(trimmed.batch_since(v(1), v(3)).is_ok());
    assert!(matches!(
        trimmed.batch_since(v(0), v(3)),
        Err(TextError::VersionEvicted { .. })
    ));

    // 字节预算计入 forward + undo，且至少保留最新条目。
    assert_eq!(third.truncated(10, 7).earliest_version(), Some(v(1)));
    let latest_only = third.truncated(10, 1);
    assert_eq!(latest_only.earliest_version(), Some(v(2)));
    assert!(latest_only.batch_since(v(2), v(3)).is_ok());
    assert_eq!(third.truncated(0, 0).earliest_version(), None);
    assert_eq!(first.earliest_version(), Some(v(0)));
}

#[test]
fn long_history_trims_prefix_and_replays_in_both_directions() {
    let mut log = EditLog::default();
    for version in 0..130 {
        log = append(&log, version, "x", Some("u"));
    }
    let old = log.clone();
    let trimmed = log.truncated(64, 0);

    assert_eq!(trimmed.earliest_version(), Some(v(66)));
    assert!(trimmed.batch_since(v(66), v(130)).is_ok());
    assert!(old.batch_since(v(0), v(130)).is_ok());

    let undo = trimmed.undo_batches(v(66), v(130)).unwrap();
    let redo = trimmed.redo_batches(v(66), v(130)).unwrap();
    assert_eq!(undo.len(), 64);
    assert_eq!(
        (undo.first().unwrap().0, undo.last().unwrap().0),
        (v(129), v(66))
    );
    assert_eq!(
        (redo.first().unwrap().0, redo.last().unwrap().0),
        (v(66), v(129))
    );
}
