#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_cli::{CliCommand, CliError, ExitCode};

#[test]
#[cfg(target_pointer_width = "64")]
fn cli_types_fit_compact_budgets() {
    assert!(size_of::<CliCommand>() <= 256);
    assert!(size_of::<CliError>() <= 128);
    assert!(size_of::<ExitCode>() <= 1);
}
