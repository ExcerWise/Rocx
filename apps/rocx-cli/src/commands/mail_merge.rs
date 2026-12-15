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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_api::{ApiConfig, DocxClient, PathSandbox};

    use crate::{ExitCode, execute_cli_with_edition, parse_cli_args};

    static CLI_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            let n = CLI_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rocx_mm_cli_{tag}_{}_{}",
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cli_mail_merge_single_docx_and_sandbox_rejection() {
        let dir = TempDirGuard::new("work");
        let outside = TempDirGuard::new("out");
        let template_path = dir.path().join("template.docx");
        let csv_path = dir.path().join("data.csv");
        let out_docx = dir.path().join("merged.docx");

        // Build a template docx with a MERGEFIELD
        let mut client = DocxClient::new_blank(ApiConfig::default()).unwrap();
        client
            .insert_mail_merge_field(&rocx_api::MailMergeFieldInsertParams {
                kind: "MERGEFIELD".to_owned(),
                field_name: Some("Name".to_owned()),
                ..Default::default()
            })
            .unwrap();
        client.save_as(&template_path).unwrap();

        std::fs::write(&csv_path, "Name\nAda\nGrace\n").unwrap();

        let args = [
            "rocx-cli",
            "mail-merge",
            template_path.to_str().unwrap(),
            "--data",
            csv_path.to_str().unwrap(),
            "--mode",
            "single-docx",
            "--out",
            out_docx.to_str().unwrap(),
            "--limit",
            "1",
            "--automation-confined",
            "--automation-read-root",
            dir.path().to_str().unwrap(),
            "--automation-write-root",
            dir.path().to_str().unwrap(),
            "--json",
        ]
        .into_iter()
        .map(str::to_owned);

        let cmd = parse_cli_args(args).expect("parse mail-merge args");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = execute_cli_with_edition(
            &rocx_contracts::EditionInfo::COMMUNITY,
            "0.3.0",
            cmd,
            &mut stdout,
            &mut stderr,
        );
        assert_eq!(code, ExitCode::Success, "stderr: {}", String::from_utf8_lossy(&stderr));
        let json: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(json["mergedRecords"], 1);
        assert!(out_docx.exists());

        // Escaping write sandbox must return SecurityOrAuth
        let escaped_out = outside.path().join("escape.docx");
        let bad_args = [
            "rocx-cli",
            "mail-merge",
            template_path.to_str().unwrap(),
            "--data",
            csv_path.to_str().unwrap(),
            "--mode",
            "single-docx",
            "--out",
            escaped_out.to_str().unwrap(),
            "--automation-confined",
            "--automation-read-root",
            dir.path().to_str().unwrap(),
            "--automation-write-root",
            dir.path().to_str().unwrap(),
        ]
        .into_iter()
        .map(str::to_owned);
        let bad_cmd = parse_cli_args(bad_args).unwrap();
        let mut bad_err = Vec::new();
        let bad_code = execute_cli_with_edition(
            &rocx_contracts::EditionInfo::COMMUNITY,
            "0.3.0",
            bad_cmd,
            &mut Vec::new(),
            &mut bad_err,
        );
        assert_eq!(bad_code, ExitCode::SecurityOrAuth);
        let _ = PathSandbox::unrestricted();
    }
}
