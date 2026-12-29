use gpui::px;

use super::*;
use crate::dock::SerializedDockState;

#[test]
fn current_layout_round_trip_and_obsolete_discard() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layout.json");
    assert!(load(&path).unwrap().is_none());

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

    // 旧版本布局在解码 payload 前即静默丢弃，且不改写原文件。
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
fn invalid_or_newer_layouts_return_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layout.json");

    let mut unknown_item = serde_json::to_value(WorkspaceLayout {
        version: LAYOUT_VERSION,
        ..Default::default()
    })
    .unwrap();
    unknown_item["center"]["Pane"]["items"] =
        serde_json::json!([{ "Source": "/old/document.txt" }]);

    let bad_active = WorkspaceLayout {
        version: LAYOUT_VERSION,
        center: SerializedPaneGroup::Pane(SerializedPane {
            items: Vec::new(),
            active_item: Some(0),
        }),
        ..Default::default()
    };

    for bytes in [
        b"\"invalid".to_vec(),
        br#"{"version":999,"docks":{}}"#.to_vec(),
        serde_json::to_vec(&serde_json::json!({})).unwrap(),
        serde_json::to_vec(&serde_json::json!({"version": LAYOUT_VERSION.to_string()})).unwrap(),
        serde_json::to_vec(&unknown_item).unwrap(),
        serde_json::to_vec(&bad_active).unwrap(),
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(load(&path).is_err());
    }
}
