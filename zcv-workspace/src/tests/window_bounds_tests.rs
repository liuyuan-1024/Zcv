use std::{fs, slice};

use super::*;
use crate::layout_state;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(width), px(height)),
    }
}

fn windowed(x: f32, y: f32, width: f32, height: f32) -> WindowBounds {
    WindowBounds::Windowed(rect(x, y, width, height))
}

#[test]
fn round_trip_keeps_all_variants_and_display_uuid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bounds.json");
    for (bounds, roots, display) in [
        (
            windowed(100.0, 200.0, 800.0, 600.0),
            vec![PathBuf::from("项目A")],
            Some("显示器-1"),
        ),
        (
            WindowBounds::Maximized(rect(30.0, 40.0, 1200.0, 900.0)),
            vec![PathBuf::from("项目B")],
            Some("显示器-1"),
        ),
        (
            WindowBounds::Fullscreen(rect(0.0, 0.0, 2560.0, 1440.0)),
            Vec::new(),
            Some("uuid-123"),
        ),
    ] {
        let display = display.map(String::from);
        save_to(&path, &roots, bounds, display.clone()).unwrap();
        assert_eq!(load_from(&path, &roots), Some((bounds, display)));
    }
}

#[test]
fn project_record_priority_and_shared_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bounds.json");
    let project_a = PathBuf::from("/项目/A");
    let project_b = PathBuf::from("/项目/B");

    save_to(
        &path,
        slice::from_ref(&project_a),
        windowed(1.0, 2.0, 300.0, 400.0),
        None,
    )
    .unwrap();
    save_to(
        &path,
        slice::from_ref(&project_b),
        windowed(5.0, 6.0, 700.0, 800.0),
        None,
    )
    .unwrap();
    assert_eq!(
        load_from(&path, slice::from_ref(&project_a)),
        Some((windowed(1.0, 2.0, 300.0, 400.0), None))
    );
    assert_eq!(
        load_from(&path, &[]),
        Some((windowed(5.0, 6.0, 700.0, 800.0), None))
    );

    // 身份由有序根列表决定，并与布局文件名哈希一致。
    let roots = [PathBuf::from("/项目/身份")];
    let id_path = dir.path().join("identity.json");
    save_to(&id_path, &roots, windowed(1.0, 2.0, 300.0, 400.0), None).unwrap();
    let file: WindowBoundsFile =
        serde_json::from_str(&fs::read_to_string(&id_path).unwrap()).unwrap();
    assert_eq!(file.version, WINDOW_BOUNDS_VERSION);
    assert_eq!(
        file.default.as_ref().unwrap().coordinate_space,
        WindowCoordinateSpace::GpuiLogicalPixels
    );
    let project_key = file.projects.keys().next().map(String::as_str);
    assert_eq!(
        project_key,
        Some(persistence::workspace_identity(&roots).as_str())
    );
    assert_eq!(
        project_key,
        layout_state::path_in(dir.path(), &roots)
            .file_stem()
            .and_then(|n| n.to_str())
    );

    assert_ne!(
        persistence::workspace_identity(&[project_a.clone(), project_b.clone()]),
        persistence::workspace_identity(&[project_b, project_a.clone()])
    );
    let empty = persistence::workspace_identity(&[]);
    assert_eq!(empty, persistence::workspace_identity(&[]));
    assert_ne!(persistence::workspace_identity(&[project_a]), empty);
}

#[test]
fn missing_corrupted_or_foreign_version_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_from(&dir.path().join("missing.json"), &[]), None);
    for (name, content) in [
        ("corrupted.json", "{不是 JSON"),
        (
            "foreign.json",
            r#"{"version":999,"default":null,"projects":{}}"#,
        ),
    ] {
        let p = dir.path().join(name);
        fs::write(&p, content).unwrap();
        assert_eq!(load_from(&p, &[]), None);
    }
}

#[test]
fn normalize_and_clamp_bounds_preserve_window_state() {
    let display = rect(-1920.0, 0.0, 1920.0, 1080.0);
    let bounds = WindowBounds::Maximized(rect(-4000.0, -2000.0, 2400.0, 1200.0));
    assert_eq!(
        clamp_window_bounds(normalize_window_bounds(bounds), display),
        WindowBounds::Maximized(display)
    );

    let normalized =
        normalize_window_bounds(WindowBounds::Fullscreen(rect(-20.0, -30.0, -1.0, 0.0)));
    assert_eq!(
        normalized,
        WindowBounds::Fullscreen(rect(-20.0, -30.0, 1.0, 1.0))
    );
}
