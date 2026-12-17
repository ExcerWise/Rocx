//! Handler for `rocx-cli mail-merge`.

use std::io::Write;

use rocx_api::{MailMergeDataSourceInput, MailMergeExecuteParams, MailMergeExecuteResult};

use crate::cli::MailMergeArgs;
use crate::commands::{
    build_api_config, build_automation_sandbox, open_target_client, report_api_error,
    with_sandbox_worker_flags, write_json_line, write_output_line,
};
use crate::exit_code::ExitCode;

/// Executes `rocx-cli mail-merge`, writing output to `out` and diagnostics to `err`.
pub fn run_mail_merge<W: Write, E: Write>(
    args: &MailMergeArgs,
    out: &mut W,
    err: &mut E,
) -> ExitCode {
    let sandbox = build_automation_sandbox(&args.sandbox);
    let api_config = match build_api_config(
        sandbox,
        args.locale,
        args.author.as_ref(),
        args.template_mode,
        args.profile_dir.clone(),
    ) {
        Ok(cfg) => with_sandbox_worker_flags(cfg, &args.sandbox),
        Err(api_err) => return report_api_error(err, "mail-merge", &api_err),
    };
    let mut client = match open_target_client(&args.target, api_config) {
        Ok(client) => client,
        Err(api_err) => return report_api_error(err, "mail-merge", &api_err),
    };

    let source = MailMergeDataSourceInput::File {
        path: args.data.clone(),
        format: args.data_format.clone(),
        delimiter: args.delimiter.clone(),
    };
    if let Err(api_err) = client.load_mail_merge_data_source(&source) {
        return report_api_error(err, "mail-merge", &api_err);
    }

    let exec_params = MailMergeExecuteParams {
        mode: args.mode,
        output_path: args.out.clone(),
        limit: args.limit,
        prefix: args.prefix.clone(),
    };
    let result = match client.execute_mail_merge(&exec_params) {
        Ok(res) => res,
        Err(api_err) => return report_api_error(err, "mail-merge", &api_err),
    };

    emit_mail_merge_result(out, err, args.json, &result)
}

fn emit_mail_merge_result<W: Write, E: Write>(
    out: &mut W,
    err: &mut E,
    json_mode: bool,
    result: &MailMergeExecuteResult,
) -> ExitCode {
    if json_mode {
        return write_json_line(out, err, result);
    }
    let summary = format!(
        "mail-merge ({}): merged {} of {} records (skipped {}) -> {} file(s)",
        result.mode,
        result.merged_records,
        result.total_records,
        result.skipped_records,
        result.output_paths.len()
    );
    write_output_line(out, err, &summary)
}

#[cfg(test)]
mod tests;
