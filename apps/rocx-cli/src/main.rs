#![forbid(unsafe_code)]

//! Binary entrypoint for `rocx-cli`.

fn main() -> std::process::ExitCode {
    rocx_cli::run_cli_main(
        &rocx_contracts::EditionInfo::COMMUNITY,
        env!("CARGO_PKG_VERSION"),
    )
}
