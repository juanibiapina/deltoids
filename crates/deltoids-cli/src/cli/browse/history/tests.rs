use super::age;

#[test]
fn ages_read_in_the_largest_whole_unit() {
    assert_eq!(age(1_000, 1_000), "0s");
    assert_eq!(age(1_059, 1_000), "59s");
    assert_eq!(age(1_000 + 60, 1_000), "1m");
    assert_eq!(age(1_000 + 2 * 3600, 1_000), "2h");
    assert_eq!(age(1_000 + 3 * 86_400, 1_000), "3d");
    assert_eq!(age(1_000 + 14 * 86_400, 1_000), "2w");
    assert_eq!(age(1_000 + 60 * 86_400, 1_000), "2M");
    assert_eq!(age(1_000 + 800 * 86_400, 1_000), "2y");
    // A commit from the future (clock skew) reads as now.
    assert_eq!(age(1_000, 2_000), "0s");
}
