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
    CliCommand, CliError, ComplianceAction, ComplianceArgs, ConvertArgs, HelpTopic, InspectArgs,
    InspectStory, MAX_CLI_ARGS, MAX_CONTROL_INSTANCE_LEN, MailMergeArgs, RunArgs, SandboxFlags,
    TargetSpec, help_text, parse_cli_args, parse_connect_target, validate_control_instance_id,
    version_text,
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
    execute_cli_with_edition_and_hooks(edition, version, &CliRuntimeHooks::default(), cmd, out, err)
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
        CliCommand::Compliance(args) => {
            commands::compliance::run_compliance(&args, &mut out, &mut err)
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
    run_args_with_edition_and_hooks(
        edition,
        version,
        &CliRuntimeHooks::default(),
        args,
        out,
        err,
    )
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
mod tests;
