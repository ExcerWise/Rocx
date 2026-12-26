use std::path::PathBuf;

use rocx_contracts::EditionInfo;
use rocx_install::{AssociationPreset, AssociationSelection, InstallIdentity, InstallScope};

use super::{
    CliError, InstallerCommand, InstallerHelpTopic, edition_help_text, edition_version_text,
    help_text, parse_installer_args, version_text,
};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn parses_gui_help_version_and_all_subcommands() {
    assert_eq!(
        parse_installer_args(args(&["rocx-installer"])).unwrap(),
        InstallerCommand::Gui
    );
    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "-psn_0_42"])).unwrap(),
        InstallerCommand::Gui
    );
    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "gui"])).unwrap(),
        InstallerCommand::Gui
    );
    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "--version"])).unwrap(),
        InstallerCommand::Version
    );
    assert!(version_text().starts_with("rocx-installer "));
    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "--help", "install"])).unwrap(),
        InstallerCommand::Help(InstallerHelpTopic::Install)
    );
    assert!(help_text(InstallerHelpTopic::Global).contains("associations"));

    let inst = match parse_installer_args(args(&[
        "rocx-installer",
        "install",
        "--scope",
        "system",
        "--dir",
        "/opt/rocx",
        "--associate",
        "recommended",
        "--add-to-path",
        "--desktop-shortcut",
        "--dry-run",
        "--yes",
        "--json",
    ]))
    .unwrap()
    {
        InstallerCommand::Install(v) => v,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(inst.scope, InstallScope::System);
    assert_eq!(inst.dir, Some(PathBuf::from("/opt/rocx")));
    assert_eq!(
        inst.associations,
        AssociationSelection::from_preset(AssociationPreset::Recommended)
    );
    assert!(inst.add_to_path);
    assert!(inst.desktop_shortcut);
    assert!(inst.dry_run);
    assert!(inst.yes);
    assert!(inst.json);

    let assoc_clear = match parse_installer_args(args(&[
        "rocx-installer",
        "associations",
        "--clear",
        "--json",
    ]))
    .unwrap()
    {
        InstallerCommand::Associations(v) => v,
        other => panic!("unexpected {other:?}"),
    };
    assert!(assoc_clear.associations.is_empty());
    assert!(assoc_clear.json);

    let uninst = match parse_installer_args(args(&[
        "rocx-installer",
        "uninstall",
        "--purge-profile",
        "--dry-run",
    ]))
    .unwrap()
    {
        InstallerCommand::Uninstall(v) => v,
        other => panic!("unexpected {other:?}"),
    };
    assert!(uninst.purge_profile);
    assert!(uninst.dry_run);

    assert!(matches!(
        parse_installer_args(args(&["rocx-installer", "status", "--json"])).unwrap(),
        InstallerCommand::Status(_)
    ));
}

#[test]
fn rejects_invalid_flags_and_conflicts() {
    assert!(matches!(
        parse_installer_args(args(&["rocx-installer", "unknown"])),
        Err(CliError::InvalidArgument(_))
    ));
    assert!(matches!(
        parse_installer_args(args(&[
            "rocx-installer",
            "install",
            "--add-to-path",
            "--no-path"
        ])),
        Err(CliError::Conflict(_))
    ));
    assert!(matches!(
        parse_installer_args(args(&["rocx-installer", "associations"])),
        Err(CliError::Conflict(_))
    ));
    assert!(matches!(
        parse_installer_args(args(&[
            "rocx-installer",
            "associations",
            "--set",
            "docx",
            "--clear"
        ])),
        Err(CliError::Conflict(_))
    ));
    assert!(matches!(
        parse_installer_args(args(&["rocx-installer", "install", "--scope", "bad"])),
        Err(CliError::InvalidValue {
            flag: "--scope",
            ..
        })
    ));
    assert!(matches!(
        parse_installer_args(args(&["rocx-installer", "install", "--dir"])),
        Err(CliError::MissingValue("--dir"))
    ));
}

#[test]
fn edition_helpers_format_community_and_pro_identities() {
    let community = InstallIdentity::community("0.1.0");
    assert_eq!(edition_version_text(&community), "rocx-installer 0.1.0");
    assert_eq!(
        edition_help_text(&community, InstallerHelpTopic::Global),
        help_text(InstallerHelpTopic::Global)
    );

    let mut pro = InstallIdentity::community("0.1.0");
    pro.edition = EditionInfo {
        id: "pro",
        display_name: "Rocx Pro",
        binary_name: "rocx-pro",
        cli_name: "rocx-pro-cli",
        profile_dir_name: "Rocx",
        capabilities: &["pro.core"],
    };
    pro.installer_binary_name = "rocx-pro-installer".to_owned();

    assert_eq!(edition_version_text(&pro), "rocx-pro-installer 0.1.0 (pro)");
    let pro_help = edition_help_text(&pro, InstallerHelpTopic::Global);
    assert!(pro_help.contains("rocx-pro-installer - Cross-platform Rocx Pro installer"));
    assert!(!pro_help.contains("rocx-installer"));
}

#[test]
fn cli_parser_covers_subcommand_help_arg_cap_and_payload_flags() {
    for (sub, topic) in [
        ("install", InstallerHelpTopic::Install),
        ("associations", InstallerHelpTopic::Associations),
        ("uninstall", InstallerHelpTopic::Uninstall),
        ("status", InstallerHelpTopic::Status),
    ] {
        assert_eq!(
            parse_installer_args(args(&["rocx-installer", sub, "--help"])).unwrap(),
            InstallerCommand::Help(topic)
        );
        assert!(help_text(topic).contains("USAGE:"));
        assert!(matches!(
            parse_installer_args(args(&["rocx-installer", sub, "--unknown-flag"])),
            Err(CliError::InvalidArgument(_))
        ));
    }

    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "-V"])).unwrap(),
        InstallerCommand::Version
    );
    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "-h", "associations"])).unwrap(),
        InstallerCommand::Help(InstallerHelpTopic::Associations)
    );
    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "--help", "uninstall"])).unwrap(),
        InstallerCommand::Help(InstallerHelpTopic::Uninstall)
    );
    assert_eq!(
        parse_installer_args(args(&["rocx-installer", "--help", "status"])).unwrap(),
        InstallerCommand::Help(InstallerHelpTopic::Status)
    );
    assert!(matches!(
        parse_installer_args(args(&["rocx-installer", "--help", "other"])),
        Err(CliError::InvalidArgument(_))
    ));

    // Exceeding MAX_CLI_ARGS is rejected cleanly.
    let mut too_many = vec!["rocx-installer".to_owned(), "status".to_owned()];
    too_many.extend((0..super::MAX_CLI_ARGS + 2).map(|_| "--json".to_owned()));
    assert!(matches!(
        parse_installer_args(too_many),
        Err(CliError::InvalidArgument(_))
    ));

    // `--payload`, `--no-path`, `--dir`, `--scope` on all subcommands.
    let inst = match parse_installer_args(args(&[
        "rocx-installer",
        "install",
        "--no-path",
        "--payload",
        "bundle.zip",
    ]))
    .unwrap()
    {
        InstallerCommand::Install(v) => v,
        other => panic!("unexpected {other:?}"),
    };
    assert!(!inst.add_to_path);
    assert_eq!(inst.payload_path, Some(PathBuf::from("bundle.zip")));

    let assoc = match parse_installer_args(args(&[
        "rocx-installer",
        "associations",
        "--set",
        "docx,rtf",
        "--scope",
        "user",
        "--dir",
        "/tmp/rocx",
        "--dry-run",
    ]))
    .unwrap()
    {
        InstallerCommand::Associations(v) => v,
        other => panic!("unexpected {other:?}"),
    };
    assert!(assoc.dry_run);
    assert_eq!(assoc.dir, Some(PathBuf::from("/tmp/rocx")));

    let uninst = match parse_installer_args(args(&[
        "rocx-installer",
        "uninstall",
        "--scope",
        "user",
        "--dir",
        "/tmp/rocx",
        "--yes",
        "--json",
    ]))
    .unwrap()
    {
        InstallerCommand::Uninstall(v) => v,
        other => panic!("unexpected {other:?}"),
    };
    assert!(uninst.yes && uninst.json);

    let st = match parse_installer_args(args(&[
        "rocx-installer",
        "status",
        "--scope",
        "user",
        "--dir",
        "/tmp/rocx",
    ]))
    .unwrap()
    {
        InstallerCommand::Status(v) => v,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(st.dir, Some(PathBuf::from("/tmp/rocx")));
}

#[test]
fn resolve_payload_source_and_dry_run_cli_commands_succeed_without_mutating_os() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_install::PayloadSource;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-installer-cli-test-{nanos}"));
    let payload_dir = root.join("payload");
    let install_dir = root.join("install");
    std::fs::create_dir_all(&payload_dir).unwrap();
    let payload_zip = root.join("bundle.zip");
    std::fs::write(&payload_zip, b"not-a-zip-for-dry-run-probe").unwrap();

    assert_eq!(
        super::resolve_payload_source(Some(&payload_dir)).unwrap(),
        PayloadSource::Directory(payload_dir.clone())
    );
    assert_eq!(
        super::resolve_payload_source(Some(&payload_zip)).unwrap(),
        PayloadSource::ZipFile(payload_zip.clone())
    );
    assert!(super::resolve_payload_source(Some(&root.join("missing.zip"))).is_err());

    // Execute all non-mutating commands (Help, Version, Gui, Status, dry-run Install/Associations/Uninstall).
    for cmd in [
        InstallerCommand::Help(InstallerHelpTopic::Global),
        InstallerCommand::Version,
        InstallerCommand::Gui,
        InstallerCommand::Status(super::StatusCliArgs {
            scope: InstallScope::User,
            dir: Some(install_dir.clone()),
            json: false,
        }),
        InstallerCommand::Status(super::StatusCliArgs {
            scope: InstallScope::User,
            dir: Some(install_dir.clone()),
            json: true,
        }),
        InstallerCommand::Install(super::InstallCliArgs {
            scope: InstallScope::User,
            dir: Some(install_dir.clone()),
            associations: AssociationSelection::empty(),
            add_to_path: false,
            desktop_shortcut: false,
            payload_path: Some(payload_dir.clone()),
            dry_run: true,
            yes: true,
            json: false,
        }),
        InstallerCommand::Install(super::InstallCliArgs {
            scope: InstallScope::User,
            dir: Some(install_dir.clone()),
            associations: AssociationSelection::empty(),
            add_to_path: false,
            desktop_shortcut: false,
            payload_path: None,
            dry_run: true,
            yes: true,
            json: true,
        }),
        InstallerCommand::Associations(super::AssociationsCliArgs {
            scope: InstallScope::User,
            dir: Some(install_dir.clone()),
            associations: AssociationSelection::empty(),
            dry_run: true,
            json: false,
        }),
        InstallerCommand::Uninstall(super::UninstallCliArgs {
            scope: InstallScope::User,
            dir: Some(install_dir.clone()),
            purge_profile: false,
            dry_run: true,
            yes: true,
            json: true,
        }),
    ] {
        super::execute_cli_command(cmd).expect("dry-run / read-only command succeeds");
    }

    let _ = std::fs::remove_dir_all(&root);
}
