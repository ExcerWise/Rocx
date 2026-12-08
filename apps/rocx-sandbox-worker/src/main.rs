#![forbid(unsafe_code)]

//! Headless, zero-permission document import and embedded-element sanitization worker.

use std::process::ExitCode;

fn main() -> ExitCode {
    rocx_sandbox_worker::run_worker()
}
