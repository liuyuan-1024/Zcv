use super::*;

#[test]
fn between_produces_strictly_ordered_locators() {
    let min = Locator::min();
    let max = Locator::max();
    let mid = Locator::between(&min, &max);
    assert!(min < mid);
    assert!(mid < max);

    let quarter = Locator::between(&min, &mid);
    let three_quarters = Locator::between(&mid, &max);
    assert!(min < quarter && quarter < mid);
    assert!(mid < three_quarters && three_quarters < max);
}

#[test]
fn repeated_insertion_at_the_same_gap_stays_ordered() {
    let mut low = Locator::min();
    let high = Locator::max();
    let mut previous = low.clone();
    for _ in 0..64 {
        let next = Locator::between(&low, &high);
        assert!(low < next && next < high);
        assert!(previous <= next);
        previous = next.clone();
        low = next;
    }
}

#[test]
fn between_respects_prefix_relationships() {
    let base = Locator(vec![5]);
    let shorter = Locator(vec![5, 0]);
    let longer = Locator(vec![5, 1]);
    assert!(base < shorter);
    assert!(shorter < longer);
    let mid = Locator::between(&shorter, &longer);
    assert!(shorter < mid && mid < longer);
}
