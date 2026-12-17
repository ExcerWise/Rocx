use super::{
    CliCommand, ExitCode, HelpTopic, execute_cli, run_args_with_io, run_args_with_writers,
};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn run_args_handles_help_version_and_parse_errors_deterministically() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run_args_with_writers(args(&["rocx-cli", "--help"]), &mut out, &mut err);
    assert_eq!(code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).contains("SUBCOMMANDS:"));
    assert!(err.is_empty());

    out.clear();
    err.clear();
    let ver_code = run_args_with_writers(args(&["rocx-cli", "-V"]), &mut out, &mut err);
    assert_eq!(ver_code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).contains("rocx-cli "));
    assert!(err.is_empty());

    out.clear();
    err.clear();
    let bad_code = run_args_with_writers(args(&["rocx-cli", "--bogus"]), &mut out, &mut err);
    assert_eq!(bad_code, ExitCode::BadRequest);
    assert!(out.is_empty());
    assert!(String::from_utf8_lossy(&err).contains("rocx-cli:"));

    out.clear();
    err.clear();
    let help_cmd_code = execute_cli(CliCommand::Help(HelpTopic::Inspect), &mut out, &mut err);
    assert_eq!(help_cmd_code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).contains("rocx-cli inspect"));

    out.clear();
    err.clear();
    let inspect_blank = run_args_with_io(
        args(&["rocx-cli", "inspect", "--summary", "--json"]),
        &mut out,
        &mut err,
    );
    assert_eq!(inspect_blank, ExitCode::Success);
    assert!(err.is_empty());
    assert!(String::from_utf8_lossy(&out).contains("\"summary\""));
}

#[test]
fn edition_wrappers_format_pro_version_help_and_errors() {
    use rocx_contracts::EditionInfo;

    const PRO: EditionInfo = EditionInfo {
        id: "pro",
        display_name: "Rocx Pro",
        binary_name: "rocx-pro",
        cli_name: "rocx-pro-cli",
        profile_dir_name: "Rocx",
        capabilities: &["pro.core"],
    };

    assert_eq!(
        super::edition_version_text(&EditionInfo::COMMUNITY, "0.1.0"),
        "rocx-cli 0.1.0"
    );
    assert_eq!(
        super::edition_version_text(&PRO, "1.4.0"),
        "rocx-pro-cli 1.4.0 (pro)"
    );

    let global_help = super::edition_help_text(&PRO, HelpTopic::Global);
    assert!(global_help.contains("rocx-pro-cli - Rocx Pro headless"));
    assert!(!global_help.contains("rocx-cli"));
    assert!(super::edition_help_text(&PRO, HelpTopic::Inspect).contains("rocx-pro-cli inspect"));
    assert_eq!(
        super::edition_help_text(&EditionInfo::COMMUNITY, HelpTopic::Global),
        super::help_text(HelpTopic::Global)
    );

    let mut out = Vec::new();
    let mut err = Vec::new();
    let ver_code = super::run_args_with_edition(
        &PRO,
        "1.4.0",
        args(&["rocx-pro-cli", "--version"]),
        &mut out,
        &mut err,
    );
    assert_eq!(ver_code, ExitCode::Success);
    assert_eq!(
        String::from_utf8_lossy(&out).trim(),
        "rocx-pro-cli 1.4.0 (pro)"
    );
    assert!(err.is_empty());

    out.clear();
    let help_code = super::run_args_with_edition(
        &PRO,
        "1.4.0",
        args(&["rocx-pro-cli", "--help"]),
        &mut out,
        &mut err,
    );
    assert_eq!(help_code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).contains("rocx-pro-cli"));

    out.clear();
    let bad_code = super::run_args_with_edition(
        &PRO,
        "1.4.0",
        args(&["rocx-pro-cli", "--bogus"]),
        &mut out,
        &mut err,
    );
    assert_eq!(bad_code, ExitCode::BadRequest);
    assert!(String::from_utf8_lossy(&err).starts_with("rocx-pro-cli:"));
}

#[test]
fn cli_runtime_hooks_thread_format_registry_and_font_configurator_to_convert() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_api::FormatRegistry;
    use rocx_contracts::EditionInfo;

    use super::CliRuntimeHooks;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx_cli_hooks_{nanos}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let md_path = dir.join("in.md");
    let pdf_path = dir.join("out.pdf");
    std::fs::write(&md_path, b"# CLI Hooks\n\nTest.\n").expect("write md");

    let called = Arc::new(AtomicBool::new(false));
    let called_flag = Arc::clone(&called);
    let hooks = CliRuntimeHooks {
        format_registry: Arc::new(FormatRegistry::with_builtin_codecs()),
        font_configurator: Some(Arc::new(move |_fonts| {
            called_flag.store(true, Ordering::SeqCst);
        })),
    };

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = super::run_args_with_edition_and_hooks(
        &EditionInfo::COMMUNITY,
        "0.1.0",
        &hooks,
        args(&[
            "rocx-cli",
            "convert",
            &md_path.to_string_lossy(),
            &pdf_path.to_string_lossy(),
            "--bundled-fonts-only",
            "--automation-read-root",
            &dir.to_string_lossy(),
            "--automation-write-root",
            &dir.to_string_lossy(),
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(
        code,
        ExitCode::Success,
        "stderr: {}",
        String::from_utf8_lossy(&err)
    );
    assert!(called.load(Ordering::SeqCst));
    assert!(pdf_path.exists());

    let _ = std::fs::remove_dir_all(&dir);
}
