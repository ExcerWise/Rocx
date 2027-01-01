//! Handler for `rocx-cli compliance` (`list`, `export`, `validate`, `check`).

use std::io::Write;
use std::path::{Path, PathBuf};

use rocx_api::{ComplianceDomain, DocxClient};
use serde_json::{Map, Value, json};

use crate::cli::{ComplianceAction, ComplianceArgs};
use crate::commands::{
    build_api_config, build_automation_sandbox, open_target_client, report_api_error,
    with_sandbox_worker_flags, write_json_line, write_output_line,
};
use crate::exit_code::ExitCode;

/// Executes `rocx-cli compliance`, writing output to `out` and diagnostics to `err`.
pub fn run_compliance<W: Write, E: Write>(
    args: &ComplianceArgs,
    out: &mut W,
    err: &mut E,
) -> ExitCode {
    let sandbox = build_automation_sandbox(&args.sandbox);
    let api_config = match build_api_config(sandbox, args.locale, args.author.as_ref(), None, None)
    {
        Ok(cfg) => with_sandbox_worker_flags(cfg, &args.sandbox),
        Err(api_err) => return report_api_error(err, "compliance", &api_err),
    };
    let mut client = match open_target_client(&args.target, api_config) {
        Ok(client) => client,
        Err(api_err) => return report_api_error(err, "compliance", &api_err),
    };

    match &args.action {
        ComplianceAction::List => run_list(&mut client, args.json, out, err),
        ComplianceAction::Export { pack_id, out: dest } => {
            run_export(&mut client, pack_id, dest.as_deref(), args.json, out, err)
        }
        ComplianceAction::Validate {
            path,
            sample_text,
            sample_lang,
        } => run_validate(
            &mut client,
            path,
            sample_text.as_deref(),
            sample_lang.as_deref(),
            args.json,
            out,
            err,
        ),
        ComplianceAction::Check {
            packs,
            enable_packs,
            domain,
        } => run_check(
            &mut client,
            packs,
            enable_packs,
            *domain,
            args.json,
            out,
            err,
        ),
    }
}

fn run_list<W: Write, E: Write>(
    client: &mut DocxClient,
    json_mode: bool,
    out: &mut W,
    err: &mut E,
) -> ExitCode {
    let packs = match client.list_compliance_packs() {
        Ok(packs) => packs,
        Err(api_err) => return report_api_error(err, "compliance list", &api_err),
    };
    if json_mode {
        return write_json_line(out, err, &json!({ "packs": packs }));
    }
    for pack in &packs {
        let state = if pack.enabled { "enabled" } else { "disabled" };
        let lock = if pack.locked { " [locked]" } else { "" };
        let line = format!(
            "{}  {}  {:?}  {} rules  {}{}",
            pack.id, pack.language, pack.source, pack.rule_count, state, lock
        );
        if write_output_line(out, err, &line) != ExitCode::Success {
            return ExitCode::IoOrConnection;
        }
    }
    ExitCode::Success
}

fn run_export<W: Write, E: Write>(
    client: &mut DocxClient,
    pack_id: &str,
    dest: Option<&Path>,
    json_mode: bool,
    out: &mut W,
    err: &mut E,
) -> ExitCode {
    let outcome = match client.export_compliance_pack(pack_id, dest) {
        Ok(outcome) => outcome,
        Err(api_err) => return report_api_error(err, "compliance export", &api_err),
    };
    if json_mode {
        return write_json_line(out, err, &outcome.data);
    }
    if let Some(written) = outcome.data["writtenPath"].as_str() {
        return write_output_line(out, err, written);
    }
    let text = outcome.data["json"].as_str().unwrap_or("");
    write_output_line(out, err, text)
}

fn run_validate<W: Write, E: Write>(
    client: &mut DocxClient,
    path: &Path,
    sample_text: Option<&str>,
    sample_lang: Option<&str>,
    json_mode: bool,
    out: &mut W,
    err: &mut E,
) -> ExitCode {
    let mut map = Map::new();
    map.insert("path".to_owned(), json!(path.to_string_lossy()));
    if let Some(text) = sample_text {
        map.insert("sampleText".to_owned(), json!(text));
    }
    if let Some(lang) = sample_lang {
        map.insert("sampleLanguage".to_owned(), json!(lang));
    }
    let outcome = match client.execute_json("proof.validateCompliancePack", Value::Object(map)) {
        Ok(outcome) => outcome,
        Err(api_err) => return report_api_error(err, "compliance validate", &api_err),
    };
    if json_mode {
        return write_json_line(out, err, &outcome.data);
    }
    let pack_id = outcome.data["pack"]["id"].as_str().unwrap_or("?");
    let rule_count = outcome.data["pack"]["ruleCount"].as_u64().unwrap_or(0);
    let warning_count = outcome.data["warnings"].as_array().map_or(0, Vec::len);
    let span_count = outcome.data["sampleSpans"].as_array().map_or(0, Vec::len);
    let line = format!(
        "valid: {pack_id} ({rule_count} rules, {warning_count} warnings, {span_count} sample spans)"
    );
    write_output_line(out, err, &line)
}

fn run_check<W: Write, E: Write>(
    client: &mut DocxClient,
    packs: &[PathBuf],
    enable_packs: &[String],
    domain: Option<ComplianceDomain>,
    json_mode: bool,
    out: &mut W,
    err: &mut E,
) -> ExitCode {
    for pack_path in packs {
        if let Err(api_err) = client.install_compliance_pack(pack_path) {
            return report_api_error(err, "compliance check", &api_err);
        }
    }
    if !enable_packs.is_empty() {
        let mut cfg = match client.get_compliance_config(None) {
            Ok(info) => info.config,
            Err(api_err) => return report_api_error(err, "compliance check", &api_err),
        };
        for id in enable_packs {
            cfg.disabled_packs.remove(id);
            cfg.enabled_packs.insert(id.clone());
        }
        if let Err(api_err) = client.set_compliance_config(&cfg) {
            return report_api_error(err, "compliance check", &api_err);
        }
    }
    let report = match client.check_compliance(domain, None) {
        Ok(report) => report,
        Err(api_err) => return report_api_error(err, "compliance check", &api_err),
    };
    if json_mode {
        return write_json_line(out, err, &report);
    }
    let summary = format!(
        "total={} writing={} orthography={} typography={} layout={} structure={} ignored={}",
        report.summary.total,
        report.summary.writing,
        report.summary.orthography,
        report.summary.typography,
        report.summary.layout,
        report.summary.structure,
        report.summary.ignored_count
    );
    if write_output_line(out, err, &summary) != ExitCode::Success {
        return ExitCode::IoOrConnection;
    }
    for issue in &report.issues {
        let line = format!(
            "[{}] {} (p{} {}..{}): {}",
            issue.domain.as_str(),
            issue.rule_id,
            issue.paragraph_id.0,
            issue.utf16_start,
            issue.utf16_end,
            issue.message
        );
        if write_output_line(out, err, &line) != ExitCode::Success {
            return ExitCode::IoOrConnection;
        }
    }
    ExitCode::Success
}
