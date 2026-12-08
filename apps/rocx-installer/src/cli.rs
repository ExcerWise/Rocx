#![forbid(unsafe_code)]

//! Bounded command-line argument parser and headless command runner for `rocx-installer`.

use std::path::PathBuf;

use rocx_install::{
    AssociationPreset, AssociationSelection, InstallEngine, InstallError, InstallIdentity,
    InstallOptions, InstallReport, InstallScope, InstallStatus, ModifyAssociationsOptions,
    NativeBackend, PayloadSource, UninstallOptions, resolve_default_payload_source,
};
use thiserror::Error;

/// Maximum CLI arguments accepted after `argv[0]`.
pub const MAX_CLI_ARGS: usize = 64;

const GLOBAL_HELP: &str = "\
rocx-installer - Cross-platform Rocx installer and file-association manager

USAGE:
  rocx-installer                      Launch interactive GUI setup wizard
  rocx-installer <SUBCOMMAND> [OPTIONS]
  rocx-installer --help | -h
  rocx-installer --version | -V

SUBCOMMANDS:
  gui           Launch interactive GUI setup wizard
  install       Install or upgrade Rocx and optionally register document types
  associations  Configure or clear OS document-type associations
  uninstall     Remove Rocx binaries, shortcuts, PATH entry, and associations
  status        Show installation state and registered document types";

const INSTALL_HELP: &str = "\
USAGE:
  rocx-installer install [OPTIONS]

OPTIONS:
  --scope <user|system>                 Install scope (default: user)
  --dir <path>                          Custom installation directory
  --associate <none|recommended|office|all|csv>
                                        Document types to register (default: none)
  --add-to-path                         Add CLI directory to PATH
  --no-path                             Do not modify PATH
  --desktop-shortcut                    Create Desktop shortcut
  --payload <zip|dir>                   Explicit payload zip or directory
  --dry-run                             Simulate without modifying files or OS state
  --yes                                 Non-interactive confirmation
  --json                                Emit JSON report to stdout";

const ASSOCIATIONS_HELP: &str = "\
USAGE:
  rocx-installer associations (--set <spec> | --clear) [OPTIONS]

OPTIONS:
  --set <none|recommended|office|all|csv>  Document types to register
  --clear                                  Unregister all Rocx document types
  --scope <user|system>                    Target scope (default: user)
  --dir <path>                             Installation directory override
  --dry-run                                Simulate without modifying OS state
  --json                                   Emit JSON report to stdout";

const UNINSTALL_HELP: &str = "\
USAGE:
  rocx-installer uninstall [OPTIONS]

OPTIONS:
  --scope <user|system>                 Target scope (default: user)
  --dir <path>                          Installation directory override
  --purge-profile                       Also delete user templates, recovery, and settings
  --yes                                 Non-interactive confirmation
  --dry-run                             Simulate without removing files
  --json                                Emit JSON report to stdout";

const STATUS_HELP: &str = "\
USAGE:
  rocx-installer status [OPTIONS]

OPTIONS:
  --scope <user|system>                 Target scope (default: user)
  --dir <path>                          Installation directory override
  --json                                Emit JSON status to stdout";

/// Usage help topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallerHelpTopic {
    Global,
    Install,
    Associations,
    Uninstall,
    Status,
}

/// Errors produced while parsing installer CLI flags.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CliError {
    /// Unknown subcommand, unknown flag, or unexpected positional argument.
    #[error("invalid CLI argument: {0}")]
    InvalidArgument(String),
    /// Required value after a flag was missing.
    #[error("missing value for `{0}`")]
    MissingValue(&'static str),
    /// Flag value failed validation.
    #[error("invalid value for `{flag}`: {reason}")]
    InvalidValue { flag: &'static str, reason: String },
    /// Conflicting or missing required flags.
    #[error("{0}")]
    Conflict(String),
}

/// Parsed `install` subcommand options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallCliArgs {
    pub scope: InstallScope,
    pub dir: Option<PathBuf>,
    pub associations: AssociationSelection,
    pub add_to_path: bool,
    pub desktop_shortcut: bool,
    pub payload_path: Option<PathBuf>,
    pub dry_run: bool,
    pub yes: bool,
    pub json: bool,
}

/// Parsed `associations` subcommand options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociationsCliArgs {
    pub scope: InstallScope,
    pub dir: Option<PathBuf>,
    pub associations: AssociationSelection,
    pub dry_run: bool,
    pub json: bool,
}

/// Parsed `uninstall` subcommand options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallCliArgs {
    pub scope: InstallScope,
    pub dir: Option<PathBuf>,
    pub purge_profile: bool,
    pub dry_run: bool,
    pub yes: bool,
    pub json: bool,
}

/// Parsed `status` subcommand options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusCliArgs {
    pub scope: InstallScope,
    pub dir: Option<PathBuf>,
    pub json: bool,
}

/// Parsed top-level `rocx-installer` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallerCommand {
    Gui,
    Install(InstallCliArgs),
    Associations(AssociationsCliArgs),
    Uninstall(UninstallCliArgs),
    Status(StatusCliArgs),
    Help(InstallerHelpTopic),
    Version,
}

/// Returns usage text for `topic`.
#[must_use]
pub const fn help_text(topic: InstallerHelpTopic) -> &'static str {
    match topic {
        InstallerHelpTopic::Global => GLOBAL_HELP,
        InstallerHelpTopic::Install => INSTALL_HELP,
        InstallerHelpTopic::Associations => ASSOCIATIONS_HELP,
        InstallerHelpTopic::Uninstall => UNINSTALL_HELP,
        InstallerHelpTopic::Status => STATUS_HELP,
    }
}

/// Returns the version string for `rocx-installer`.
#[must_use]
pub const fn version_text() -> &'static str {
    concat!("rocx-installer ", env!("CARGO_PKG_VERSION"))
}

/// Returns usage text for `topic` tailored to `identity`.
#[must_use]
pub fn edition_help_text(identity: &InstallIdentity, topic: InstallerHelpTopic) -> String {
    let base = help_text(topic);
    if identity.edition.is_community() {
        return base.to_owned();
    }
    base.replace("rocx-installer", &identity.installer_binary_name)
        .replace("Rocx", identity.edition.display_name)
}

/// Returns the version string tailored to `identity`.
#[must_use]
pub fn edition_version_text(identity: &InstallIdentity) -> String {
    if identity.edition.is_community() {
        format!("{} {}", identity.installer_binary_name, identity.version)
    } else {
        format!(
            "{} {} ({})",
            identity.installer_binary_name, identity.version, identity.edition.id
        )
    }
}

/// Parses `rocx-installer` CLI arguments (including `argv[0]`).
pub fn parse_installer_args<I>(args: I) -> Result<InstallerCommand, CliError>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _ = iter.next();
    let mut tokens = Vec::new();
    for arg in iter {
        if tokens.len() >= MAX_CLI_ARGS {
            return Err(CliError::InvalidArgument(format!(
                "argument count exceeds limit ({MAX_CLI_ARGS})"
            )));
        }
        if arg.contains('\0') {
            return Err(CliError::InvalidArgument(
                "argument contains NUL byte".to_owned(),
            ));
        }
        tokens.push(arg);
    }

    let Some(first) = tokens.first() else {
        return Ok(InstallerCommand::Gui);
    };
    if first.starts_with("-psn_") {
        return Ok(InstallerCommand::Gui);
    }

    match first.as_str() {
        "gui" => {
            if tokens.len() > 1 {
                return Err(CliError::InvalidArgument(format!(
                    "unexpected argument `{}` after `gui`",
                    tokens[1]
                )));
            }
            Ok(InstallerCommand::Gui)
        }
        "--help" | "-h" => parse_help(&tokens[1..]),
        "--version" | "-V" => {
            if tokens.len() > 1 {
                return Err(CliError::InvalidArgument(format!(
                    "unexpected argument `{}` after `{first}`",
                    tokens[1]
                )));
            }
            Ok(InstallerCommand::Version)
        }
        "install" => parse_install(&tokens[1..]),
        "associations" => parse_associations(&tokens[1..]),
        "uninstall" => parse_uninstall(&tokens[1..]),
        "status" => parse_status(&tokens[1..]),
        unknown => Err(CliError::InvalidArgument(format!(
            "unknown subcommand `{unknown}`; run `rocx-installer --help`"
        ))),
    }
}

fn parse_help(rest: &[String]) -> Result<InstallerCommand, CliError> {
    match rest {
        [] => Ok(InstallerCommand::Help(InstallerHelpTopic::Global)),
        [sub] => match sub.as_str() {
            "install" => Ok(InstallerCommand::Help(InstallerHelpTopic::Install)),
            "associations" => Ok(InstallerCommand::Help(InstallerHelpTopic::Associations)),
            "uninstall" => Ok(InstallerCommand::Help(InstallerHelpTopic::Uninstall)),
            "status" => Ok(InstallerCommand::Help(InstallerHelpTopic::Status)),
            other => Err(CliError::InvalidArgument(format!(
                "unknown help topic `{other}`"
            ))),
        },
        [_, extra, ..] => Err(CliError::InvalidArgument(format!(
            "unexpected argument `{extra}`"
        ))),
    }
}

fn next_val(tokens: &[String], idx: &mut usize, flag: &'static str) -> Result<String, CliError> {
    let val = tokens.get(*idx).ok_or(CliError::MissingValue(flag))?;
    *idx += 1;
    if val.is_empty() {
        return Err(CliError::InvalidValue {
            flag,
            reason: "value must not be empty".to_owned(),
        });
    }
    Ok(val.clone())
}

fn parse_scope_val(raw: &str) -> Result<InstallScope, CliError> {
    InstallScope::parse_str(raw).map_err(|err| CliError::InvalidValue {
        flag: "--scope",
        reason: err.to_string(),
    })
}

fn parse_assoc_val(flag: &'static str, raw: &str) -> Result<AssociationSelection, CliError> {
    AssociationSelection::parse_cli_spec(raw)
        .map_err(|reason| CliError::InvalidValue { flag, reason })
}

fn parse_install(tokens: &[String]) -> Result<InstallerCommand, CliError> {
    let mut scope = InstallScope::User;
    let mut dir = None;
    let mut associations = AssociationSelection::from_preset(AssociationPreset::None);
    let mut add_to_path = false;
    let mut no_path = false;
    let mut desktop_shortcut = false;
    let mut payload_path = None;
    let mut dry_run = false;
    let mut yes = false;
    let mut json = false;

    let mut idx = 0usize;
    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        match arg.as_str() {
            "--help" | "-h" => return Ok(InstallerCommand::Help(InstallerHelpTopic::Install)),
            "--scope" => scope = parse_scope_val(&next_val(tokens, &mut idx, "--scope")?)?,
            "--dir" => dir = Some(PathBuf::from(next_val(tokens, &mut idx, "--dir")?)),
            "--associate" => {
                let raw = next_val(tokens, &mut idx, "--associate")?;
                associations = parse_assoc_val("--associate", &raw)?;
            }
            "--add-to-path" => add_to_path = true,
            "--no-path" => no_path = true,
            "--desktop-shortcut" => desktop_shortcut = true,
            "--payload" => {
                payload_path = Some(PathBuf::from(next_val(tokens, &mut idx, "--payload")?));
            }
            "--dry-run" => dry_run = true,
            "--yes" | "-y" => yes = true,
            "--json" => json = true,
            other => {
                return Err(CliError::InvalidArgument(format!(
                    "unknown `install` flag `{other}`"
                )));
            }
        }
    }
    if add_to_path && no_path {
        return Err(CliError::Conflict(
            "cannot combine `--add-to-path` and `--no-path`".to_owned(),
        ));
    }

    Ok(InstallerCommand::Install(InstallCliArgs {
        scope,
        dir,
        associations,
        add_to_path: add_to_path && !no_path,
        desktop_shortcut,
        payload_path,
        dry_run,
        yes,
        json,
    }))
}

fn parse_associations(tokens: &[String]) -> Result<InstallerCommand, CliError> {
    let mut scope = InstallScope::User;
    let mut dir = None;
    let mut set_spec: Option<AssociationSelection> = None;
    let mut clear = false;
    let mut dry_run = false;
    let mut json = false;

    let mut idx = 0usize;
    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        match arg.as_str() {
            "--help" | "-h" => {
                return Ok(InstallerCommand::Help(InstallerHelpTopic::Associations));
            }
            "--scope" => scope = parse_scope_val(&next_val(tokens, &mut idx, "--scope")?)?,
            "--dir" => dir = Some(PathBuf::from(next_val(tokens, &mut idx, "--dir")?)),
            "--set" => {
                let raw = next_val(tokens, &mut idx, "--set")?;
                set_spec = Some(parse_assoc_val("--set", &raw)?);
            }
            "--clear" => clear = true,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            other => {
                return Err(CliError::InvalidArgument(format!(
                    "unknown `associations` flag `{other}`"
                )));
            }
        }
    }

    let associations = match (set_spec, clear) {
        (Some(_), true) => {
            return Err(CliError::Conflict(
                "cannot combine `--set` and `--clear`".to_owned(),
            ));
        }
        (None, false) => {
            return Err(CliError::Conflict(
                "`associations` requires `--set <spec>` or `--clear`".to_owned(),
            ));
        }
        (Some(sel), false) => sel,
        (None, true) => AssociationSelection::empty(),
    };

    Ok(InstallerCommand::Associations(AssociationsCliArgs {
        scope,
        dir,
        associations,
        dry_run,
        json,
    }))
}

fn parse_uninstall(tokens: &[String]) -> Result<InstallerCommand, CliError> {
    let mut scope = InstallScope::User;
    let mut dir = None;
    let mut purge_profile = false;
    let mut dry_run = false;
    let mut yes = false;
    let mut json = false;

    let mut idx = 0usize;
    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        match arg.as_str() {
            "--help" | "-h" => return Ok(InstallerCommand::Help(InstallerHelpTopic::Uninstall)),
            "--scope" => scope = parse_scope_val(&next_val(tokens, &mut idx, "--scope")?)?,
            "--dir" => dir = Some(PathBuf::from(next_val(tokens, &mut idx, "--dir")?)),
            "--purge-profile" => purge_profile = true,
            "--dry-run" => dry_run = true,
            "--yes" | "-y" => yes = true,
            "--json" => json = true,
            other => {
                return Err(CliError::InvalidArgument(format!(
                    "unknown `uninstall` flag `{other}`"
                )));
            }
        }
    }

    Ok(InstallerCommand::Uninstall(UninstallCliArgs {
        scope,
        dir,
        purge_profile,
        dry_run,
        yes,
        json,
    }))
}

fn parse_status(tokens: &[String]) -> Result<InstallerCommand, CliError> {
    let mut scope = InstallScope::User;
    let mut dir = None;
    let mut json = false;

    let mut idx = 0usize;
    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        match arg.as_str() {
            "--help" | "-h" => return Ok(InstallerCommand::Help(InstallerHelpTopic::Status)),
            "--scope" => scope = parse_scope_val(&next_val(tokens, &mut idx, "--scope")?)?,
            "--dir" => dir = Some(PathBuf::from(next_val(tokens, &mut idx, "--dir")?)),
            "--json" => json = true,
            other => {
                return Err(CliError::InvalidArgument(format!(
                    "unknown `status` flag `{other}`"
                )));
            }
        }
    }

    Ok(InstallerCommand::Status(StatusCliArgs { scope, dir, json }))
}

/// Resolves an explicit `--payload` path or falls back to embedded/sibling payloads.
pub fn resolve_payload_source(explicit: Option<&PathBuf>) -> Result<PayloadSource, InstallError> {
    if let Some(p) = explicit {
        if p.is_dir() {
            return Ok(PayloadSource::Directory(p.clone()));
        }
        if p.is_file() {
            return Ok(PayloadSource::ZipFile(p.clone()));
        }
        return Err(InstallError::InvalidPayload(format!(
            "payload path `{}` does not exist",
            p.display()
        )));
    }
    let self_exe = std::env::current_exe().ok();
    resolve_default_payload_source(self_exe.as_deref())
}

/// Executes a parsed non-GUI installer command using `identity` and the native OS backend.
pub fn execute_cli_command_with_identity(
    identity: InstallIdentity,
    cmd: InstallerCommand,
) -> Result<(), String> {
    let engine = InstallEngine::new(identity.clone(), NativeBackend::default());
    match cmd {
        InstallerCommand::Help(topic) => {
            println!("{}", edition_help_text(&identity, topic));
            Ok(())
        }
        InstallerCommand::Version => {
            println!("{}", edition_version_text(&identity));
            Ok(())
        }
        InstallerCommand::Status(args) => {
            let status = engine
                .query_status(args.scope, args.dir.as_deref(), None)
                .map_err(|e| e.to_string())?;
            print_status(&status, args.json)
        }
        InstallerCommand::Install(args) => {
            let payload = if args.dry_run && args.payload_path.is_none() {
                resolve_payload_source(None)
                    .unwrap_or_else(|_| PayloadSource::Directory(PathBuf::new()))
            } else {
                resolve_payload_source(args.payload_path.as_ref()).map_err(|e| e.to_string())?
            };
            let report = engine
                .install(
                    &InstallOptions {
                        scope: args.scope,
                        install_dir: args.dir,
                        associations: args.associations,
                        add_to_path: args.add_to_path,
                        desktop_shortcut: args.desktop_shortcut,
                        payload,
                        dry_run: args.dry_run,
                    },
                    &mut |ev| {
                        if !args.json {
                            println!("[{}/{}] {}", ev.step, ev.total_steps, ev.message);
                        }
                    },
                )
                .map_err(|e| e.to_string())?;
            print_report(&report, args.json)
        }
        InstallerCommand::Associations(args) => {
            let report = engine
                .modify_associations(&ModifyAssociationsOptions {
                    scope: args.scope,
                    install_dir: args.dir,
                    desktop_exe_override: None,
                    associations: args.associations,
                    dry_run: args.dry_run,
                })
                .map_err(|e| e.to_string())?;
            print_report(&report, args.json)
        }
        InstallerCommand::Uninstall(args) => {
            let report = engine
                .uninstall(
                    &UninstallOptions {
                        scope: args.scope,
                        install_dir: args.dir,
                        purge_profile: args.purge_profile,
                        dry_run: args.dry_run,
                    },
                    &mut |ev| {
                        if !args.json {
                            println!("[{}/{}] {}", ev.step, ev.total_steps, ev.message);
                        }
                    },
                )
                .map_err(|e| e.to_string())?;
            print_report(&report, args.json)
        }
        InstallerCommand::Gui => Ok(()),
    }
}

/// Executes a parsed non-GUI installer command using the Community identity and native OS backend.
pub fn execute_cli_command(cmd: InstallerCommand) -> Result<(), String> {
    execute_cli_command_with_identity(InstallIdentity::community(env!("CARGO_PKG_VERSION")), cmd)
}

fn print_status(status: &InstallStatus, json: bool) -> Result<(), String> {
    if json {
        let s = serde_json::to_string_pretty(status).map_err(|e| e.to_string())?;
        println!("{s}");
    } else {
        println!(
            "platform={} scope={} installed={} dir={} formats=[{}]",
            status.platform.as_str(),
            status.scope.as_str(),
            status.installed,
            status.install_dir.display(),
            status.registered_formats.join(", ")
        );
    }
    Ok(())
}

fn print_report(report: &InstallReport, json: bool) -> Result<(), String> {
    if json {
        let s = serde_json::to_string_pretty(report).map_err(|e| e.to_string())?;
        println!("{s}");
    } else {
        println!(
            "done ({}, dry_run={}): dir={} files={} formats=[{}]",
            report.platform.as_str(),
            report.dry_run,
            report.install_dir.display(),
            report.files_affected,
            report.registered_formats.join(", ")
        );
        for note in &report.notes {
            println!("note: {note}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
}
