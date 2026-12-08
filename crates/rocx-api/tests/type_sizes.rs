#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_api::{BackendKind, CommandInfo, DocxClient, SelectionInfo};

#[test]
#[cfg(target_pointer_width = "64")]
fn api_types_fit_compact_budgets() {
    assert!(size_of::<DocxClient>() <= 64);
    assert!(size_of::<BackendKind>() <= 32);
    assert!(size_of::<SelectionInfo>() <= 128);
    assert!(size_of::<CommandInfo>() <= 64);
}
