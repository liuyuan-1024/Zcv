use gpui::px;

use super::*;
use crate::dock::SerializedDockState;

#[test]
fn current_layout_round_trip_and_newer_version_guard() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layout.json");
    let layout = WorkspaceLayout {
        version: LAYOUT_VERSION,
        docks: DockStructure {
            left: SerializedDockState {
                visible: true,
                active_panel: Some("project-tree".into()),
                size: Some(f32::from(px(320.0))),
            },
            ..DockStructure::default()
        },
        center: SerializedPaneGroup::Pane(SerializedPane {
            items: vec![
                SerializedPaneItem::File(PathBuf::from("a.txt")),
                SerializedPaneItem::Preview(PathBuf::from("b.txt")),
                SerializedPaneItem::File(PathBuf::from("image.png")),
                SerializedPaneItem::Custom {
                    kind: "project-diff".into(),
                    state: serde_json::json!({ "kind": "staged" }),
                },
            ],
            active_item: Some(2),
        }),
        panels: Vec::new(),
    };
    save(&path, &layout).unwrap();
    assert_eq!(load(&path).unwrap(), Some(layout));

    fs::write(&path, r#"{"version":999,"docks":{}}"#).unwrap();
    assert!(load(&path).is_err());
}

#[test]
fn missing_and_malformed_layouts_have_distinct_results() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layout.json");
    assert!(load(&path).unwrap().is_none());
    fs::write(&path, "无效 JSON").unwrap();
    assert!(load(&path).is_err());
}

#[test]
fn invalid_active_item_index_is_reported_without_treating_layout_as_absent() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layout.json");
    let layout = WorkspaceLayout {
        version: LAYOUT_VERSION,
        center: SerializedPaneGroup::Pane(SerializedPane {
            items: Vec::new(),
            active_item: Some(0),
        }),
        ..Default::default()
    };
    save(&path, &layout).unwrap();
    assert!(load(&path).is_err());
}

#[test]
fn obsolete_layout_is_discarded_before_decoding_its_payload() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layout.json");
    let legacy = serde_json::json!({
        "version": LAYOUT_VERSION - 1,
        "docks": "旧格式结构",
        "pane": { "items": [{ "Source": "/old/document.txt" }] }
    });
    fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let original = fs::read(&path).unwrap();
    assert!(load(&path).unwrap().is_none());
    assert_eq!(
        fs::read(&path).unwrap(),
        original,
        "读取旧记录不应提前改写文件"
    );
}

#[test]
fn current_layout_with_unknown_item_type_is_corrupt_instead_of_obsolete() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layout.json");
    let mut corrupt = serde_json::to_value(WorkspaceLayout {
        version: LAYOUT_VERSION,
        ..Default::default()
    })
    .unwrap();
    corrupt["center"]["Pane"]["items"] = serde_json::json!([{ "Source": "/old/document.txt" }]);
    fs::write(&path, serde_json::to_vec(&corrupt).unwrap()).unwrap();
    assert!(load(&path).is_err());
}

#[test]
fn missing_or_invalid_layout_version_is_not_silently_reset() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layout.json");
    for invalid in [
        serde_json::json!({}),
        serde_json::json!({"version": LAYOUT_VERSION.to_string()}),
    ] {
        fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(load(&path).is_err());
    }
}
