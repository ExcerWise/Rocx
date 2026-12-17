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
