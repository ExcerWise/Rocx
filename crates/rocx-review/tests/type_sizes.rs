#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_review::{ChangeAtom, ChangeGroup, CompareStats, MergeStats, ResolutionReport};

#[test]
#[cfg(target_pointer_width = "64")]
fn review_type_size_budgets_hold_on_64_bit() {
    assert!(
        size_of::<ChangeAtom>() <= 128,
        "ChangeAtom size {} exceeds 128-byte budget",
        size_of::<ChangeAtom>()
    );
    assert!(
        size_of::<ChangeGroup>() <= 160,
        "ChangeGroup size {} exceeds 160-byte budget",
        size_of::<ChangeGroup>()
    );
    assert!(
        size_of::<ResolutionReport>() <= 32,
        "ResolutionReport size {} exceeds 32-byte budget",
        size_of::<ResolutionReport>()
    );
    assert!(
        size_of::<CompareStats>() <= 64,
        "CompareStats size {} exceeds 64-byte budget",
        size_of::<CompareStats>()
    );
    assert!(
        size_of::<MergeStats>() <= 64,
        "MergeStats size {} exceeds 64-byte budget",
        size_of::<MergeStats>()
    );
}
