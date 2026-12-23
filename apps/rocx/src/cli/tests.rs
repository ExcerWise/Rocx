use std::path::PathBuf;

use rocx_commands::ChromeMode;
use rocx_i18n::Locale;

use super::{CliArgs, CliError, parse_cli_args};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn parses_valid_desktop_cli_flags_and_rejects_bad_ports_and_traversal_ids() {
    let parsed = parse_cli_args(args(&[
        "rocx",
        "report.docx",
        "--chrome-mode",
        "classic",
        "--locale",
        "ar",
        "--profile-dir",
        "C:\\tmp\\profile",
        "--control",
        "7981",
        "--control-instance",
        "win-1.main",
        "--automation-read-root",
        "C:\\tmp\\ro",
        "--automation-write-root",
        "C:\\tmp\\rw",
        "--smoke-exit-ms",
        "1200",
    ]))
    .expect("valid desktop args");

    assert_eq!(
        parsed,
        CliArgs {
            open_path: Some(PathBuf::from("report.docx")),
            extra_open_paths: Vec::new(),
            new_from_template: None,
            open_as_copy: None,
            edit_template: false,
            chrome_mode: Some(ChromeMode::ClassicMenus),
            locale: Some(Locale::Ar),
            profile_dir: Some(PathBuf::from("C:\\tmp\\profile").into_boxed_path()),
            workspace: None,
            control_port: Some(7981),
            control_instance: Some("win-1.main".to_owned()),
            automation_read_roots: vec![PathBuf::from("C:\\tmp\\ro")],
            automation_write_roots: vec![PathBuf::from("C:\\tmp\\rw")],
            automation_confined: true,
            smoke_exit_ms: Some(1200),
            headless_probe: false,
            no_splash: false,
            no_start_screen: false,
            no_onboarding: false,
            no_update_check: false,
        }
    );

    let confined_empty =
        parse_cli_args(args(&["rocx", "--automation-confined"])).expect("confined flag");
    assert!(confined_empty.automation_confined);
    assert!(confined_empty.automation_read_roots.is_empty());
    assert!(confined_empty.automation_write_roots.is_empty());

    let multi_roots = parse_cli_args(args(&[
        "rocx",
        "--automation-read-root",
        "C:\\ro1",
        "--automation-read-root",
        "C:\\ro2",
        "--automation-write-root",
        "C:\\rw1",
        "--edit-template",
        "--",
        "--leading-dash.dotx",
    ]))
    .expect("multi roots + double-dash path");
    assert!(multi_roots.automation_confined);
    assert_eq!(
        multi_roots.automation_read_roots,
        vec![PathBuf::from("C:\\ro1"), PathBuf::from("C:\\ro2")]
    );
    assert_eq!(
        multi_roots.automation_write_roots,
        vec![PathBuf::from("C:\\rw1")]
    );
    assert!(multi_roots.edit_template);
    assert_eq!(
        multi_roots.open_path,
        Some(PathBuf::from("--leading-dash.dotx"))
    );

    let tpl = parse_cli_args(args(&[
        "rocx",
        "--new-from-template",
        "Letter.dotx",
        "--headless-probe",
    ]))
    .expect("template + probe flags");
    assert_eq!(tpl.new_from_template, Some(PathBuf::from("Letter.dotx")));
    assert!(tpl.headless_probe);

    // Reject invalid ports, traversal instance IDs, unknown flags, and dual open sources.
    assert!(matches!(
        parse_cli_args(args(&["rocx", "--control", "not-a-port"])),
        Err(CliError::InvalidValue {
            flag: "--control",
            ..
        })
    ));
    assert!(matches!(
        parse_cli_args(args(&["rocx", "--control", "70000"])),
        Err(CliError::InvalidValue {
            flag: "--control",
            ..
        })
    ));
    for bad_instance in ["../escape", "a/b", "a\\b", ".", "", "bad host"] {
        assert!(
            matches!(
                parse_cli_args(args(&["rocx", "--control-instance", bad_instance])),
                Err(CliError::InvalidValue {
                    flag: "--control-instance",
                    ..
                })
            ),
            "must reject traversal/unsafe instance `{bad_instance}`"
        );
    }
    assert!(parse_cli_args(args(&["rocx", "--unknown-flag"])).is_err());
    assert!(parse_cli_args(args(&["rocx", "a.docx", "--new-from-template", "b.dotx"])).is_err());
    let copy = parse_cli_args(args(&["rocx", "--open-as-copy", "Copy Source.docx"]))
        .expect("parse --open-as-copy");
    assert_eq!(copy.open_as_copy, Some(PathBuf::from("Copy Source.docx")));
    assert!(parse_cli_args(args(&["rocx", "a.docx", "--open-as-copy", "b.docx"])).is_err());
    assert!(
        parse_cli_args(args(&[
            "rocx",
            "--new-from-template",
            "a.dotx",
            "--open-as-copy",
            "b.docx"
        ]))
        .is_err()
    );
    assert!(
        parse_cli_args(args(&[
            "rocx",
            "--edit-template",
            "--open-as-copy",
            "b.dotx"
        ]))
        .is_err()
    );
}

#[test]
fn no_splash_and_automated_flags_govern_should_show_splash() {
    let interactive = CliArgs::default();
    assert!(!interactive.no_splash);
    assert!(interactive.should_show_splash());

    let no_splash = parse_cli_args(args(&["rocx", "--no-splash"])).expect("parse --no-splash");
    assert!(no_splash.no_splash);
    assert!(!no_splash.should_show_splash());

    let probe =
        parse_cli_args(args(&["rocx", "--headless-probe"])).expect("parse --headless-probe");
    assert!(!probe.should_show_splash());

    let smoke =
        parse_cli_args(args(&["rocx", "--smoke-exit-ms", "150"])).expect("parse --smoke-exit-ms");
    assert!(!smoke.should_show_splash());

    let no_start =
        parse_cli_args(args(&["rocx", "--no-start-screen"])).expect("parse --no-start-screen");
    assert!(no_start.no_start_screen);

    assert!(interactive.should_check_updates_on_startup());
    assert!(!probe.should_check_updates_on_startup());
    assert!(!smoke.should_check_updates_on_startup());
    let no_update =
        parse_cli_args(args(&["rocx", "--no-update-check"])).expect("parse --no-update-check");
    assert!(no_update.no_update_check);
    assert!(!no_update.should_check_updates_on_startup());
    let controlled = parse_cli_args(args(&["rocx", "--control", "7981"])).expect("parse --control");
    assert!(!controlled.should_check_updates_on_startup());
}

#[test]
fn ignores_macos_psn_decodes_file_uris_and_supports_multi_file_launch() {
    let parsed = parse_cli_args(args(&[
        "rocx",
        "-psn_0_123456",
        "file:///tmp/First%20Doc.docx",
        "file://localhost/C:/Users/Jane%20Doe/Report.odt",
        "third.md",
    ]))
    .expect("parse psn + file uris + multi paths");

    assert_eq!(parsed.open_path, Some(PathBuf::from("/tmp/First Doc.docx")));
    assert_eq!(
        parsed.extra_open_paths,
        vec![
            PathBuf::from("C:/Users/Jane Doe/Report.odt"),
            PathBuf::from("third.md"),
        ]
    );

    assert_eq!(
        super::decode_file_uri("file://fileserver/docs/spec%20v1.docx"),
        Some(PathBuf::from("\\\\fileserver\\docs\\spec v1.docx"))
    );
    assert_eq!(super::decode_file_uri("https://example.com/a.docx"), None);
    assert_eq!(super::decode_file_uri("file:///bad%00path.docx"), None);
    assert!(parse_cli_args(args(&["rocx", "file:///bad%ZZ.docx"])).is_err());
    assert!(std::mem::size_of::<CliArgs>() <= 320);
}

#[test]
fn parses_workspace_flag_and_positional_workspace_file() {
    let flagged = parse_cli_args(args(&[
        "rocx",
        "--workspace",
        "client.workspace",
        "doc.docx",
    ]))
    .expect("parse --workspace with doc");
    assert_eq!(
        flagged.workspace,
        Some(PathBuf::from("client.workspace").into_boxed_path())
    );
    assert_eq!(flagged.open_path, Some(PathBuf::from("doc.docx")));

    let positional =
        parse_cli_args(args(&["rocx", "Legal.WORKSPACE"])).expect("parse positional .workspace");
    assert_eq!(
        positional.workspace,
        Some(PathBuf::from("Legal.WORKSPACE").into_boxed_path())
    );
    assert_eq!(positional.open_path, None);

    let with_doc = parse_cli_args(args(&["rocx", "ws.workspace", "brief.docx"]))
        .expect("parse positional .workspace + doc");
    assert_eq!(
        with_doc.workspace,
        Some(PathBuf::from("ws.workspace").into_boxed_path())
    );
    assert_eq!(with_doc.open_path, Some(PathBuf::from("brief.docx")));
    assert!(with_doc.extra_open_paths.is_empty());
}
