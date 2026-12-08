#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_proof::{LanguageTag, ProofCategory, ProofSeverity};

#[test]
#[cfg(target_pointer_width = "64")]
fn proof_types_fit_budgets() {
    assert!(size_of::<ProofCategory>() <= 1);
    assert!(size_of::<ProofSeverity>() <= 1);
    assert!(size_of::<LanguageTag>() <= 24);
}
