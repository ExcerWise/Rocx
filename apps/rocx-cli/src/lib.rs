#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Layer 7 headless and live-window automation CLI for `Rocx`.

pub mod cli;
pub mod commands;
pub mod exit_code;

use std::fmt;
use std::io::Write;
use std::sync::Arc;

use rocx_api::{FontRegistry, FormatRegistry};
use rocx_contracts::EditionInfo;

pub use cli::{
    CliCommand, CliError, ConvertArgs, HelpTopic, InspectArgs, InspectStory, MAX_CLI_ARGS,
    MAX_CONTROL_INSTANCE_LEN, MailMergeArgs, RunArgs, SandboxFlags, TargetSpec, help_text,
    parse_cli_args, parse_connect_target, validate_control_instance_id, version_text,
};
pub use exit_code::{
    ExitCode, map_api_error, map_cli_error, map_command_error, map_control_key_error,
};

/// Formats the `--version` banner string for `edition` and `version`.
#[must_use]
pub fn edition_version_text(edition: &EditionInfo, version: &str) -> String {
    edition.version_banner(version)
}

/// Formats usage help text for `topic` tailored to `edition`.
#[must_use]
pub fn edition_help_text(edition: &EditionInfo, topic: HelpTopic) -> String {
    let base = help_text(topic);
    if edition.is_community() {
        return base.to_owned();
    }
    base.replace("rocx-cli", edition.cli_name)
        .replace("Rocx ", &format!("{} ", edition.display_name))
}

/// Callback configuring a [`FontRegistry`] prior to PDF layout.
pub type FontConfigurator = Arc<dyn Fn(&mut FontRegistry) + Send + Sync>;

/// Runtime extension hooks supplied to CLI execution (`rocx-cli` and derivative editions).
#[derive(Clone)]
pub struct CliRuntimeHooks {
    /// Format registry supplying importers and exporters for `convert`.
    pub format_registry: Arc<FormatRegistry>,
    /// Optional font configurator invoked prior to PDF layout.
    pub font_configurator: Option<FontConfigurator>,
}

impl Default for CliRuntimeHooks {
    fn default() -> Self {
        Self {
            format_registry: Arc::new(FormatRegistry::with_builtin_codecs()),
            font_configurator: None,
        }
    }
}

impl fmt::Debug for CliRuntimeHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CliRuntimeHooks")
            .field("format_registry", &self.format_registry)
            .field("has_font_configurator", &self.font_configurator.is_some())
            .finish()
    }
}

/// Executes a parsed [`CliCommand`] with edition-specific help/version formatting.
#[must_use]
pub fn execute_cli_with_edition<W: Write, E: Write>(
    edition: &EditionInfo,
    version: &str,
    cmd: CliCommand,
    out: W,
    err: E,
) -> ExitCode {
    execute_cli_with_edition_and_hooks(
        edition,
        version,
        &CliRuntimeHooks::default(),
        cmd,
        out,
        err,
    )
}

/// Executes a parsed [`CliCommand`] with edition metadata and caller-supplied [`CliRuntimeHooks`].
#[must_use]
pub fn execute_cli_with_edition_and_hooks<W: Write, E: Write>(
    edition: &EditionInfo,
    version: &str,
    hooks: &CliRuntimeHooks,
    cmd: CliCommand,
    mut out: W,
    mut err: E,
) -> ExitCode {
    match cmd {
        CliCommand::Help(topic) => {
            let text = edition_help_text(edition, topic);
            if writeln!(out, "{text}").is_err() || out.flush().is_err() {
                let _ = writeln!(err, "{}: failed to write help output", edition.cli_name);
                return ExitCode::IoOrConnection;
            }
            ExitCode::Success
        }
        CliCommand::Version => {
            let text = edition_version_text(edition, version);
            if writeln!(out, "{text}").is_err() || out.flush().is_err() {
                let _ = writeln!(err, "{}: failed to write version output", edition.cli_name);
                return ExitCode::IoOrConnection;
            }
            ExitCode::Success
        }
        CliCommand::Convert(args) => {
            commands::convert::run_convert_with_hooks(&args, hooks, &mut out, &mut err)
        }
        CliCommand::Inspect(args) => commands::inspect::run_inspect(&args, &mut out, &mut err),
        CliCommand::MailMerge(args) => {
            commands::mail_merge::run_mail_merge(&args, &mut out, &mut err)
        }
        CliCommand::Run(args) => commands::run::run_batch(&args, &mut out, &mut err),
    }
}

/// Parses and executes `args` with edition-specific branding and version metadata.
#[must_use]
pub fn run_args_with_edition<I, W, E>(
    edition: &EditionInfo,
    version: &str,
    args: I,
    out: W,
    err: E,
) -> ExitCode
where
    I: IntoIterator<Item = String>,
    W: Write,
    E: Write,
{
    run_args_with_edition_and_hooks(edition, version, &CliRuntimeHooks::default(), args, out, err)
}

/// Parses and executes `args` with edition metadata and caller-supplied [`CliRuntimeHooks`].
#[must_use]
pub fn run_args_with_edition_and_hooks<I, W, E>(
    edition: &EditionInfo,
    version: &str,
    hooks: &CliRuntimeHooks,
    args: I,
    out: W,
    mut err: E,
) -> ExitCode
where
    I: IntoIterator<Item = String>,
    W: Write,
    E: Write,
{
    match parse_cli_args(args) {
        Ok(cmd) => execute_cli_with_edition_and_hooks(edition, version, hooks, cmd, out, err),
        Err(cli_err) => {
            let _ = writeln!(err, "{}: {cli_err}", edition.cli_name);
            map_cli_error(&cli_err)
        }
    }
}

/// Installs the CLI crash reporter panic hook for `edition` and `version`.
pub fn install_cli_crash_reporter(edition: &EditionInfo, version: &str) {
    let crash_dir = std::env::var_os("ROCX_CRASH_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("rocx-crashes"));
    let crash_notifier = std::sync::Arc::new(|note: &rocx_recovery::CrashNotification| {
        eprintln!("{}", rocx_recovery::format_cli_crash_notice(note));
    });
    rocx_recovery::install_panic_hook_with_notifier(
        rocx_recovery::CrashReporterConfig {
            crash_dir,
            app_name: edition.cli_name.to_owned(),
            app_version: version.to_owned(),
        },
        Some(crash_notifier),
    );
}

/// Installs the crash reporter and executes `std::env::args()` for `edition` and `version`.
pub fn run_cli_main(edition: &EditionInfo, version: &str) -> std::process::ExitCode {
    install_cli_crash_reporter(edition, version);
    run_args_with_edition(
        edition,
        version,
        std::env::args(),
        std::io::stdout(),
        std::io::stderr(),
    )
    .into()
}

/// Executes a parsed [`CliCommand`], writing command output to `out` and diagnostics to `err`.
#[must_use]
pub fn execute_cli<W: Write, E: Write>(cmd: CliCommand, out: W, err: E) -> ExitCode {
    execute_cli_with_edition(
        &EditionInfo::COMMUNITY,
        env!("CARGO_PKG_VERSION"),
        cmd,
        out,
        err,
    )
}

/// Parses and executes `args`, writing command output to `out` and diagnostics to `err`.
#[must_use]
pub fn run_args_with_io<I, W, E>(args: I, out: W, err: E) -> ExitCode
where
    I: IntoIterator<Item = String>,
    W: Write,
    E: Write,
{
    run_args_with_edition(
        &EditionInfo::COMMUNITY,
        env!("CARGO_PKG_VERSION"),
        args,
        out,
        err,
    )
}

/// Executes `args` writing command output to `out` and diagnostics to `err`.
#[must_use]
pub fn run_args_with_writers<I, W, E>(args: I, out: &mut W, err: &mut E) -> ExitCode
where
    I: IntoIterator<Item = String>,
    W: Write,
    E: Write,
{
    run_args_with_io(args, out, err)
}

/// Executes `args` using standard output and standard error.
#[must_use]
pub fn run_args<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    run_args_with_io(args, std::io::stdout(), std::io::stderr())
}

#[cfg(test)]
mod tests {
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
        assert!(
            super::edition_help_text(&PRO, HelpTopic::Inspect).contains("rocx-pro-cli inspect")
        );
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
        assert_eq!(code, ExitCode::Success, "stderr: {}", String::from_utf8_lossy(&err));
        assert!(called.load(Ordering::SeqCst));
        assert!(pdf_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
