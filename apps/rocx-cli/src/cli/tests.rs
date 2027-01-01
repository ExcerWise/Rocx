use std::path::PathBuf;

use rocx_api::{ConnectOptions, ConvertFormat, MarkupViewMode, RetryTier, TemplateOpenMode};

use super::{
    CliCommand, CliError, ConvertArgs, HelpTopic, InspectArgs, InspectStory, MAX_CLI_ARGS, RunArgs,
    SandboxFlags, TargetSpec, help_text, parse_cli_args, parse_connect_target, version_text,
};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn assert_parses_help_and_version() {
    assert_eq!(
        parse_cli_args(args(&["rocx-cli", "--help"])).expect("global --help"),
        CliCommand::Help(HelpTopic::Global)
    );
    assert_eq!(
        parse_cli_args(args(&["rocx-cli", "-h"])).expect("global -h"),
        CliCommand::Help(HelpTopic::Global)
    );
    assert_eq!(
        parse_cli_args(args(&["rocx-cli", "--version"])).expect("global --version"),
        CliCommand::Version
    );
    assert_eq!(
        parse_cli_args(args(&["rocx-cli", "-V"])).expect("global -V"),
        CliCommand::Version
    );
    assert!(version_text().starts_with("rocx-cli "));

    for (sub, topic) in [
        ("convert", HelpTopic::Convert),
        ("inspect", HelpTopic::Inspect),
        ("run", HelpTopic::Run),
    ] {
        assert_eq!(
            parse_cli_args(args(&["rocx-cli", sub, "--help"])).expect("subcmd --help"),
            CliCommand::Help(topic)
        );
        assert_eq!(
            parse_cli_args(args(&["rocx-cli", sub, "-h"])).expect("subcmd -h"),
            CliCommand::Help(topic)
        );
        assert_eq!(
            parse_cli_args(args(&["rocx-cli", "--help", sub])).expect("--help subcmd"),
            CliCommand::Help(topic)
        );
        assert!(!help_text(topic).is_empty());
    }
    assert!(!help_text(HelpTopic::Global).is_empty());
    assert!(help_text(HelpTopic::Global).contains(".odt"));
    assert!(help_text(HelpTopic::Global).contains(".hwpx"));
    assert!(
        help_text(HelpTopic::Convert)
            .contains("docx|dotx|doc|md|odt|fodt|hwpx|rtf|txt|html|epub|wpd|pdf")
    );
}

fn assert_parses_convert() {
    let converted = parse_cli_args(args(&[
        "rocx-cli",
        "convert",
        "in.docx",
        "out.pdf",
        "--from",
        "docx",
        "--to",
        "pdf",
        "--markup-mode",
        "all",
        "--template-mode",
        "edit",
        "--bundled-fonts-only",
        "--automation-read-root",
        "C:\\ro",
        "--automation-write-root",
        "C:\\rw",
        "--json",
    ]))
    .expect("valid convert");
    assert_eq!(
        converted,
        CliCommand::Convert(Box::new(ConvertArgs {
            input: PathBuf::from("in.docx"),
            output: PathBuf::from("out.pdf"),
            from: Some(ConvertFormat::Docx),
            to: Some(ConvertFormat::Pdf),
            markup_mode: Some(MarkupViewMode::AllMarkup),
            template_mode: Some(TemplateOpenMode::EditTemplate),
            default_paper_size: None,
            bundled_fonts_only: true,
            sandbox: SandboxFlags {
                read_roots: vec![PathBuf::from("C:\\ro")],
                write_roots: vec![PathBuf::from("C:\\rw")],
                confined: true,
                ..SandboxFlags::default()
            },
            json: true,
        }))
    );
    if let CliCommand::Convert(cfg) = &converted {
        assert!(cfg.sandbox.to_sandbox().is_confined());
    }

    let a4_cmd = parse_cli_args(args(&[
        "rocx-cli",
        "convert",
        "in.docx",
        "out.pdf",
        "--default-paper",
        "a4",
    ]))
    .expect("default paper a4");
    assert!(matches!(
        a4_cmd,
        CliCommand::Convert(ref c) if c.default_paper_size == Some(rocx_api::PageSize::A4)
    ));
    assert!(
        parse_cli_args(args(&[
            "rocx-cli",
            "convert",
            "in.docx",
            "out.pdf",
            "--default-paper",
            "legal",
        ]))
        .is_err()
    );

    let dash_paths = parse_cli_args(args(&[
        "rocx-cli",
        "convert",
        "--",
        "--help",
        "-dash-out.md",
    ]))
    .expect("double dash paths");
    assert!(matches!(
        dash_paths,
        CliCommand::Convert(cfg)
            if cfg.input.as_os_str() == "--help"
                && cfg.output.as_os_str() == "-dash-out.md"
                && !cfg.sandbox.to_sandbox().is_confined()
    ));
}

fn assert_parses_inspect_and_run_targets() {
    let inspect_file = parse_cli_args(args(&[
        "rocx-cli",
        "inspect",
        "report.docx",
        "--summary",
        "--text",
        "--paragraphs",
        "--tables",
        "--outline",
        "--selection",
        "--story",
        "footnotes",
        "--max-chars",
        "1024",
        "--offset",
        "2",
        "--limit",
        "10",
        "--include-runs",
        "--word-count-method",
        "microsoftWord",
        "--automation-confined",
        "--json",
    ]))
    .expect("valid inspect file");
    assert_eq!(
        inspect_file,
        CliCommand::Inspect(Box::new(InspectArgs {
            target: TargetSpec::File(PathBuf::from("report.docx")),
            summary: true,
            text: true,
            paragraphs: true,
            tables: true,
            outline: true,
            selection: true,
            story: Some(InspectStory::Footnotes),
            max_chars: Some(1024),
            offset: Some(2),
            limit: Some(10),
            include_runs: true,
            word_count_method: Some(rocx_api::WordCountMethod::MicrosoftWord),
            profile_dir: None,
            locale: None,
            author: None,
            sandbox: SandboxFlags {
                read_roots: Vec::new(),
                write_roots: Vec::new(),
                confined: true,
                ..SandboxFlags::default()
            },
            json: true,
        }))
    );

    assert!(
        parse_cli_args(args(&[
            "rocx-cli",
            "inspect",
            "report.docx",
            "--word-count-method",
            "unknownMethod",
        ]))
        .is_err()
    );

    let key_hex = "0123456789abcdef".repeat(4);
    let inspect_connect_port = parse_cli_args(args(&[
        "rocx-cli",
        "inspect",
        "--connect",
        "7981",
        "--instance",
        "win-1.main",
        "--profile-dir",
        "C:\\prof",
        "--key-hex",
        &key_hex,
    ]))
    .expect("inspect --connect PORT");
    assert_eq!(
        inspect_connect_port,
        CliCommand::Inspect(Box::new(InspectArgs {
            target: TargetSpec::Connect(ConnectOptions {
                host: "127.0.0.1".to_owned(),
                port: 7981,
                instance_id: Some("win-1.main".to_owned()),
                profile_dir: Some(PathBuf::from("C:\\prof")),
                key_hex: Some(key_hex),
            }),
            profile_dir: Some(PathBuf::from("C:\\prof")),
            ..InspectArgs::default()
        }))
    );

    let inspect_connect_host = parse_cli_args(args(&[
        "rocx-cli",
        "inspect",
        "--connect",
        "localhost:8123",
    ]))
    .expect("inspect --connect localhost:PORT");
    if let CliCommand::Inspect(cfg) = inspect_connect_host {
        assert_eq!(
            cfg.target,
            TargetSpec::Connect(ConnectOptions {
                host: "localhost".to_owned(),
                port: 8123,
                ..ConnectOptions::default()
            })
        );
    } else {
        panic!("expected Inspect");
    }

    // Non-loopback host is preserved into ConnectOptions so DocxClient::connect rejects DisallowedHost -> ExitCode 3.
    let non_loopback = parse_connect_target("192.168.1.50:7981")
        .expect("non-loopback host preserved for control_target guard");
    assert_eq!(non_loopback.host, "192.168.1.50");
    assert_eq!(non_loopback.port, 7981);

    let bracketed_v6 = parse_connect_target("[::1]:7981").expect("bracketed ipv6 host preserved");
    assert_eq!(bracketed_v6.host, "::1");
    assert_eq!(bracketed_v6.port, 7981);

    let tpl_end =
        parse_cli_args(args(&["rocx-cli", "inspect", "--from-template"])).expect("tpl eof");
    assert!(matches!(
        tpl_end,
        CliCommand::Inspect(cfg) if cfg.target == TargetSpec::FromTemplate(None)
    ));

    let tpl_before_flag = parse_cli_args(args(&[
        "rocx-cli",
        "inspect",
        "--from-template",
        "--summary",
        "--json",
    ]))
    .expect("tpl followed by flag");
    assert!(matches!(
        tpl_before_flag,
        CliCommand::Inspect(cfg)
            if cfg.target == TargetSpec::FromTemplate(None) && cfg.summary && cfg.json
    ));

    let tpl_path = parse_cli_args(args(&[
        "rocx-cli",
        "inspect",
        "--from-template",
        "Letter.dotx",
        "--outline",
    ]))
    .expect("tpl path");
    assert!(matches!(
        tpl_path,
        CliCommand::Inspect(cfg) if cfg.target == TargetSpec::FromTemplate(Some(PathBuf::from("Letter.dotx"))) && cfg.outline
    ));

    let run_cmd = parse_cli_args(args(&[
        "rocx-cli",
        "run",
        "--script",
        "batch.json",
        "doc.docx",
        "--save",
        "out.docx",
        "--dry-run",
        "--continue-on-error",
        "--json",
    ]))
    .expect("valid run");
    assert_eq!(
        run_cmd,
        CliCommand::Run(Box::new(RunArgs {
            script: PathBuf::from("batch.json"),
            target: TargetSpec::File(PathBuf::from("doc.docx")),
            save: Some(PathBuf::from("out.docx")),
            template_mode: None,
            dry_run: true,
            continue_on_error: true,
            profile_dir: None,
            locale: None,
            author: None,
            sandbox: SandboxFlags::default(),
            json: true,
        }))
    );

    let run_dotx_edit = parse_cli_args(args(&[
        "rocx-cli",
        "run",
        "--script",
        "s.json",
        "--template-mode",
        "edit",
        "tpl.dotx",
        "--save",
        "out.dotx",
    ]))
    .expect("run with template-mode edit");
    assert!(matches!(
        run_dotx_edit,
        CliCommand::Run(cfg) if cfg.template_mode == Some(TemplateOpenMode::EditTemplate)
    ));
}

fn assert_rejects_bad_syntax_and_conflicts() {
    let cases: &[&[&str]] = &[
        &["rocx-cli"],
        &["rocx-cli", "bogus"],
        &["rocx-cli", "mcp"],
        &["rocx-cli", "--help", "mcp"],
        &["rocx-cli", "--help", "bogus"],
        &["rocx-cli", "--version", "extra"],
        &["rocx-cli", "inspect", "--bogus"],
        &["rocx-cli", "inspect", "-x"],
        &["rocx-cli", "inspect", "a\0b.docx"],
        &["rocx-cli", "inspect", "--story"],
        &["rocx-cli", "inspect", ""],
        &["rocx-cli", "inspect", "--from-template", ""],
        &["rocx-cli", "convert", "only_one.docx"],
        &["rocx-cli", "convert", "a", "b", "c"],
        &["rocx-cli", "run", "doc.docx"],
        &["rocx-cli", "inspect", "a.docx", "--connect", "7981"],
        &["rocx-cli", "inspect", "a.docx", "--from-template", "t.dotx"],
        &[
            "rocx-cli",
            "inspect",
            "--from-template",
            "--connect",
            "7981",
        ],
        &["rocx-cli", "inspect", "--instance", "win1"],
        &[
            "rocx-cli",
            "inspect",
            "--connect",
            "7981",
            "--key-hex",
            "bad",
        ],
        &["rocx-cli", "inspect", "--json", "--json"],
        &[
            "rocx-cli", "convert", "a", "b", "--from", "docx", "--from", "pdf",
        ],
    ];
    for case in cases {
        assert!(
            parse_cli_args(args(case)).is_err(),
            "must reject CLI args {case:?}"
        );
    }
}

fn assert_rejects_bad_connect_and_limits() {
    for bad_instance in ["../escape", "a/b", "a\\b", ".", "", "bad host"] {
        assert!(
            parse_cli_args(args(&[
                "rocx-cli",
                "inspect",
                "--connect",
                "7981",
                "--instance",
                bad_instance
            ]))
            .is_err(),
            "must reject --instance `{bad_instance}`"
        );
    }

    for bad_connect in [
        "0",
        "127.0.0.1:0",
        "notaport",
        "70000",
        ":7981",
        "127.0.0.1:",
        "::1",
    ] {
        assert!(
            parse_cli_args(args(&["rocx-cli", "inspect", "--connect", bad_connect])).is_err(),
            "must reject --connect `{bad_connect}`"
        );
    }

    let too_many_args: Vec<String> = std::iter::once("rocx-cli".to_owned())
        .chain(std::iter::once("inspect".to_owned()))
        .chain((0..=MAX_CLI_ARGS).map(|_| "--summary".to_owned()))
        .collect();
    assert!(matches!(
        parse_cli_args(too_many_args),
        Err(CliError::InvalidArgument(_))
    ));
}

fn assert_rejects_hostile_flags() {
    assert_rejects_bad_syntax_and_conflicts();
    assert_rejects_bad_connect_and_limits();
}

fn assert_parses_enum_variants() {
    for (raw, expected) in [
        ("docx", ConvertFormat::Docx),
        ("dotx", ConvertFormat::Dotx),
        ("md", ConvertFormat::Markdown),
        ("odt", ConvertFormat::Odt),
        ("pdf", ConvertFormat::Pdf),
    ] {
        let cmd = parse_cli_args(args(&[
            "rocx-cli", "convert", "a", "b", "--from", raw, "--to", raw,
        ]))
        .expect("valid format");
        assert!(matches!(
            cmd,
            CliCommand::Convert(cfg) if cfg.from == Some(expected) && cfg.to == Some(expected)
        ));
    }

    for (raw, expected) in [
        ("all", MarkupViewMode::AllMarkup),
        ("simple", MarkupViewMode::SimpleMarkup),
        ("none", MarkupViewMode::NoMarkup),
        ("original", MarkupViewMode::Original),
    ] {
        let cmd = parse_cli_args(args(&[
            "rocx-cli",
            "convert",
            "a",
            "b",
            "--markup-mode",
            raw,
        ]))
        .expect("valid markup mode");
        assert!(matches!(
            cmd,
            CliCommand::Convert(cfg) if cfg.markup_mode == Some(expected)
        ));
    }

    for (raw, expected) in [
        ("body", InspectStory::Body),
        ("headers", InspectStory::Headers),
        ("footers", InspectStory::Footers),
        ("footnotes", InspectStory::Footnotes),
        ("endnotes", InspectStory::Endnotes),
        ("all", InspectStory::All),
    ] {
        let cmd =
            parse_cli_args(args(&["rocx-cli", "inspect", "--story", raw])).expect("valid story");
        assert!(matches!(
            cmd,
            CliCommand::Inspect(cfg) if cfg.story == Some(expected)
        ));
    }
}

#[test]
fn parses_all_subcommands_connect_sandbox_and_rejects_hostile_flags() {
    assert_parses_help_and_version();
    assert_parses_convert();
    assert_parses_inspect_and_run_targets();
    assert_parses_enum_variants();
    assert_rejects_hostile_flags();
}

#[test]
fn cli_accepts_m20_formats_and_enforces_sandbox() {
    assert!(std::mem::size_of::<CliCommand>() <= 256);
    assert!(std::mem::size_of::<CliError>() <= 128);
    assert!(
        help_text(HelpTopic::Convert)
            .contains("docx|dotx|doc|md|odt|fodt|hwpx|rtf|txt|html|epub|wpd|pdf")
    );

    for (raw, expected) in [
        ("fodt", ConvertFormat::Fodt),
        ("hwpx", ConvertFormat::Hwpx),
        ("rtf", ConvertFormat::Rtf),
        ("txt", ConvertFormat::PlainText),
        ("html", ConvertFormat::Html),
        ("htm", ConvertFormat::Html),
        ("epub", ConvertFormat::Epub),
    ] {
        let cmd = parse_cli_args(args(&[
            "rocx-cli", "convert", "in.docx", "out.bin", "--from", "docx", "--to", raw,
        ]))
        .expect("parse m20 format");
        assert!(matches!(
            cmd,
            CliCommand::Convert(cfg)
                if cfg.from == Some(ConvertFormat::Docx) && cfg.to == Some(expected)
        ));

        let inbound = parse_cli_args(args(&[
            "rocx-cli", "convert", "in.bin", "out.docx", "--from", raw, "--to", "docx",
        ]))
        .expect("parse m20 inbound --from format");
        assert!(matches!(
            inbound,
            CliCommand::Convert(cfg)
                if cfg.from == Some(expected) && cfg.to == Some(ConvertFormat::Docx)
        ));
    }

    for (raw, expected) in [
        ("doc", ConvertFormat::Doc),
        ("wpd", ConvertFormat::Wpd),
        ("wp", ConvertFormat::Wpd),
    ] {
        let inbound = parse_cli_args(args(&[
            "rocx-cli", "convert", "in.bin", "out.docx", "--from", raw, "--to", "docx",
        ]))
        .expect("parse import-only --from format");
        assert!(matches!(
            inbound,
            CliCommand::Convert(cfg)
                if cfg.from == Some(expected) && cfg.to == Some(ConvertFormat::Docx)
        ));
    }

    let epub_cmd = parse_cli_args(args(&[
        "rocx-cli",
        "convert",
        "in.docx",
        "out.epub",
        "--from",
        "docx",
        "--to",
        "epub",
        "--automation-confined",
    ]))
    .expect("convert docx to epub with sandbox");
    assert!(matches!(
        epub_cmd,
        CliCommand::Convert(cfg)
            if cfg.from == Some(ConvertFormat::Docx)
                && cfg.to == Some(ConvertFormat::Epub)
                && cfg.sandbox.to_sandbox().is_confined()
    ));
}

#[test]
fn parses_sandbox_tier_and_skip_embedded_media_flags() {
    let elevated = parse_cli_args(args(&[
        "rocx-cli",
        "convert",
        "in.docx",
        "out.pdf",
        "--sandbox-tier",
        "elevated",
        "--skip-embedded-media",
    ]))
    .expect("parse elevated convert flags");
    assert!(matches!(
        elevated,
        CliCommand::Convert(cfg)
            if cfg.sandbox.sandbox_tier == RetryTier::Elevated
                && cfg.sandbox.skip_embedded_media
    ));

    let standard = parse_cli_args(args(&[
        "rocx-cli",
        "inspect",
        "in.docx",
        "--sandbox-tier",
        "standard",
    ]))
    .expect("parse standard inspect flag");
    assert!(matches!(
        standard,
        CliCommand::Inspect(cfg)
            if cfg.sandbox.sandbox_tier == RetryTier::Standard
                && !cfg.sandbox.skip_embedded_media
    ));

    assert!(matches!(
        parse_cli_args(args(&[
            "rocx-cli",
            "convert",
            "in.docx",
            "out.pdf",
            "--sandbox-tier",
            "unlimited",
        ])),
        Err(CliError::InvalidValue {
            flag: "--sandbox-tier",
            ..
        })
    ));
    assert!(matches!(
        parse_cli_args(args(&[
            "rocx-cli",
            "run",
            "--script",
            "s.json",
            "--sandbox-tier",
            "standard",
            "--sandbox-tier",
            "elevated",
        ])),
        Err(CliError::Conflict(_))
    ));
    assert!(matches!(
        parse_cli_args(args(&[
            "rocx-cli",
            "inspect",
            "--skip-embedded-media",
            "--skip-embedded-media",
        ])),
        Err(CliError::Conflict(_))
    ));
}

#[test]
fn compliance_subcommand_parses_all_actions_and_rejects_bad_flags() {
    assert_eq!(
        parse_cli_args(args(&["rocx-cli", "compliance", "--help"])).expect("compliance --help"),
        CliCommand::Help(HelpTopic::Compliance)
    );
    assert_eq!(
        parse_cli_args(args(&["rocx-cli", "--help", "compliance"])).expect("--help compliance"),
        CliCommand::Help(HelpTopic::Compliance)
    );
    assert!(matches!(
        parse_cli_args(args(&["rocx-cli", "compliance", "list", "--json"])).expect("list"),
        CliCommand::Compliance(a) if a.json && matches!(a.action, super::ComplianceAction::List)
    ));
    assert!(matches!(
        parse_cli_args(args(&[
            "rocx-cli",
            "compliance",
            "export",
            "abnt.academic-2023",
            "--out",
            "out.json"
        ]))
        .expect("export"),
        CliCommand::Compliance(a) if matches!(
            &a.action,
            super::ComplianceAction::Export { pack_id, out: Some(p) }
                if pack_id == "abnt.academic-2023" && p == &PathBuf::from("out.json")
        )
    ));
    assert!(matches!(
        parse_cli_args(args(&[
            "rocx-cli",
            "compliance",
            "validate",
            "pack.json",
            "--sample-text",
            "Hello",
            "--sample-lang",
            "en-US"
        ]))
        .expect("validate"),
        CliCommand::Compliance(a) if matches!(
            &a.action,
            super::ComplianceAction::Validate { path, sample_text: Some(t), sample_lang: Some(l) }
                if path == &PathBuf::from("pack.json") && t == "Hello" && l == "en-US"
        )
    ));
    assert!(matches!(
        parse_cli_args(args(&[
            "rocx-cli",
            "compliance",
            "check",
            "doc.docx",
            "--pack",
            "a.json",
            "--pack",
            "b.json",
            "--enable-pack",
            "abnt.academic-2023",
            "--domain",
            "layout",
            "--json"
        ]))
        .expect("check"),
        CliCommand::Compliance(a) if a.json && matches!(
            &a.action,
            super::ComplianceAction::Check { packs, enable_packs, domain: Some(rocx_api::ComplianceDomain::Layout) }
                if packs.len() == 2 && enable_packs == &["abnt.academic-2023"]
        )
    ));
}

#[test]
fn compliance_subcommand_rejects_missing_or_invalid_args() {
    assert!(parse_cli_args(args(&["rocx-cli", "compliance"])).is_err());
    assert!(parse_cli_args(args(&["rocx-cli", "compliance", "bogus"])).is_err());
    assert!(parse_cli_args(args(&["rocx-cli", "compliance", "export"])).is_err());
    assert!(parse_cli_args(args(&["rocx-cli", "compliance", "validate"])).is_err());
    assert!(
        parse_cli_args(args(&[
            "rocx-cli",
            "compliance",
            "check",
            "--domain",
            "bad"
        ]))
        .is_err()
    );
}
