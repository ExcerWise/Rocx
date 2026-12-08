#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_versioning::{VersionDocKey, VersionEntry, VersionKind};

#[test]
#[cfg(target_pointer_width = "64")]
fn versioning_types_fit_budgets() {
    let kind_size = size_of::<VersionKind>();
    let entry_size = size_of::<VersionEntry>();
    let key_size = size_of::<VersionDocKey>();
    println!(
        "VersionKind={kind_size} bytes, VersionDocKey={key_size} bytes, VersionEntry={entry_size} bytes"
    );

    assert_eq!(kind_size, 1, "VersionKind size {kind_size} must be 1 byte");
    assert!(
        entry_size <= 128,
        "VersionEntry size {entry_size} exceeds 128-byte budget"
    );
    assert!(
        key_size <= 24,
        "VersionDocKey size {key_size} exceeds 24-byte budget"
    );
}
