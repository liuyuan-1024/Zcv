use std::{path::PathBuf, slice};

use super::*;

fn abs(path: impl Into<PathBuf>) -> AbsolutePathBuf {
    let path = path.into();
    let path = if path.is_absolute() {
        path
    } else {
        let rel = path
            .to_string_lossy()
            .trim_start_matches(&['/', '\\'][..])
            .to_owned();
        std::env::current_dir().unwrap().join(rel)
    };
    AbsolutePathBuf::new(path).expect("测试树路径必须是绝对路径")
}

#[gpui::test]
fn drag_preview_cards_follow_window_zoom(cx: &mut gpui::TestAppContext) {
    let active = abs("active.rs");
    let (_, visual) = cx.add_window_view(|_, _| {
        DraggedEntryView::new(&TreeDrag {
            active_selection: active.clone(),
            marked_selections: Rc::from([active, abs("another.rs")]),
            preview_name: "active.rs".into(),
        })
    });
    for size in [14.0, 22.0, 10.0] {
        visual.update(|window, _| {
            window.set_rem_size(px(size));
            window.refresh();
        });
        visual.run_until_parked();
        visual.update(|window, cx| {
            let bg = color::current(cx).elevated.into();
            let card_height = row_height(window, cx).scale(window.scale_factor());
            let mut cards = Vec::new();
            for quad in window.painted_quads() {
                if quad.background == bg && !cards.contains(&quad.bounds) {
                    cards.push(quad.bounds);
                }
            }
            assert_eq!(cards.len(), 2, "前景和后景应各绘制一张卡片");
            assert!(cards.iter().all(|c| c.size.height == card_height));
        });
    }
}

#[test]
fn drag_items_and_drop_target_dir_rules() {
    let root = abs("/proj");
    let (a, b) = (abs(root.join("a.txt")), abs(root.join("b.txt")));
    let drag_in = TreeDrag {
        active_selection: a.clone(),
        marked_selections: vec![a.clone(), b.clone()].into(),
        preview_name: "a.txt".into(),
    };
    assert_eq!(drag_in.items(), vec![a.clone(), b.clone()]);
    let drag_out = TreeDrag {
        active_selection: a.clone(),
        marked_selections: vec![b].into(),
        preview_name: "a.txt".into(),
    };
    assert_eq!(drag_out.items(), vec![a.clone()]);

    let src = abs(root.join("src"));
    assert_eq!(drop_target_dir(&src, true), Some(src.clone()));
    assert_eq!(drop_target_dir(&root, true), Some(root.clone()));
    assert_eq!(drop_target_dir(&abs(src.join("main.rs")), false), Some(src));
    assert_eq!(drop_target_dir(&a, false), Some(root));
}

#[test]
fn filter_movable_sources_and_internal_drop_resolution() {
    let root = abs("/proj");
    let src = abs(root.join("src"));
    let sub = abs(src.join("sub"));
    let inner = abs(src.join("inner.txt"));
    let file = abs(root.join("a.txt"));
    let other = abs(root.join("other.txt"));
    let dst = abs(root.join("dst"));
    let deep = abs(root.join("a/b/a/c/a"));
    let ancestor = abs(root.join("a/b"));

    // 过滤规则：后代/自身/祖先冲突/同目录/根路径均拒绝，兄弟目录放行，多选逐项过滤
    let cases: [(&[AbsolutePathBuf], &AbsolutePathBuf, Vec<AbsolutePathBuf>); 8] = [
        (slice::from_ref(&src), &sub, vec![]),
        (slice::from_ref(&src), &src, vec![]),
        (slice::from_ref(&deep), &ancestor, vec![]),
        (
            slice::from_ref(&deep),
            &abs(root.join("other")),
            vec![deep.clone()],
        ),
        (slice::from_ref(&file), &root, vec![]),
        (slice::from_ref(&file), &dst, vec![file.clone()]),
        (&[src.clone(), inner, other.clone()], &src, vec![other]),
        (slice::from_ref(&root), &dst, vec![]),
    ];
    for (sources, target, expected) in cases {
        assert_eq!(filter_movable_sources(sources, target), expected);
    }

    // 落到任意被拖行或当前根目录无有效目标
    let drag = TreeDrag {
        active_selection: dst.clone(),
        marked_selections: vec![dst.clone(), file.clone()].into(),
        preview_name: "dst".into(),
    };
    assert!(resolve_internal_drop(&drag, &dst, true, slice::from_ref(&root)).is_none());
    assert!(resolve_internal_drop(&drag, &file, false, slice::from_ref(&root)).is_none());
    assert!(resolve_internal_drop(&drag, &root, true, slice::from_ref(&root)).is_none());

    // 跨根拖拽复用与文件操作一致的项目选区净化（去后代/外部/根）
    let (first_root, second_root) = (abs("/first"), abs("/second"));
    let dir = abs(first_root.join("src"));
    let nested = abs(dir.join("main.rs"));
    let outside = abs("/outside/file.txt");
    let target = abs(second_root.join("dst"));
    let drag = TreeDrag {
        active_selection: dir.clone(),
        marked_selections: vec![dir.clone(), nested, outside, first_root.clone()].into(),
        preview_name: "src".into(),
    };
    let candidate = resolve_internal_drop(&drag, &target, true, &[first_root, second_root])
        .expect("另一项目根下的目录应可作为目标");
    assert_eq!(candidate.target_dir, target);
    assert_eq!(candidate.sources, vec![dir]);
}
