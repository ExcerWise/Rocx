//! Handler for `rocx-cli run`.

use std::io::Write;
use std::path::Path;

use rocx_api::{
    ApiError, PathSandbox, ScriptRunOptions, ScriptRunReport, ScriptStepStatus, load_script_file,
    run_script,
};

use crate::cli::RunArgs;
use crate::commands::{
    build_api_config, build_automation_sandbox, open_target_client, report_api_error,
    with_sandbox_worker_flags, write_json_line, write_output_line,
};
use crate::exit_code::ExitCode;

/// Executes `rocx-cli run`, writing output to `out` and diagnostics to `err`.
pub fn run_batch<W: Write, E: Write>(args: &RunArgs, out: &mut W, err: &mut E) -> ExitCode {
    let sandbox = build_automation_sandbox(&args.sandbox);
    if let Err(api_err) = precheck_save_target(&sandbox, args) {
        return report_api_error(err, "run", &api_err);
    }

    let script = match load_script_file(&args.script, &sandbox) {
        Ok(script) => script,
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };

    let api_config = match build_api_config(
        sandbox,
        args.locale,
        args.author.as_ref(),
        args.template_mode,
        args.profile_dir.clone(),
    ) {
        Ok(cfg) => with_sandbox_worker_flags(cfg, &args.sandbox),
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };
    let mut client = match open_target_client(&args.target, api_config) {
        Ok(client) => client,
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };

    let run_opts = ScriptRunOptions {
        dry_run: args.dry_run,
        stop_on_error: !args.continue_on_error,
        ..ScriptRunOptions::default()
    };
    let report = match run_script(&mut client, &script, &run_opts) {
        Ok(report) => report,
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };

    let has_failures = report_has_failures(&report);
    let saved_path = if !args.dry_run && !has_failures {
        match maybe_save_target(&mut client, args.save.as_deref()) {
            Ok(path) => path,
            Err(api_err) => return report_api_error(err, "run", &api_err),
        }
    } else {
        None
    };

    emit_run_result(
        out,
        err,
        args.json,
        &report,
        saved_path.as_deref(),
        has_failures,
    )
}

fn precheck_save_target(sandbox: &PathSandbox, args: &RunArgs) -> Result<(), ApiError> {
    if !args.dry_run
        && let Some(save_path) = &args.save
    {
        let _ = sandbox.resolve_write_path(save_path)?;
    }
    Ok(())
}

fn maybe_save_target(
    client: &mut rocx_api::DocxClient,
    save_path: Option<&Path>,
) -> Result<Option<std::path::PathBuf>, ApiError> {
    save_path.map(|path| client.save_as(path)).transpose()
}

fn report_has_failures(report: &ScriptRunReport) -> bool {
    report.failed > 0
        || report
            .results
            .iter()
            .any(|step| step.status == ScriptStepStatus::Failed)
}

fn emit_run_result<W: Write, E: Write>(
    out: &mut W,
    err: &mut E,
    json: bool,
    report: &ScriptRunReport,
    saved_path: Option<&Path>,
    has_failures: bool,
) -> ExitCode {
    let write_code = if json {
        write_json_line(out, err, report)
    } else {
        let line = format_run_summary(report, saved_path);
        write_output_line(out, err, &line)
    };
    if write_code != ExitCode::Success {
        return write_code;
    }
    if has_failures {
        let _ = writeln!(
            err,
            "rocx-cli run: {} of {} script step(s) failed",
            report.failed, report.total_steps
        );
        return ExitCode::DocumentOrCommand;
    }
    ExitCode::Success
}

fn format_run_summary(report: &ScriptRunReport, saved_path: Option<&Path>) -> String {
    let mode = if report.dry_run {
        "dry-run"
    } else {
        "executed"
    };
    let mut line = format!(
        "script {mode}: {total} total, {succeeded} succeeded, {failed} failed, {skipped} skipped",
        total = report.total_steps,
        succeeded = report.succeeded,
        failed = report.failed,
        skipped = report.skipped,
    );
    if let Some(path) = saved_path {
        line.push_str(&format!(" (saved to {})", path.display()));
    }
    line
}

#[cfg(test)]
mod tests;
