#![forbid(unsafe_code)]

//! Reusable sandboxed document import worker library for `Rocx` and derivative editions.

use std::io::{Read, Write, stdin, stdout};
use std::process::ExitCode;

use rocx_io::FormatRegistry;
use rocx_os_sandbox::{OsSandboxError, OsSandboxLimits, enter_worker_sandbox};
use rocx_sandbox::{FrameKind, RetryTier, WorkerRequest, read_frame, write_postcard_frame};
pub use rocx_sandbox::{handle_import_with_registry, handle_import_with_registry_resolver};

const EXIT_CONFINEMENT_FAILED: u8 = 78;
const EXIT_PROTOCOL_ERROR: u8 = 79;
const MAX_WORKER_IPC_BYTES: usize = 1024 * 1024 * 1024;

/// Parses `--max-memory` and `--max-cpu` worker resource limits from command-line arguments.
#[must_use]
pub fn parse_cli_limits_from<I, S>(args: I) -> OsSandboxLimits
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut limits = OsSandboxLimits::default();
    let mut iter = args.into_iter().skip(1);
    while let Some(flag) = iter.next() {
        match flag.as_ref() {
            "--max-memory" => {
                if let Some(val) = iter.next()
                    && let Ok(bytes) = val.as_ref().parse::<u64>()
                {
                    limits.max_memory_bytes = bytes;
                }
            }
            "--max-cpu" => {
                if let Some(val) = iter.next()
                    && let Ok(secs) = val.as_ref().parse::<u32>()
                {
                    limits.max_cpu_seconds = secs;
                }
            }
            _ => {}
        }
    }
    limits
}

fn run_worker_with_io<R, W, S, F>(
    reader: &mut R,
    writer: &mut W,
    enter_sandbox: S,
    resolve_registry: F,
) -> ExitCode
where
    R: Read,
    W: Write,
    S: FnOnce() -> Result<(), OsSandboxError>,
    F: FnOnce(Option<&[u8]>, bool) -> Result<FormatRegistry, String>,
{
    if enter_sandbox().is_err() {
        return ExitCode::from(EXIT_CONFINEMENT_FAILED);
    }

    let Ok(mut req_bytes) = read_frame(
        reader,
        FrameKind::Request,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    ) else {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    };

    let req_result = postcard::from_bytes::<WorkerRequest>(&req_bytes);
    req_bytes.fill(0);
    let Ok(req) = req_result else {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    };
    drop(req_bytes);

    let resp = handle_import_with_registry_resolver(req, resolve_registry);

    if write_postcard_frame(
        writer,
        FrameKind::Response,
        &resp,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .is_err()
    {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    }

    ExitCode::SUCCESS
}

/// Enters OS sandbox confinement, decodes one framed request using `resolve_registry`, and writes the response.
pub fn run_worker_with_registry_resolver<F>(resolve_registry: F) -> ExitCode
where
    F: FnOnce(Option<&[u8]>, bool) -> Result<FormatRegistry, String>,
{
    let os_limits = parse_cli_limits_from(std::env::args());
    let mut stdin_lock = stdin().lock();
    let mut stdout_lock = stdout().lock();
    run_worker_with_io(
        &mut stdin_lock,
        &mut stdout_lock,
        || enter_worker_sandbox(&os_limits),
        resolve_registry,
    )
}

/// Enters OS sandbox confinement, decodes one framed request using `registry`, and writes the response.
pub fn run_worker_with_registry(registry: FormatRegistry) -> ExitCode {
    run_worker_with_registry_resolver(move |_capability_token, _has_password| Ok(registry))
}

/// Runs the sandbox worker using the built-in Community [`FormatRegistry`].
pub fn run_worker() -> ExitCode {
    run_worker_with_registry(FormatRegistry::with_builtin_codecs())
}

#[cfg(test)]
mod tests;
