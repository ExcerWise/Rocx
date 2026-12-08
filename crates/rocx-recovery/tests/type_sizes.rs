#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_recovery::{DocumentId, RecoveryConfig, SnapshotMeta};

#[test]
#[cfg(target_pointer_width = "64")]
fn recovery_types_fit_budgets() {
    assert!(size_of::<DocumentId>() <= 24);
    assert!(size_of::<RecoveryConfig>() <= 64);
    assert!(size_of::<SnapshotMeta>() <= 128);
}
