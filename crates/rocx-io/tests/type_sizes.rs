#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_io::{CancellationToken, ExportedMedia, FormatId, TemplateOpenMode};

#[test]
#[cfg(target_pointer_width = "64")]
fn io_types_fit_budgets() {
    assert!(size_of::<FormatId>() <= 24);
    assert!(size_of::<TemplateOpenMode>() <= 1);
    assert!(size_of::<CancellationToken>() <= 8);
    assert!(size_of::<ExportedMedia>() <= 96);
}
