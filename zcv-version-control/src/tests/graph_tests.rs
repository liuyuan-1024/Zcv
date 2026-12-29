use super::*;
use GraphLine::*;

fn commit(oid: &str, parents: &[&str]) -> GraphCommit {
    GraphCommit {
        oid: oid.to_string(),
        parents: parents.iter().map(|p| (*p).to_string()).collect(),
        author_name: String::new(),
        timestamp: 0,
        subject: String::new(),
        refs: Vec::new(),
    }
}

#[test]
fn linear_history_and_cross_batch_continuation() {
    let mut state = GraphLayoutState::new();
    let row_c = state.push(&commit("C", &["B"]));
    assert_eq!(row_c.dot_lane, 0);
    assert_eq!(
        row_c.lines,
        vec![ForkOut {
            to_lane: 0,
            color: 0
        }]
    );

    // 第二批首个提交 B 应衔接上一批留下的等待边。
    let row_b = state.push(&commit("B", &["A"]));
    assert_eq!(row_b.dot_lane, 0);
    assert_eq!(
        row_b.lines,
        vec![
            MergeIn {
                from_lane: 0,
                color: 0
            },
            ForkOut {
                to_lane: 0,
                color: 0
            }
        ]
    );

    let row_a = state.push(&commit("A", &[]));
    assert_eq!(row_a.dot_lane, 0);
    assert_eq!(
        row_a.lines,
        vec![MergeIn {
            from_lane: 0,
            color: 0
        }]
    );
    assert_eq!(row_a.max_lanes, 1);
}

#[test]
fn merge_commit_forks_two_lanes_and_reunites() {
    // 历史：M(merge, 父=[X, Y])；X、Y 同源于 B；B → root。
    let mut state = GraphLayoutState::new();

    let row_m = state.push(&commit("M", &["X", "Y"]));
    assert_eq!((row_m.dot_lane, row_m.max_lanes), (0, 2));
    assert_eq!(
        row_m.lines,
        vec![
            ForkOut {
                to_lane: 0,
                color: 0
            },
            ForkOut {
                to_lane: 1,
                color: 1
            }
        ]
    );

    let row_y = state.push(&commit("Y", &["B"]));
    assert_eq!(row_y.dot_lane, 1);
    assert!(row_y.lines.contains(&Pass { lane: 0, color: 0 }));
    assert!(row_y.lines.contains(&MergeIn {
        from_lane: 1,
        color: 1
    }));
    assert!(row_y.lines.contains(&ForkOut {
        to_lane: 1,
        color: 1
    }));

    let row_x = state.push(&commit("X", &["B"]));
    assert_eq!(row_x.dot_lane, 0);
    assert!(row_x.lines.contains(&Pass { lane: 1, color: 1 }));
    assert!(row_x.lines.contains(&MergeIn {
        from_lane: 0,
        color: 0
    }));

    let row_b = state.push(&commit("B", &["root"]));
    assert_eq!(row_b.dot_lane, 0);
    let merges: Vec<_> = row_b
        .lines
        .iter()
        .filter(|l| matches!(l, MergeIn { .. }))
        .collect();
    assert_eq!(merges.len(), 2, "merge 汇合点应有两条汇入边");
    assert!(merges.contains(&&MergeIn {
        from_lane: 0,
        color: 0
    }));
    assert!(merges.contains(&&MergeIn {
        from_lane: 1,
        color: 1
    }));
}
