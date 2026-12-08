#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_commands::{ChromeMode, DocumentSelection, FormatPainterState, ImeCompositionState};

#[test]
#[cfg(target_pointer_width = "64")]
fn command_types_fit_budgets() {
    assert_eq!(size_of::<ChromeMode>(), 1);
    assert!(size_of::<DocumentSelection>() <= 128);
    assert!(size_of::<ImeCompositionState>() <= 64);
    assert!(size_of::<FormatPainterState>() <= 96);
}
