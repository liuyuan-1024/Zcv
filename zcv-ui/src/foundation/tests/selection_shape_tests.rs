use gpui::px;

use super::*;

fn contour(lines: &[(usize, f32, f32)]) -> Vec<SelectionContourLine> {
    lines
        .iter()
        .map(|&(index, start, end)| SelectionContourLine {
            index,
            start_x: px(start),
            end_x: px(end),
        })
        .collect()
}

#[test]
fn selection_segment_shapes_and_radius_scaling() {
    assert!(selection_segment_shapes(&[], px(4.)).is_empty());

    // 单行四角圆角，行宽过窄时圆角宽度封顶为行宽之半。
    let single = selection_segment_shapes(&contour(&[(0, 10., 110.)]), px(4.));
    assert_eq!(single.len(), 1);
    for corner in single[0].corners {
        assert_eq!((corner.style, corner.width), (CornerStyle::Round, px(4.)));
    }
    let narrow = selection_segment_shapes(&contour(&[(0, 0., 6.)]), px(4.));
    assert_eq!(narrow[0].corners[TOP_LEFT].width, px(3.));

    // 齐平双行：外角圆、内角直。
    let aligned = selection_segment_shapes(&contour(&[(0, 10., 110.), (1, 10., 110.)]), px(4.));
    assert_eq!(aligned[0].corners[TOP_LEFT].style, CornerStyle::Round);
    assert_eq!(aligned[0].corners[BOTTOM_LEFT].style, CornerStyle::Straight);
    assert_eq!(
        aligned[0].corners[BOTTOM_RIGHT].style,
        CornerStyle::Straight
    );
    assert_eq!(aligned[1].corners[TOP_LEFT].style, CornerStyle::Straight);
    assert_eq!(aligned[1].corners[BOTTOM_RIGHT].style, CornerStyle::Round);

    // 阶梯双行：右缘收缩处上行内凹、下行外凸，齐平左缘保持直角。
    let stepped = selection_segment_shapes(&contour(&[(0, 10., 110.), (1, 10., 90.)]), px(4.));
    assert_eq!(stepped[0].corners[BOTTOM_RIGHT].style, CornerStyle::Concave);
    assert_eq!(stepped[1].corners[TOP_RIGHT].style, CornerStyle::Convex);
    assert_eq!(stepped[0].corners[BOTTOM_LEFT].style, CornerStyle::Straight);
    assert_eq!(stepped[1].corners[TOP_LEFT].style, CornerStyle::Straight);

    // 三行中间行两侧均有阶梯：左侧更宽内凹、右侧更窄外凸。
    let mid = &selection_segment_shapes(
        &contour(&[(0, 10., 110.), (1, 0., 90.), (2, 20., 100.)]),
        px(4.),
    )[1];
    assert_eq!(
        [TOP_LEFT, TOP_RIGHT, BOTTOM_LEFT, BOTTOM_RIGHT].map(|i| mid.corners[i].style),
        [
            CornerStyle::Concave,
            CornerStyle::Convex,
            CornerStyle::Concave,
            CornerStyle::Convex,
        ]
    );

    assert_eq!(selection_corner_radius(px(26.)), px(3.9));
    assert_eq!(selection_line_end_overshoot(px(3.9)), px(7.8));
}
