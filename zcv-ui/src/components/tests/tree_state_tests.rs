use super::*;

#[derive(Clone)]
struct TestRow {
    key: usize,
    selectable: bool,
    is_dir: bool,
    depth: usize,
    expanded: bool,
}

impl TreeRow for TestRow {
    fn is_dir(&self) -> bool {
        self.is_dir
    }
    fn depth(&self) -> usize {
        self.depth
    }
    fn expanded(&self) -> bool {
        self.expanded
    }
}

fn row(key: usize, selectable: bool) -> TestRow {
    TestRow {
        key,
        selectable,
        is_dir: false,
        depth: 0,
        expanded: false,
    }
}

fn dir(key: usize, depth: usize, expanded: bool) -> TestRow {
    TestRow {
        key,
        selectable: true,
        is_dir: true,
        depth,
        expanded,
    }
}

fn selectable_rows(keys: &[usize]) -> Vec<TestRow> {
    keys.iter().map(|&k| row(k, true)).collect()
}

/// 形状：[Header0, Entry1, Header2, Entry3, Entry4]。
fn sample_rows() -> Vec<TestRow> {
    vec![
        row(0, false),
        row(1, true),
        row(2, false),
        row(3, true),
        row(4, true),
    ]
}

fn test_state(rows: Vec<TestRow>) -> TreeState<usize, TestRow> {
    let mut state = TreeState::new(|r: &TestRow| r.selectable.then_some(r.key));
    state.replace_rows(rows);
    state
}

#[test]
fn navigation_skips_unselectable_rows_and_clamps_bounds() {
    let mut state = test_state(sample_rows());
    state.select_up();
    assert_eq!(state.selected, Some(4), "无选中上移应落到末个可选行");

    state.select(3);
    state.select_up();
    assert_eq!(state.selected, Some(1), "上移跳过不可选行");

    let mut state = test_state(sample_rows());
    state.select_down();
    assert_eq!(state.selected, Some(1), "无选中下移应落到首个可选行");

    state.select_down();
    assert_eq!(state.selected, Some(3), "下移跳过不可选行");

    state.select(4);
    state.select_down();
    assert_eq!(state.selected, Some(4), "末行下移保持不动");

    let mut state = test_state(sample_rows());
    state.ensure_selected();
    assert_eq!(state.selected, Some(1));
}

#[test]
fn replace_rows_preserves_or_recovers_selection_and_prunes_set() {
    // 原选中行消失时落到相邻可选行。
    let mut state = test_state(sample_rows());
    state.select(3);
    state.replace_rows(vec![row(0, false), row(1, true)]);
    assert_eq!(state.selected, Some(1));
    state.replace_rows(sample_rows());
    assert_eq!(state.selected, Some(1));

    // 原选中行幸存时保持不变。
    state.select(3);
    state.replace_rows(vec![row(2, false), row(3, true)]);
    assert_eq!(state.selected, Some(3));

    // 行重排且原选中消失时，优先选择原选中下方幸存行。
    let mut state = test_state(selectable_rows(&[1, 2, 3]));
    state.select(2);
    state.replace_rows(selectable_rows(&[4, 3, 1]));
    assert_eq!(state.selected, Some(3));

    // 目录及其子树消失时，跳过已消失子节点落到后续兄弟行。
    let mut state = test_state(selectable_rows(&[1, 2, 20, 3]));
    state.select(2);
    state.replace_rows(selectable_rows(&[10, 200, 3]));
    assert_eq!(state.selected, Some(3));

    // replace_rows 剔除消失键并清空已消失锚点。
    let mut state = test_state(selectable_rows(&[1, 2, 3]));
    state.select(1);
    state.extend_to(&3);
    state.replace_rows(selectable_rows(&[2, 3]));
    assert_eq!(state.selected_set(), &HashSet::from([2, 3]));
    assert_eq!(state.anchor, None);
    assert_eq!(state.selected, Some(3));
}

#[test]
fn expand_and_collapse_handle_directories_and_leaves() {
    let mut state = test_state(vec![dir(0, 0, true)]);
    state.select(0);
    state.expanded.insert(0);
    assert!(state.collapse_selection());
    assert!(!state.expanded.contains(&0));

    let mut state = test_state(vec![
        dir(0, 0, true),
        TestRow {
            depth: 1,
            ..row(1, true)
        },
    ]);
    state.select(1);
    assert!(!state.collapse_selection());
    assert_eq!(state.selected, Some(0), "叶子折叠应回到祖先目录");

    let mut state = test_state(vec![dir(0, 0, false)]);
    state.select(0);
    assert!(state.expand_selection());
    assert!(state.expanded.contains(&0));

    let mut state = test_state(sample_rows());
    state.select(1);
    assert!(!state.expand_selection());
    assert_eq!(state.selected, Some(3), "叶子展开应下移游标");

    let mut state = test_state(Vec::new());
    state.toggle_expand(&1);
    assert!(state.expanded.contains(&1));
    state.toggle_expand(&1);
    assert!(!state.expanded.contains(&1));
}

#[test]
fn range_extension_recomputes_from_anchor_and_clamps_bounds() {
    let mut state = test_state(selectable_rows(&[1, 2, 3, 4]));
    state.select(1);
    state.extend_to(&3);
    assert_eq!(state.selected_set(), &HashSet::from([1, 2, 3]));
    assert_eq!(state.selected, Some(3));
    state.extend_to(&2);
    assert_eq!(state.selected_set(), &HashSet::from([1, 2]));
    assert_eq!((state.selected, state.anchor), (Some(2), Some(1)));

    // 反向区间扩展。
    let mut state = test_state(selectable_rows(&[1, 2, 3]));
    state.select(3);
    state.extend_to(&1);
    assert_eq!(state.selected_set(), &HashSet::from([1, 2, 3]));
    assert_eq!((state.selected, state.anchor), (Some(1), Some(3)));

    // 向下扩展再向上收缩。
    let mut state = test_state(selectable_rows(&[1, 2, 3]));
    state.select(1);
    assert!(state.extend_down());
    assert_eq!(state.selected_set(), &HashSet::from([1, 2]));
    assert!(state.extend_down());
    assert_eq!(state.selected_set(), &HashSet::from([1, 2, 3]));
    assert!(state.extend_up());
    assert_eq!(state.selected_set(), &HashSet::from([1, 2]));
    assert_eq!((state.selected, state.anchor), (Some(2), Some(1)));

    // 游标已在首行时 extend_up 返回 false 且不改状态。
    let mut state = test_state(selectable_rows(&[1, 2, 3]));
    state.select(2);
    state.extend_up();
    assert_eq!(state.selected_set(), &HashSet::from([1, 2]));
    assert!(!state.extend_up());
    assert_eq!(state.selected, Some(1));
    assert_eq!(state.selected_set(), &HashSet::from([1, 2]));
}

#[test]
fn toggle_selection_and_effective_selection_interact_with_navigation() {
    let mut state = test_state(selectable_rows(&[1, 2, 3]));
    state.select(1);
    state.toggle_selection(&3);
    // 首次打标记将当前游标行一并入集合。
    assert_eq!(state.selected_set(), &HashSet::from([1, 3]));
    assert_eq!(state.selected, Some(3));
    state.toggle_selection(&3);
    assert_eq!(state.selected_set(), &HashSet::from([1]));
    assert_eq!((state.selected, state.anchor), (Some(3), Some(1)));

    // 普通导航与 select 清空多选集合并重置锚点。
    state.select(1);
    state.extend_to(&3);
    assert!(!state.selected_set().is_empty());
    state.select_up();
    assert!(state.selected_set().is_empty());
    assert_eq!(state.anchor, state.selected);

    state.toggle_selection(&1);
    state.select(2);
    assert!(state.selected_set().is_empty());
    assert_eq!(state.anchor, Some(2));

    // 集合为空时回退到游标，非空时按可见行序返回集合元素。
    assert_eq!(state.effective_selection(), vec![2]);
    state.toggle_selection(&3);
    assert_eq!(state.effective_selection(), vec![2, 3]);
    assert!(state.is_in_selection_set(&2) && state.is_in_selection_set(&3));
}
