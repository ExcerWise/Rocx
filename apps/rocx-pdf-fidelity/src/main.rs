#![forbid(unsafe_code)]

//! Standalone CLI entrypoint for the PDF fidelity, trait audit, DOCX interop, and sandbox harness.

use std::process::ExitCode;

fn run_args(args: &[String]) -> ExitCode {
    match rocx_pdf_fidelity::run_pdf_fidelity_cli(args.iter().map(String::as_str)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_args(&args)
}

#[cfg(test)]
mod tests;
