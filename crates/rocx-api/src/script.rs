//! Bounded batch JSON script parser, sandboxed loader, and dual-mode script runner.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::sandbox::read_sandboxed_regular_file;
use rocx_commands::{
    CommandRequest, MAX_COMMAND_PARAMS_DEPTH, MAX_REQUEST_ID_BYTES, PathSandbox, builtin_registry,
    is_non_idempotent_command, validate_json_depth,
};
use rocx_contracts::ControlErrorCode;

use crate::client::DocxClient;
use crate::error::ApiError;
pub use crate::types::{
    ScriptFile, ScriptRunOptions, ScriptRunReport, ScriptStep, ScriptStepResult, ScriptStepStatus,
};

/// Supported batch JSON script schema version (`1`).
pub const SCRIPT_SCHEMA_VERSION: u32 = 1;
/// Maximum accepted batch script byte length (`1 MiB`).
pub const MAX_SCRIPT_BYTES: usize = 1_048_576;
/// Maximum number of command steps allowed in one [`ScriptFile`] (`1_000`).
pub const MAX_SCRIPT_STEPS: usize = 1_000;

const MAX_STEP_ID_BYTES: usize = MAX_REQUEST_ID_BYTES;
const MAX_STEP_SUFFIX_RESERVE_BYTES: usize = 26;

static SCRIPT_RUN_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_script_run_prefix() -> String {
    let seq = SCRIPT_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("script-{}-{seq}", std::process::id())
}

/// Parses and validates a bounded JSON batch script from `bytes`.
///
/// Enforces `bytes.len() <= MAX_SCRIPT_BYTES`, `version == SCRIPT_SCHEMA_VERSION`, strict unknown-field
/// rejection, `1..=MAX_SCRIPT_STEPS` steps, non-control bounded `step.id` tokens, valid
/// [`rocx_contracts::CommandId`] values, and iterative parameter JSON nesting depth
/// `<= MAX_COMMAND_PARAMS_DEPTH` (`32`).
///
/// # Errors
///
/// Returns [`ApiError::Script`] when size, syntax, schema, version, step count, identifier, or
/// parameter depth checks fail.
pub fn parse_script_json(bytes: &[u8]) -> Result<ScriptFile, ApiError> {
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err(ApiError::Script(format!(
            "script payload size {} bytes exceeds {MAX_SCRIPT_BYTES} byte limit",
            bytes.len()
        )));
    }
    let script: ScriptFile = serde_json::from_slice(bytes)
        .map_err(|err| ApiError::Script(format!("invalid script JSON: {err}")))?;
    validate_script_file(&script)?;
    Ok(script)
}

/// Reads and parses a batch JSON script file at `path` within `sandbox`.
///
/// Validates `path` against `sandbox`, rejects symlinks/reparse points and non-regular files,
/// caps the read at [`MAX_SCRIPT_BYTES`], and delegates to [`parse_script_json`].
///
/// # Errors
///
/// Returns [`ApiError::Command`] on sandbox violations, symlink escapes, non-regular files, I/O
/// errors, or oversized files, and [`ApiError::Script`] on invalid script JSON or schema violations.
pub fn load_script_file(path: &Path, sandbox: &PathSandbox) -> Result<ScriptFile, ApiError> {
    let (_resolved, bytes) = read_sandboxed_regular_file(sandbox, path, MAX_SCRIPT_BYTES)?;
    parse_script_json(&bytes)
}

/// Validates and executes `script` against `client` under `opts`.
///
/// When `opts.dry_run` is `true`, performs zero mutations and evaluates command availability via
/// [`DocxClient::can_execute`] (recording [`ScriptStepStatus::DryRunAllowed`],
/// [`ScriptStepStatus::DryRunBlocked`], or [`ScriptStepStatus::Failed`] for unknown commands or
/// malformed parameter shapes).
///
/// In live runs (`opts.dry_run == false`), attaches a unique monotonic sanitized
/// `<prefix>-step-<idx>` `request_id` to every non-idempotent command (as defined by
/// [`rocx_commands::is_non_idempotent_command`], covering both `mutates_document == true` and
/// session/disk/viewport/version state mutations, while omitting `request_id` on pure read-only
/// queries) for `ControlServer` replay protection, and marks trailing steps
/// [`ScriptStepStatus::Skipped`] after the first failure when `opts.stop_on_error` is `true`.
///
/// # Errors
///
/// Returns [`ApiError::Script`] if `script` itself violates schema bounds (wrong `version`, empty
/// or oversized `steps`, invalid `step.id`, or excessive `params` depth). Individual command failures
/// are recorded inside [`ScriptRunReport::results`] rather than aborting the return value.
pub fn run_script(
    client: &mut DocxClient,
    script: &ScriptFile,
    opts: &ScriptRunOptions,
) -> Result<ScriptRunReport, ApiError> {
    validate_script_file(script)?;
    let prefix = if opts.dry_run {
        String::new()
    } else {
        sanitize_request_id_prefix(opts.request_id_prefix.as_deref())
    };
    let mut report = ScriptRunReport {
        total_steps: script.steps.len(),
        executed: 0,
        succeeded: 0,
        failed: 0,
        skipped: 0,
        dry_run: opts.dry_run,
        results: Vec::with_capacity(script.steps.len()),
    };
    let mut stopped = false;

    for (idx, step) in script.steps.iter().enumerate() {
        if stopped {
            report.skipped += 1;
            report.results.push(skipped_step_result(idx, step));
            continue;
        }
        let result = if opts.dry_run {
            dry_run_single_step(client, idx, step)
        } else {
            execute_single_step(client, idx, step, &prefix)
        };
        record_step_outcome(&mut report, &result, opts.dry_run);
        if opts.stop_on_error
            && matches!(
                result.status,
                ScriptStepStatus::Failed | ScriptStepStatus::DryRunBlocked
            )
        {
            stopped = true;
        }
        report.results.push(result);
    }

    Ok(report)
}

fn validate_script_file(script: &ScriptFile) -> Result<(), ApiError> {
    if script.version != SCRIPT_SCHEMA_VERSION {
        return Err(ApiError::Script(format!(
            "unsupported script version {}; expected {SCRIPT_SCHEMA_VERSION}",
            script.version
        )));
    }
    if script.steps.is_empty() {
        return Err(ApiError::Script(
            "script must contain at least one step".to_owned(),
        ));
    }
    if script.steps.len() > MAX_SCRIPT_STEPS {
        return Err(ApiError::Script(format!(
            "script step count {} exceeds {MAX_SCRIPT_STEPS} step limit",
            script.steps.len()
        )));
    }
    for (idx, step) in script.steps.iter().enumerate() {
        if let Some(id) = step.id.as_deref() {
            validate_step_id(idx, id)?;
        }
        validate_json_depth(&step.params, MAX_COMMAND_PARAMS_DEPTH)
            .map_err(|err| ApiError::Script(format!("script step {idx}: {err}")))?;
    }
    Ok(())
}

fn validate_step_id(idx: usize, id: &str) -> Result<(), ApiError> {
    if id.is_empty() || id.trim().is_empty() {
        return Err(ApiError::Script(format!(
            "script step {idx} id cannot be empty or whitespace-only"
        )));
    }
    if id.len() > MAX_STEP_ID_BYTES {
        return Err(ApiError::Script(format!(
            "script step {idx} id length {} bytes exceeds {MAX_STEP_ID_BYTES} byte limit",
            id.len()
        )));
    }
    if id.chars().any(char::is_control) {
        return Err(ApiError::Script(format!(
            "script step {idx} id cannot contain control characters"
        )));
    }
    Ok(())
}

fn sanitize_request_id_prefix(raw: Option<&str>) -> String {
    let Some(candidate) = raw else {
        return next_script_run_prefix();
    };
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return next_script_run_prefix();
    }
    let max_prefix_bytes = MAX_REQUEST_ID_BYTES.saturating_sub(MAX_STEP_SUFFIX_RESERVE_BYTES);
    let mut out = String::with_capacity(trimmed.len().min(max_prefix_bytes));
    let mut has_non_ws = false;
    for ch in trimmed.chars() {
        if ch.is_control() {
            continue;
        }
        let mapped = if ch.is_whitespace() { '-' } else { ch };
        if !ch.is_whitespace() {
            has_non_ws = true;
        }
        if out.len() + mapped.len_utf8() > max_prefix_bytes {
            break;
        }
        out.push(mapped);
    }
    if !has_non_ws || out.is_empty() {
        return next_script_run_prefix();
    }
    out
}

fn record_step_outcome(report: &mut ScriptRunReport, result: &ScriptStepResult, dry_run: bool) {
    match result.status {
        ScriptStepStatus::Executed => {
            report.executed += 1;
            report.succeeded += 1;
        }
        ScriptStepStatus::DryRunAllowed => {
            report.succeeded += 1;
        }
        ScriptStepStatus::DryRunBlocked => {
            report.failed += 1;
        }
        ScriptStepStatus::Failed => {
            if !dry_run {
                report.executed += 1;
            }
            report.failed += 1;
        }
        ScriptStepStatus::Skipped => {
            report.skipped += 1;
        }
    }
}

fn dry_run_single_step(client: &mut DocxClient, idx: usize, step: &ScriptStep) -> ScriptStepResult {
    if builtin_registry().meta(step.command.as_str()).is_none() {
        return failed_step_result(
            idx,
            step,
            None,
            ControlErrorCode::UnknownCommand,
            format!("unknown command: {}", step.command),
            None,
        );
    }
    if !step.params.is_object() && !step.params.is_null() {
        return failed_step_result(
            idx,
            step,
            None,
            ControlErrorCode::BadRequest,
            "command params must be a JSON object or null".to_owned(),
            None,
        );
    }
    match client.can_execute(step.command.as_str()) {
        Ok(state) if state.enabled => ScriptStepResult {
            step_index: idx,
            id: step.id.clone(),
            command: step.command.clone(),
            status: ScriptStepStatus::DryRunAllowed,
            request_id: None,
            revision: None,
            changed: false,
            data: None,
            error_code: None,
            error: None,
            reason_key: None,
        },
        Ok(state) => ScriptStepResult {
            step_index: idx,
            id: step.id.clone(),
            command: step.command.clone(),
            status: ScriptStepStatus::DryRunBlocked,
            request_id: None,
            revision: None,
            changed: false,
            data: None,
            error_code: Some(ControlErrorCode::Rejected),
            error: (!state.reason.is_empty()).then_some(state.reason),
            reason_key: state.reason_key,
        },
        Err(err) => failed_step_result(
            idx,
            step,
            None,
            err.error_code(),
            err.to_string(),
            err.disabled_reason_key().map(str::to_owned),
        ),
    }
}

fn execute_single_step(
    client: &mut DocxClient,
    idx: usize,
    step: &ScriptStep,
    prefix: &str,
) -> ScriptStepResult {
    let non_idempotent = builtin_registry()
        .meta(step.command.as_str())
        .is_some_and(|meta| is_non_idempotent_command(step.command.as_str(), meta));
    let request_id = non_idempotent.then(|| format!("{prefix}-step-{idx}"));
    let mut req = CommandRequest::new(step.command.clone(), step.params.clone());
    if let Some(ref req_id) = request_id {
        req = req.with_request_id(req_id.clone());
    }
    match client.execute(req) {
        Ok(outcome) => ScriptStepResult {
            step_index: idx,
            id: step.id.clone(),
            command: step.command.clone(),
            status: ScriptStepStatus::Executed,
            request_id,
            revision: Some(outcome.revision),
            changed: outcome.changed,
            data: Some(outcome.data),
            error_code: None,
            error: None,
            reason_key: None,
        },
        Err(err) => failed_step_result(
            idx,
            step,
            request_id,
            err.error_code(),
            err.to_string(),
            err.disabled_reason_key().map(str::to_owned),
        ),
    }
}

fn failed_step_result(
    idx: usize,
    step: &ScriptStep,
    request_id: Option<String>,
    error_code: ControlErrorCode,
    error: String,
    reason_key: Option<String>,
) -> ScriptStepResult {
    ScriptStepResult {
        step_index: idx,
        id: step.id.clone(),
        command: step.command.clone(),
        status: ScriptStepStatus::Failed,
        request_id,
        revision: None,
        changed: false,
        data: None,
        error_code: Some(error_code),
        error: Some(error),
        reason_key,
    }
}

fn skipped_step_result(idx: usize, step: &ScriptStep) -> ScriptStepResult {
    ScriptStepResult {
        step_index: idx,
        id: step.id.clone(),
        command: step.command.clone(),
        status: ScriptStepStatus::Skipped,
        request_id: None,
        revision: None,
        changed: false,
        data: None,
        error_code: None,
        error: None,
        reason_key: None,
    }
}

#[cfg(test)]
mod tests;
