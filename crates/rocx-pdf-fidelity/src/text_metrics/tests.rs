use super::{
    compare_first_import_normalized, compare_roundtrip_normalized, compute_ordered_token_ratio,
    first_text_diff,
};

#[test]
fn ordered_ratio_catches_reordered_tokens_while_dice_is_high() {
    let a = "alpha beta gamma delta";
    let b = "delta gamma beta alpha";
    let cmp = compare_first_import_normalized(a, b);
    assert!((cmp.token_dice - 1.0).abs() < 1e-6);
    assert!(cmp.ordered_match_ratio < 0.5);
    assert!(!cmp.exact_match);
    assert!(cmp.first_diff_excerpt.is_some());
    assert!((compute_ordered_token_ratio(a, a) - 1.0).abs() < 1e-6);
}

#[test]
fn scanned_baseline_and_roundtrip_diff_work() {
    let scanned = compare_first_import_normalized("a", "");
    assert!(scanned.scanned_baseline);
    assert!((scanned.token_dice - 1.0).abs() < 1e-6);

    let rt_ok = compare_roundtrip_normalized("hello world", "hello world");
    assert!(rt_ok.exact_match);
    assert!(rt_ok.first_diff_excerpt.is_none());

    let rt_bad = compare_roundtrip_normalized("hello world", "hello brave world");
    assert!(!rt_bad.exact_match);
    assert!(first_text_diff("hello world", "hello brave world").is_some());
}
