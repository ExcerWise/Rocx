//! Zero-external-crate bounded command-line argument parser for `rocx-cli`.

use std::path::PathBuf;

use rocx_api::{
    AuthorIdentity, ConnectOptions, ConvertFormat, Locale, MailMergeOutputMode, MarkupViewMode,
    PageSize, PathSandbox, RetryTier, TemplateOpenMode,
};
use thiserror::Error;

/// Maximum number of command-line arguments accepted after `argv[0]`.
pub const MAX_CLI_ARGS: usize = 128;

/// Maximum UTF-8 byte length for a `--instance` identifier.
pub const MAX_CONTROL_INSTANCE_LEN: usize = 64;

const CONTROL_KEY_HEX_LEN: usize = 64;

const GLOBAL_HELP: &str = "\
rocx-cli - Rocx headless and live-window DOCX CLI

USAGE:
  rocx-cli <SUBCOMMAND> [OPTIONS]
  rocx-cli --help | -h
  rocx-cli --version | -V

SUBCOMMANDS:
  convert     Convert between .docx, .dotx, .md, .odt, .fodt, .hwpx, .rtf, .txt, .html, .epub, and .pdf
  inspect     Inspect document summary, text, paragraphs, tables, outline, or selection
  mail-merge  Execute offline mail merge against a local CSV/JSON dataset
  run         Execute a bounded JSON command script";

const CONVERT_HELP: &str = "\
USAGE:
  rocx-cli convert <input> <output> [OPTIONS]

OPTIONS:
  --from <docx|dotx|doc|md|odt|fodt|hwpx|rtf|txt|html|epub|wpd|pdf>  Explicit input format
  --to <docx|dotx|md|odt|fodt|hwpx|rtf|txt|html|epub|pdf>            Explicit output format
  --markup-mode <all|simple|none|original>  Revision display mode
  --template-mode <new|edit>            How .dotx templates open
  --default-paper <letter|a4>           Fallback paper size when sections omit pgSz
  --bundled-fonts-only                  Restrict font lookup to bundled fonts
  --sandbox-tier <standard|elevated>    OS sandbox resource tier (default: standard)
  --skip-embedded-media                 Skip decoding embedded images, SVGs, and fonts
  --automation-read-root <dir>          Confined read root (repeatable)
  --automation-write-root <dir>         Confined write root (repeatable)
  --automation-confined                 Activate path confinement
  --json                                Emit JSON report to stdout";

const INSPECT_HELP: &str = "\
USAGE:
  rocx-cli inspect [<file> | --from-template [<dotx>] | --connect <host:port|port>] [OPTIONS]

OPTIONS:
  --summary, --text, --paragraphs, --tables, --outline, --selection
  --story <body|headers|footers|footnotes|endnotes|all>
  --max-chars <n>                       Maximum text scalar count
  --offset <n>                          Zero-based pagination offset
  --limit <n>                           Pagination page size
  --include-runs                        Include resolved run metadata
  --profile-dir <dir>                   Profile root override
  --instance <id>                       Control instance identifier
  --key-hex <hex>                       Explicit 64-hex control key
  --locale <tag>                        UI locale tag
  --author <name>                       Reviewer author display name
  --sandbox-tier <standard|elevated>    OS sandbox resource tier (default: standard)
  --skip-embedded-media                 Skip decoding embedded images, SVGs, and fonts
  --automation-read-root <dir>          Confined read root (repeatable)
  --automation-write-root <dir>         Confined write root (repeatable)
  --automation-confined                 Activate path confinement
  --json                                Emit JSON output to stdout";

const RUN_HELP: &str = "\
USAGE:
  rocx-cli run --script <script.json> [<file> | --from-template [<dotx>] | --connect <host:port|port>] [OPTIONS]

OPTIONS:
  --script <script.json>                Batch command JSON script (required)
  --save <out>                          Save document after execution
  --template-mode <new|edit>            How .dotx templates open
  --dry-run                             Validate commands without mutating
  --continue-on-error                   Execute remaining steps after failure
  --profile-dir <dir>                   Profile root override
  --instance <id>                       Control instance identifier
  --key-hex <hex>                       Explicit 64-hex control key
  --locale <tag>                        UI locale tag
  --author <name>                       Reviewer author display name
  --sandbox-tier <standard|elevated>    OS sandbox resource tier (default: standard)
  --skip-embedded-media                 Skip decoding embedded images, SVGs, and fonts
  --automation-read-root <dir>          Confined read root (repeatable)
  --automation-write-root <dir>         Confined write root (repeatable)
  --automation-confined                 Activate path confinement
  --json                                Emit JSON execution report to stdout";

const MAIL_MERGE_HELP: &str = "\
USAGE:
  rocx-cli mail-merge [<file> | --from-template [<dotx>] | --connect <host:port|port>] --data <csv|json> --mode <single-docx|separate-docx|single-pdf|separate-pdf> --out <path> [OPTIONS]

OPTIONS:
  --data <csv|json>                     Local CSV/TSV/JSON data source file (required)
  --data-format <csv|json>              Explicit data format override
  --delimiter <comma|semicolon|tab>     Explicit CSV delimiter override
  --mode <single-docx|separate-docx|single-pdf|separate-pdf>  Merge output mode (required)
  --out <path>                          Output file path or directory (required)
  --prefix <stem>                       Output filename prefix for separate modes
  --limit <n>                           Maximum dataset records to process
  --template-mode <new|edit>            How .dotx templates open
  --profile-dir <dir>                   Profile root override
  --instance <id>                       Control instance identifier
  --key-hex <hex>                       Explicit 64-hex control key
  --locale <tag>                        UI locale tag
  --author <name>                       Reviewer author display name
  --sandbox-tier <standard|elevated>    OS sandbox resource tier (default: standard)
  --skip-embedded-media                 Skip decoding embedded images, SVGs, and fonts
  --automation-read-root <dir>          Confined read root (repeatable)
  --automation-write-root <dir>         Confined write root (repeatable)
  --automation-confined                 Activate path confinement
  --json                                Emit JSON execution report to stdout";

/// Errors produced when parsing or validating `rocx-cli` command-line flags.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CliError {
    /// Unknown subcommand, unknown flag, or unexpected positional argument.
    #[error("invalid CLI argument: {0}")]
    InvalidArgument(String),
    /// Required value after a CLI flag was missing.
    #[error("missing value for CLI flag `{0}`")]
    MissingValue(&'static str),
    /// Provided flag value failed validation.
    #[error("invalid value for `{flag}`: {reason}")]
    InvalidValue {
        /// Flag name.
        flag: &'static str,
        /// Validation failure description.
        reason: String,
    },
    /// Conflicting flags, duplicate non-repeatable option, or missing required argument.
    #[error("{0}")]
    Conflict(String),
}

/// Help topic requested by `--help` or `-h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpTopic {
    /// Top-level `rocx-cli` usage.
    Global,
    /// Usage for `rocx-cli convert`.
    Convert,
    /// Usage for `rocx-cli inspect`.
    Inspect,
    /// Usage for `rocx-cli mail-merge`.
    MailMerge,
    /// Usage for `rocx-cli run`.
    Run,
}

/// Target document source or live desktop connection for `inspect` and `run`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TargetSpec {
    /// Start an untitled blank document in-memory.
    #[default]
    Blank,
    /// Open an existing document or template file at the given path.
    File(PathBuf),
    /// Create a new document from an explicit `.dotx` template or the default Normal template.
    FromTemplate(Option<PathBuf>),
    /// Connect to a live `rocx` desktop window over loopback TCP.
    Connect(ConnectOptions),
}

/// Path confinement and worker resource flags shared across `convert`, `inspect`, and `run`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SandboxFlags {
    /// Confined read sandbox roots (`--automation-read-root <dir>`, repeatable).
    pub read_roots: Vec<PathBuf>,
    /// Confined write sandbox roots (`--automation-write-root <dir>`, repeatable).
    pub write_roots: Vec<PathBuf>,
    /// Explicitly activates path confinement even when root lists are empty (`--automation-confined`).
    pub confined: bool,
    /// OS sandbox resource tier (`--sandbox-tier <standard|elevated>`).
    pub sandbox_tier: RetryTier,
    /// Skips embedded media/SVG/font decoding in the sandbox worker (`--skip-embedded-media`).
    pub skip_embedded_media: bool,
}

#[derive(Default)]
struct SandboxParseState {
    flags: SandboxFlags,
    explicit_confined: bool,
    explicit_tier: bool,
    explicit_skip_media: bool,
}

impl SandboxFlags {
    /// Builds a [`PathSandbox`] for `convert`, `inspect`, and `run`.
    #[must_use]
    pub fn to_sandbox(&self) -> PathSandbox {
        if !self.confined && self.read_roots.is_empty() && self.write_roots.is_empty() {
            PathSandbox::unrestricted()
        } else {
            PathSandbox::confined(self.read_roots.clone(), self.write_roots.clone())
        }
    }
}

/// Story selector accepted by `rocx-cli inspect --story`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectStory {
    /// Main document body story.
    #[default]
    Body,
    /// Header stories.
    Headers,
    /// Footer stories.
    Footers,
    /// Footnotes story.
    Footnotes,
    /// Endnotes story.
    Endnotes,
    /// All document stories.
    All,
}

/// Parsed arguments for `rocx-cli convert`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertArgs {
    /// Source document path.
    pub input: PathBuf,
    /// Destination output path.
    pub output: PathBuf,
    /// Optional explicit input format override.
    pub from: Option<ConvertFormat>,
    /// Optional explicit output format override.
    pub to: Option<ConvertFormat>,
    /// Optional revision markup display mode.
    pub markup_mode: Option<MarkupViewMode>,
    /// Optional `.dotx` template open policy.
    pub template_mode: Option<TemplateOpenMode>,
    /// Optional fallback paper size when sections omit `pgSz`.
    pub default_paper_size: Option<PageSize>,
    /// Restrict font lookup to bundled fonts only.
    pub bundled_fonts_only: bool,
    /// Path confinement configuration.
    pub sandbox: SandboxFlags,
    /// Emit machine-readable JSON output on stdout.
    pub json: bool,
}

/// Parsed arguments for `rocx-cli inspect`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InspectArgs {
    /// Document or live connection target.
    pub target: TargetSpec,
    /// Include document summary.
    pub summary: bool,
    /// Include projected story text.
    pub text: bool,
    /// Include paginated paragraphs.
    pub paragraphs: bool,
    /// Include paginated tables.
    pub tables: bool,
    /// Include heading outline.
    pub outline: bool,
    /// Include active selection snapshot.
    pub selection: bool,
    /// Optional story filter.
    pub story: Option<InspectStory>,
    /// Optional maximum text character count.
    pub max_chars: Option<usize>,
    /// Optional zero-based pagination offset.
    pub offset: Option<usize>,
    /// Optional pagination page size limit.
    pub limit: Option<usize>,
    /// Include resolved inline run metadata in paragraph output.
    pub include_runs: bool,
    /// Optional per-user profile root override.
    pub profile_dir: Option<PathBuf>,
    /// Optional UI localization catalog override.
    pub locale: Option<Locale>,
    /// Optional reviewer identity override.
    pub author: Option<AuthorIdentity>,
    /// Path confinement configuration.
    pub sandbox: SandboxFlags,
    /// Emit machine-readable JSON output on stdout.
    pub json: bool,
}

/// Parsed arguments for `rocx-cli run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    /// Path to batch command JSON script.
    pub script: PathBuf,
    /// Document or live connection target.
    pub target: TargetSpec,
    /// Optional output path to save after script execution.
    pub save: Option<PathBuf>,
    /// Optional `.dotx` template open policy.
    pub template_mode: Option<TemplateOpenMode>,
    /// Validate command availability without mutating the document.
    pub dry_run: bool,
    /// Continue executing remaining steps after a failed step.
    pub continue_on_error: bool,
    /// Optional per-user profile root override.
    pub profile_dir: Option<PathBuf>,
    /// Optional UI localization catalog override.
    pub locale: Option<Locale>,
    /// Optional reviewer identity override.
    pub author: Option<AuthorIdentity>,
    /// Path confinement configuration.
    pub sandbox: SandboxFlags,
    /// Emit machine-readable JSON output on stdout.
    pub json: bool,
}

/// Parsed arguments for `rocx-cli mail-merge`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailMergeArgs {
    /// Document or live connection target.
    pub target: TargetSpec,
    /// Local CSV/JSON data source path.
    pub data: PathBuf,
    /// Optional explicit data format override (`"csv"` or `"json"`).
    pub data_format: Option<String>,
    /// Optional explicit CSV delimiter (`","`, `";"`, or `"\t"`).
    pub delimiter: Option<String>,
    /// Output materialization mode.
    pub mode: MailMergeOutputMode,
    /// Target output file path or directory.
    pub out: PathBuf,
    /// Optional filename prefix for separate modes.
    pub prefix: Option<String>,
    /// Optional maximum dataset records to process.
    pub limit: Option<usize>,
    /// Optional `.dotx` template open policy.
    pub template_mode: Option<TemplateOpenMode>,
    /// Optional per-user profile root override.
    pub profile_dir: Option<PathBuf>,
    /// Optional UI localization catalog override.
    pub locale: Option<Locale>,
    /// Optional reviewer identity override.
    pub author: Option<AuthorIdentity>,
    /// Path confinement configuration.
    pub sandbox: SandboxFlags,
    /// Emit machine-readable JSON output on stdout.
    pub json: bool,
}

/// Top-level parsed `rocx-cli` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    /// Convert a document across supported formats.
    Convert(Box<ConvertArgs>),
    /// Inspect document structure, text, or live selection.
    Inspect(Box<InspectArgs>),
    /// Execute offline mail merge against a local CSV/JSON dataset.
    MailMerge(Box<MailMergeArgs>),
    /// Execute a bounded batch JSON script.
    Run(Box<RunArgs>),
    /// Print help text for `HelpTopic`.
    Help(HelpTopic),
    /// Print `rocx-cli` version information.
    Version,
}

/// Validates `--instance` against path-traversal and unsafe characters.
pub fn validate_control_instance_id(id: &str) -> Result<(), CliError> {
    if id.is_empty() || id.len() > MAX_CONTROL_INSTANCE_LEN {
        return Err(CliError::InvalidValue {
            flag: "--instance",
            reason: format!("length must be 1..={MAX_CONTROL_INSTANCE_LEN} bytes"),
        });
    }
    if id == "." || id.contains("..") {
        return Err(CliError::InvalidValue {
            flag: "--instance",
            reason: "path traversal segments are not allowed".to_owned(),
        });
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(CliError::InvalidValue {
            flag: "--instance",
            reason: "instance id must contain only ASCII `[A-Za-z0-9._-]`".to_owned(),
        });
    }
    Ok(())
}

/// Parses `--connect <host:port|port>` into [`ConnectOptions`].
///
/// Preserves `<host>` verbatim so `DocxClient::connect` / `validate_control_target` enforces
/// the loopback host policy with [`crate::ExitCode::SecurityOrAuth`] (`3`), while invalid port
/// numbers (`0`, non-numeric, or overflow) and malformed syntax fail here with [`CliError`].
pub fn parse_connect_target(raw: &str) -> Result<ConnectOptions, CliError> {
    if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(CliError::InvalidValue {
            flag: "--connect",
            reason: "target must be a non-empty `<port>` or `<host>:<port>` without whitespace"
                .to_owned(),
        });
    }
    if let Some((raw_host, raw_port)) = raw.rsplit_once(':') {
        let host = normalize_connect_host(raw_host)?;
        let port = parse_nonzero_port(raw_port)?;
        return Ok(ConnectOptions {
            host,
            port,
            ..ConnectOptions::default()
        });
    }
    let port = parse_nonzero_port(raw)?;
    Ok(ConnectOptions::new(port))
}

fn normalize_connect_host(raw_host: &str) -> Result<String, CliError> {
    if raw_host.is_empty() {
        return Err(CliError::InvalidValue {
            flag: "--connect",
            reason: "host before `:` must not be empty".to_owned(),
        });
    }
    if let Some(inner) = raw_host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if inner.is_empty() {
            return Err(CliError::InvalidValue {
                flag: "--connect",
                reason: "bracketed host must not be empty".to_owned(),
            });
        }
        return Ok(inner.to_owned());
    }
    if raw_host.contains(':') || raw_host.contains('[') || raw_host.contains(']') {
        return Err(CliError::InvalidValue {
            flag: "--connect",
            reason: format!("invalid host syntax `{raw_host}`"),
        });
    }
    Ok(raw_host.to_owned())
}

fn parse_nonzero_port(raw_port: &str) -> Result<u16, CliError> {
    let port = raw_port
        .parse::<u16>()
        .map_err(|_| CliError::InvalidValue {
            flag: "--connect",
            reason: format!("expected TCP port 1..=65535, got `{raw_port}`"),
        })?;
    if port == 0 {
        return Err(CliError::InvalidValue {
            flag: "--connect",
            reason: "TCP port must be in 1..=65535 (0 is not allowed)".to_owned(),
        });
    }
    Ok(port)
}

/// Returns human-readable usage text for `topic`.
#[must_use]
pub const fn help_text(topic: HelpTopic) -> &'static str {
    match topic {
        HelpTopic::Global => GLOBAL_HELP,
        HelpTopic::Convert => CONVERT_HELP,
        HelpTopic::Inspect => INSPECT_HELP,
        HelpTopic::MailMerge => MAIL_MERGE_HELP,
        HelpTopic::Run => RUN_HELP,
    }
}

/// Returns the `rocx-cli` version string.
#[must_use]
pub const fn version_text() -> &'static str {
    concat!("rocx-cli ", env!("CARGO_PKG_VERSION"))
}

/// Parses `rocx-cli` arguments from `args` (including `argv[0]`).
pub fn parse_cli_args<I>(args: I) -> Result<CliCommand, CliError>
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
        return Err(CliError::InvalidArgument(
            "missing subcommand; run `rocx-cli --help` for usage".to_owned(),
        ));
    };

    match first.as_str() {
        "--help" | "-h" => parse_global_help(&tokens[1..]),
        "--version" | "-V" => {
            if tokens.len() == 1 {
                Ok(CliCommand::Version)
            } else {
                Err(CliError::InvalidArgument(format!(
                    "unexpected argument `{}` after `{first}`",
                    tokens[1]
                )))
            }
        }
        "convert" => parse_convert(&tokens[1..]),
        "inspect" => parse_inspect(&tokens[1..]),
        "mail-merge" => parse_mail_merge(&tokens[1..]),
        "run" => parse_run(&tokens[1..]),
        unknown => Err(CliError::InvalidArgument(format!(
            "unknown subcommand `{unknown}`; expected convert, inspect, mail-merge, or run"
        ))),
    }
}

fn parse_global_help(rest: &[String]) -> Result<CliCommand, CliError> {
    match rest {
        [] => Ok(CliCommand::Help(HelpTopic::Global)),
        [sub] => match sub.as_str() {
            "convert" => Ok(CliCommand::Help(HelpTopic::Convert)),
            "inspect" => Ok(CliCommand::Help(HelpTopic::Inspect)),
            "mail-merge" => Ok(CliCommand::Help(HelpTopic::MailMerge)),
            "run" => Ok(CliCommand::Help(HelpTopic::Run)),
            other => Err(CliError::InvalidArgument(format!(
                "unknown help topic `{other}`"
            ))),
        },
        [_, extra, ..] => Err(CliError::InvalidArgument(format!(
            "unexpected extra argument `{extra}`"
        ))),
    }
}

#[derive(Default)]
struct ConvertBuilder {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    from: Option<ConvertFormat>,
    to: Option<ConvertFormat>,
    markup_mode: Option<MarkupViewMode>,
    template_mode: Option<TemplateOpenMode>,
    default_paper_size: Option<PageSize>,
    bundled_fonts_only: bool,
    sandbox: SandboxParseState,
    json: bool,
}

fn parse_convert(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut b = ConvertBuilder::default();
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::Convert));
        }
        if !double_dash_only && arg.starts_with('-') {
            apply_convert_flag(&mut b, arg, tokens, &mut idx)?;
        } else {
            assign_convert_positional(&mut b, arg)?;
        }
    }

    let input = b.input.ok_or_else(|| {
        CliError::Conflict("`convert` requires `<input>` and `<output>` paths".to_owned())
    })?;
    let output = b
        .output
        .ok_or_else(|| CliError::Conflict("`convert` requires `<output>` path".to_owned()))?;

    Ok(CliCommand::Convert(Box::new(ConvertArgs {
        input,
        output,
        from: b.from,
        to: b.to,
        markup_mode: b.markup_mode,
        template_mode: b.template_mode,
        default_paper_size: b.default_paper_size,
        bundled_fonts_only: b.bundled_fonts_only,
        sandbox: b.sandbox.flags,
        json: b.json,
    })))
}

fn apply_convert_flag(
    b: &mut ConvertBuilder,
    flag: &str,
    tokens: &[String],
    idx: &mut usize,
) -> Result<(), CliError> {
    if try_apply_sandbox_flag(&mut b.sandbox, flag, tokens, idx)? {
        return Ok(());
    }
    match flag {
        "--from" => {
            let val = parse_convert_format("--from", next_flag_value(tokens, idx, "--from")?)?;
            set_once_opt(&mut b.from, "--from", val)?;
        }
        "--to" => {
            let val = parse_convert_format("--to", next_flag_value(tokens, idx, "--to")?)?;
            set_once_opt(&mut b.to, "--to", val)?;
        }
        "--markup-mode" => {
            let val = parse_markup_mode(next_flag_value(tokens, idx, "--markup-mode")?)?;
            set_once_opt(&mut b.markup_mode, "--markup-mode", val)?;
        }
        "--template-mode" => {
            let val = parse_template_mode(next_flag_value(tokens, idx, "--template-mode")?)?;
            set_once_opt(&mut b.template_mode, "--template-mode", val)?;
        }
        "--default-paper" => {
            let val = parse_default_paper(next_flag_value(tokens, idx, "--default-paper")?)?;
            set_once_opt(&mut b.default_paper_size, "--default-paper", val)?;
        }
        "--bundled-fonts-only" => set_once_flag(&mut b.bundled_fonts_only, "--bundled-fonts-only")?,
        "--json" => set_once_flag(&mut b.json, "--json")?,
        unknown => {
            return Err(CliError::InvalidArgument(format!(
                "unknown `convert` flag `{unknown}`"
            )));
        }
    }
    Ok(())
}

fn parse_default_paper(raw: &str) -> Result<PageSize, CliError> {
    match raw.to_ascii_lowercase().as_str() {
        "letter" => Ok(PageSize::LETTER),
        "a4" => Ok(PageSize::A4),
        _ => Err(CliError::InvalidArgument(format!(
            "invalid `--default-paper` value `{raw}` (expected `letter` or `a4`)"
        ))),
    }
}

fn assign_convert_positional(b: &mut ConvertBuilder, raw: &str) -> Result<(), CliError> {
    if raw.is_empty() {
        return Err(CliError::InvalidArgument(
            "document path must not be empty".to_owned(),
        ));
    }
    if b.input.is_none() {
        b.input = Some(PathBuf::from(raw));
    } else if b.output.is_none() {
        b.output = Some(PathBuf::from(raw));
    } else {
        return Err(CliError::InvalidArgument(format!(
            "unexpected extra positional argument `{raw}`"
        )));
    }
    Ok(())
}

#[derive(Default)]
struct CommonTargetFlags {
    target_set: bool,
    target: TargetSpec,
    profile_dir: Option<PathBuf>,
    instance_id: Option<String>,
    key_hex: Option<String>,
    locale: Option<Locale>,
    author: Option<AuthorIdentity>,
    sandbox: SandboxParseState,
}

impl CommonTargetFlags {
    fn try_apply_flag(
        &mut self,
        flag: &str,
        tokens: &[String],
        idx: &mut usize,
    ) -> Result<bool, CliError> {
        if try_apply_sandbox_flag(&mut self.sandbox, flag, tokens, idx)? {
            return Ok(true);
        }
        match flag {
            "--from-template" => self.apply_from_template(tokens, idx)?,
            "--connect" => self.apply_connect(tokens, idx)?,
            "--profile-dir" => {
                let dir = next_path_value(tokens, idx, "--profile-dir")?;
                set_once_opt(&mut self.profile_dir, "--profile-dir", dir)?;
            }
            "--instance" => {
                let raw = next_flag_value(tokens, idx, "--instance")?;
                validate_control_instance_id(raw)?;
                set_once_opt(&mut self.instance_id, "--instance", raw.to_owned())?;
            }
            "--key-hex" => {
                let raw = next_flag_value(tokens, idx, "--key-hex")?;
                let key = validate_key_hex(raw)?;
                set_once_opt(&mut self.key_hex, "--key-hex", key)?;
            }
            "--locale" => {
                let loc = parse_locale_flag(next_flag_value(tokens, idx, "--locale")?)?;
                set_once_opt(&mut self.locale, "--locale", loc)?;
            }
            "--author" => {
                let author = parse_author_flag(next_flag_value(tokens, idx, "--author")?)?;
                set_once_opt(&mut self.author, "--author", author)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn apply_from_template(&mut self, tokens: &[String], idx: &mut usize) -> Result<(), CliError> {
        if self.target_set {
            return Err(CliError::Conflict(
                "conflicting or duplicate target specification (`--from-template`)".to_owned(),
            ));
        }
        let tpl_path = match tokens.get(*idx) {
            Some(next) if !next.starts_with('-') => {
                if next.is_empty() {
                    return Err(CliError::InvalidValue {
                        flag: "--from-template",
                        reason: "path must not be empty".to_owned(),
                    });
                }
                *idx += 1;
                Some(PathBuf::from(next))
            }
            _ => None,
        };
        self.target = TargetSpec::FromTemplate(tpl_path);
        self.target_set = true;
        Ok(())
    }

    fn apply_connect(&mut self, tokens: &[String], idx: &mut usize) -> Result<(), CliError> {
        if self.target_set {
            return Err(CliError::Conflict(
                "conflicting or duplicate target specification (`--connect`)".to_owned(),
            ));
        }
        let raw = next_flag_value(tokens, idx, "--connect")?;
        self.target = TargetSpec::Connect(parse_connect_target(raw)?);
        self.target_set = true;
        Ok(())
    }

    fn apply_positional(&mut self, raw: &str) -> Result<(), CliError> {
        if raw.is_empty() {
            return Err(CliError::InvalidArgument(
                "document path must not be empty".to_owned(),
            ));
        }
        if self.target_set {
            return Err(CliError::Conflict(format!(
                "conflicting or duplicate target path `{raw}`"
            )));
        }
        self.target = TargetSpec::File(PathBuf::from(raw));
        self.target_set = true;
        Ok(())
    }

    fn finalize(mut self) -> Result<Self, CliError> {
        match &mut self.target {
            TargetSpec::Connect(opts) => {
                opts.instance_id = self.instance_id.take();
                opts.profile_dir = self.profile_dir.clone();
                opts.key_hex = self.key_hex.take();
            }
            _ if self.instance_id.is_some() || self.key_hex.is_some() => {
                return Err(CliError::Conflict(
                    "`--instance` and `--key-hex` require `--connect`".to_owned(),
                ));
            }
            _ => {}
        }
        Ok(self)
    }
}

#[derive(Default)]
struct InspectBuilder {
    common: CommonTargetFlags,
    summary: bool,
    text: bool,
    paragraphs: bool,
    tables: bool,
    outline: bool,
    selection: bool,
    story: Option<InspectStory>,
    max_chars: Option<usize>,
    offset: Option<usize>,
    limit: Option<usize>,
    include_runs: bool,
    json: bool,
}

fn parse_inspect(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut b = InspectBuilder::default();
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::Inspect));
        }
        if !double_dash_only && arg.starts_with('-') {
            apply_inspect_flag(&mut b, arg, tokens, &mut idx)?;
        } else {
            b.common.apply_positional(arg)?;
        }
    }

    let common = b.common.finalize()?;
    Ok(CliCommand::Inspect(Box::new(InspectArgs {
        target: common.target,
        summary: b.summary,
        text: b.text,
        paragraphs: b.paragraphs,
        tables: b.tables,
        outline: b.outline,
        selection: b.selection,
        story: b.story,
        max_chars: b.max_chars,
        offset: b.offset,
        limit: b.limit,
        include_runs: b.include_runs,
        profile_dir: common.profile_dir,
        locale: common.locale,
        author: common.author,
        sandbox: common.sandbox.flags,
        json: b.json,
    })))
}

fn apply_inspect_flag(
    b: &mut InspectBuilder,
    flag: &str,
    tokens: &[String],
    idx: &mut usize,
) -> Result<(), CliError> {
    if b.common.try_apply_flag(flag, tokens, idx)? {
        return Ok(());
    }
    match flag {
        "--summary" => set_once_flag(&mut b.summary, "--summary")?,
        "--text" => set_once_flag(&mut b.text, "--text")?,
        "--paragraphs" => set_once_flag(&mut b.paragraphs, "--paragraphs")?,
        "--tables" => set_once_flag(&mut b.tables, "--tables")?,
        "--outline" => set_once_flag(&mut b.outline, "--outline")?,
        "--selection" => set_once_flag(&mut b.selection, "--selection")?,
        "--include-runs" => set_once_flag(&mut b.include_runs, "--include-runs")?,
        "--json" => set_once_flag(&mut b.json, "--json")?,
        "--story" => {
            let story = parse_story(next_flag_value(tokens, idx, "--story")?)?;
            set_once_opt(&mut b.story, "--story", story)?;
        }
        "--max-chars" => {
            let n = parse_usize_flag("--max-chars", next_flag_value(tokens, idx, "--max-chars")?)?;
            set_once_opt(&mut b.max_chars, "--max-chars", n)?;
        }
        "--offset" => {
            let n = parse_usize_flag("--offset", next_flag_value(tokens, idx, "--offset")?)?;
            set_once_opt(&mut b.offset, "--offset", n)?;
        }
        "--limit" => {
            let n = parse_usize_flag("--limit", next_flag_value(tokens, idx, "--limit")?)?;
            set_once_opt(&mut b.limit, "--limit", n)?;
        }
        unknown => {
            return Err(CliError::InvalidArgument(format!(
                "unknown `inspect` flag `{unknown}`"
            )));
        }
    }
    Ok(())
}

#[derive(Default)]
struct RunBuilder {
    common: CommonTargetFlags,
    script: Option<PathBuf>,
    save: Option<PathBuf>,
    template_mode: Option<TemplateOpenMode>,
    dry_run: bool,
    continue_on_error: bool,
    json: bool,
}

fn parse_run(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut b = RunBuilder::default();
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::Run));
        }
        if !double_dash_only && arg.starts_with('-') {
            apply_run_flag(&mut b, arg, tokens, &mut idx)?;
        } else {
            b.common.apply_positional(arg)?;
        }
    }

    let script = b
        .script
        .ok_or_else(|| CliError::Conflict("`run` requires `--script <script.json>`".to_owned()))?;
    let common = b.common.finalize()?;

    Ok(CliCommand::Run(Box::new(RunArgs {
        script,
        target: common.target,
        save: b.save,
        template_mode: b.template_mode,
        dry_run: b.dry_run,
        continue_on_error: b.continue_on_error,
        profile_dir: common.profile_dir,
        locale: common.locale,
        author: common.author,
        sandbox: common.sandbox.flags,
        json: b.json,
    })))
}

fn apply_run_flag(
    b: &mut RunBuilder,
    flag: &str,
    tokens: &[String],
    idx: &mut usize,
) -> Result<(), CliError> {
    if b.common.try_apply_flag(flag, tokens, idx)? {
        return Ok(());
    }
    match flag {
        "--script" => {
            let path = next_path_value(tokens, idx, "--script")?;
            set_once_opt(&mut b.script, "--script", path)?;
        }
        "--save" => {
            let path = next_path_value(tokens, idx, "--save")?;
            set_once_opt(&mut b.save, "--save", path)?;
        }
        "--template-mode" => {
            let val = parse_template_mode(next_flag_value(tokens, idx, "--template-mode")?)?;
            set_once_opt(&mut b.template_mode, "--template-mode", val)?;
        }
        "--dry-run" => set_once_flag(&mut b.dry_run, "--dry-run")?,
        "--continue-on-error" => set_once_flag(&mut b.continue_on_error, "--continue-on-error")?,
        "--json" => set_once_flag(&mut b.json, "--json")?,
        unknown => {
            return Err(CliError::InvalidArgument(format!(
                "unknown `run` flag `{unknown}`"
            )));
        }
    }
    Ok(())
}

#[derive(Default)]
struct MailMergeBuilder {
    common: CommonTargetFlags,
    data: Option<PathBuf>,
    data_format: Option<String>,
    delimiter: Option<String>,
    mode: Option<MailMergeOutputMode>,
    out: Option<PathBuf>,
    prefix: Option<String>,
    limit: Option<usize>,
    template_mode: Option<TemplateOpenMode>,
    json: bool,
}

fn parse_mail_merge(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut b = MailMergeBuilder::default();
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::MailMerge));
        }
        if !double_dash_only && arg.starts_with('-') {
            apply_mail_merge_flag(&mut b, arg, tokens, &mut idx)?;
        } else {
            b.common.apply_positional(arg)?;
        }
    }

    let data = b
        .data
        .ok_or_else(|| CliError::Conflict("`mail-merge` requires `--data <csv|json>`".to_owned()))?;
    let mode = b.mode.ok_or_else(|| {
        CliError::Conflict(
            "`mail-merge` requires `--mode <single-docx|separate-docx|single-pdf|separate-pdf>`"
                .to_owned(),
        )
    })?;
    let out = b
        .out
        .ok_or_else(|| CliError::Conflict("`mail-merge` requires `--out <path>`".to_owned()))?;
    let common = b.common.finalize()?;

    Ok(CliCommand::MailMerge(Box::new(MailMergeArgs {
        target: common.target,
        data,
        data_format: b.data_format,
        delimiter: b.delimiter,
        mode,
        out,
        prefix: b.prefix,
        limit: b.limit,
        template_mode: b.template_mode,
        profile_dir: common.profile_dir,
        locale: common.locale,
        author: common.author,
        sandbox: common.sandbox.flags,
        json: b.json,
    })))
}

fn apply_mail_merge_flag(
    b: &mut MailMergeBuilder,
    flag: &str,
    tokens: &[String],
    idx: &mut usize,
) -> Result<(), CliError> {
    if b.common.try_apply_flag(flag, tokens, idx)? {
        return Ok(());
    }
    match flag {
        "--data" => {
            let path = next_path_value(tokens, idx, "--data")?;
            set_once_opt(&mut b.data, "--data", path)?;
        }
        "--data-format" => {
            let raw = next_flag_value(tokens, idx, "--data-format")?.to_ascii_lowercase();
            if !matches!(raw.as_str(), "csv" | "tsv" | "json") {
                return Err(CliError::InvalidValue {
                    flag: "--data-format",
                    reason: format!("expected csv, tsv, or json; got `{raw}`"),
                });
            }
            set_once_opt(&mut b.data_format, "--data-format", raw)?;
        }
        "--delimiter" => {
            let raw = next_flag_value(tokens, idx, "--delimiter")?.to_owned();
            set_once_opt(&mut b.delimiter, "--delimiter", raw)?;
        }
        "--mode" => {
            let raw = next_flag_value(tokens, idx, "--mode")?;
            let mode = match raw {
                "single-docx" | "singleDocx" => MailMergeOutputMode::SingleDocx,
                "separate-docx" | "separateDocx" => MailMergeOutputMode::SeparateDocx,
                "single-pdf" | "singlePdf" => MailMergeOutputMode::SinglePdf,
                "separate-pdf" | "separatePdf" => MailMergeOutputMode::SeparatePdf,
                other => {
                    return Err(CliError::InvalidValue {
                        flag: "--mode",
                        reason: format!(
                            "expected single-docx, separate-docx, single-pdf, or separate-pdf; got `{other}`"
                        ),
                    });
                }
            };
            set_once_opt(&mut b.mode, "--mode", mode)?;
        }
        "--out" => {
            let path = next_path_value(tokens, idx, "--out")?;
            set_once_opt(&mut b.out, "--out", path)?;
        }
        "--prefix" => {
            let raw = next_flag_value(tokens, idx, "--prefix")?.to_owned();
            set_once_opt(&mut b.prefix, "--prefix", raw)?;
        }
        "--limit" => {
            let raw = next_flag_value(tokens, idx, "--limit")?;
            let lim = raw.parse::<usize>().map_err(|_| CliError::InvalidValue {
                flag: "--limit",
                reason: format!("expected non-negative integer, got `{raw}`"),
            })?;
            set_once_opt(&mut b.limit, "--limit", lim)?;
        }
        "--template-mode" => {
            let val = parse_template_mode(next_flag_value(tokens, idx, "--template-mode")?)?;
            set_once_opt(&mut b.template_mode, "--template-mode", val)?;
        }
        "--json" => set_once_flag(&mut b.json, "--json")?,
        unknown => {
            return Err(CliError::InvalidArgument(format!(
                "unknown `mail-merge` flag `{unknown}`"
            )));
        }
    }
    Ok(())
}

fn parse_sandbox_tier(raw: &str) -> Result<RetryTier, CliError> {
    match raw {
        "standard" => Ok(RetryTier::Standard),
        "elevated" => Ok(RetryTier::Elevated),
        _ => Err(CliError::InvalidValue {
            flag: "--sandbox-tier",
            reason: format!("unknown tier `{raw}`; expected `standard` or `elevated`"),
        }),
    }
}

fn try_apply_sandbox_flag(
    state: &mut SandboxParseState,
    flag: &str,
    tokens: &[String],
    idx: &mut usize,
) -> Result<bool, CliError> {
    match flag {
        "--automation-confined" => {
            set_once_flag(&mut state.explicit_confined, "--automation-confined")?;
            state.flags.confined = true;
            Ok(true)
        }
        "--automation-read-root" => {
            state.flags.confined = true;
            state
                .flags
                .read_roots
                .push(next_path_value(tokens, idx, "--automation-read-root")?);
            Ok(true)
        }
        "--automation-write-root" => {
            state.flags.confined = true;
            state
                .flags
                .write_roots
                .push(next_path_value(tokens, idx, "--automation-write-root")?);
            Ok(true)
        }
        "--sandbox-tier" => {
            set_once_flag(&mut state.explicit_tier, "--sandbox-tier")?;
            let val = parse_sandbox_tier(next_flag_value(tokens, idx, "--sandbox-tier")?)?;
            state.flags.sandbox_tier = val;
            Ok(true)
        }
        "--skip-embedded-media" => {
            set_once_flag(&mut state.explicit_skip_media, "--skip-embedded-media")?;
            state.flags.skip_embedded_media = true;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn is_help_flag(arg: &str) -> bool {
    matches!(arg, "--help" | "-h")
}

fn set_once_flag(slot: &mut bool, flag: &'static str) -> Result<(), CliError> {
    if *slot {
        return Err(CliError::Conflict(format!("duplicate flag `{flag}`")));
    }
    *slot = true;
    Ok(())
}

fn set_once_opt<T>(slot: &mut Option<T>, flag: &'static str, val: T) -> Result<(), CliError> {
    if slot.is_some() {
        return Err(CliError::Conflict(format!("duplicate flag `{flag}`")));
    }
    *slot = Some(val);
    Ok(())
}

fn next_flag_value<'a>(
    tokens: &'a [String],
    idx: &mut usize,
    flag: &'static str,
) -> Result<&'a str, CliError> {
    let val = tokens.get(*idx).ok_or(CliError::MissingValue(flag))?;
    *idx += 1;
    Ok(val.as_str())
}

fn next_path_value(
    tokens: &[String],
    idx: &mut usize,
    flag: &'static str,
) -> Result<PathBuf, CliError> {
    let raw = next_flag_value(tokens, idx, flag)?;
    if raw.is_empty() {
        return Err(CliError::InvalidValue {
            flag,
            reason: "path must not be empty".to_owned(),
        });
    }
    Ok(PathBuf::from(raw))
}

fn parse_convert_format(flag: &'static str, raw: &str) -> Result<ConvertFormat, CliError> {
    match raw {
        "docx" => Ok(ConvertFormat::Docx),
        "dotx" => Ok(ConvertFormat::Dotx),
        "docm" => Ok(ConvertFormat::Docm),
        "dotm" => Ok(ConvertFormat::Dotm),
        "doc" => Ok(ConvertFormat::Doc),
        "md" | "markdown" => Ok(ConvertFormat::Markdown),
        "odt" => Ok(ConvertFormat::Odt),
        "fodt" => Ok(ConvertFormat::Fodt),
        "hwpx" => Ok(ConvertFormat::Hwpx),
        "rtf" => Ok(ConvertFormat::Rtf),
        "txt" | "plaintext" | "plain_text" | "plain-text" => Ok(ConvertFormat::PlainText),
        "html" | "htm" => Ok(ConvertFormat::Html),
        "epub" => Ok(ConvertFormat::Epub),
        "wpd" | "wp" | "wp5" | "wp6" | "wordperfect" => Ok(ConvertFormat::Wpd),
        "pdf" => Ok(ConvertFormat::Pdf),
        _ => Err(CliError::InvalidValue {
            flag,
            reason: format!(
                "expected docx|dotx|doc|md|odt|fodt|hwpx|rtf|txt|html|epub|wpd|pdf, got `{raw}`"
            ),
        }),
    }
}

fn parse_markup_mode(raw: &str) -> Result<MarkupViewMode, CliError> {
    match raw {
        "all" => Ok(MarkupViewMode::AllMarkup),
        "simple" => Ok(MarkupViewMode::SimpleMarkup),
        "none" => Ok(MarkupViewMode::NoMarkup),
        "original" => Ok(MarkupViewMode::Original),
        _ => Err(CliError::InvalidValue {
            flag: "--markup-mode",
            reason: format!("expected all|simple|none|original, got `{raw}`"),
        }),
    }
}

fn parse_template_mode(raw: &str) -> Result<TemplateOpenMode, CliError> {
    match raw {
        "new" => Ok(TemplateOpenMode::OpenAsNewDocument),
        "edit" => Ok(TemplateOpenMode::EditTemplate),
        _ => Err(CliError::InvalidValue {
            flag: "--template-mode",
            reason: format!("expected `new` or `edit`, got `{raw}`"),
        }),
    }
}

fn parse_story(raw: &str) -> Result<InspectStory, CliError> {
    match raw {
        "body" => Ok(InspectStory::Body),
        "headers" => Ok(InspectStory::Headers),
        "footers" => Ok(InspectStory::Footers),
        "footnotes" => Ok(InspectStory::Footnotes),
        "endnotes" => Ok(InspectStory::Endnotes),
        "all" => Ok(InspectStory::All),
        _ => Err(CliError::InvalidValue {
            flag: "--story",
            reason: format!("expected body|headers|footers|footnotes|endnotes|all, got `{raw}`"),
        }),
    }
}

fn parse_usize_flag(flag: &'static str, raw: &str) -> Result<usize, CliError> {
    raw.parse::<usize>().map_err(|_| CliError::InvalidValue {
        flag,
        reason: format!("expected non-negative integer, got `{raw}`"),
    })
}

fn validate_key_hex(raw: &str) -> Result<String, CliError> {
    let valid = raw.len() == CONTROL_KEY_HEX_LEN
        && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !valid {
        return Err(CliError::InvalidValue {
            flag: "--key-hex",
            reason: "must contain 64 lowercase hexadecimal digits".to_owned(),
        });
    }
    Ok(raw.to_owned())
}

fn parse_locale_flag(raw: &str) -> Result<Locale, CliError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@'))
    {
        return Err(CliError::InvalidValue {
            flag: "--locale",
            reason: format!("invalid locale tag `{raw}`"),
        });
    }
    Ok(Locale::from_bcp47(trimmed))
}

fn parse_author_flag(raw: &str) -> Result<AuthorIdentity, CliError> {
    AuthorIdentity::new(raw, None).map_err(|err| CliError::InvalidValue {
        flag: "--author",
        reason: err.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rocx_api::{ConnectOptions, ConvertFormat, MarkupViewMode, RetryTier, TemplateOpenMode};

    use super::{
        CliCommand, CliError, ConvertArgs, HelpTopic, InspectArgs, InspectStory, MAX_CLI_ARGS,
        RunArgs, SandboxFlags, TargetSpec, help_text, parse_cli_args, parse_connect_target,
        version_text,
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
        assert!(parse_cli_args(args(&[
            "rocx-cli",
            "convert",
            "in.docx",
            "out.pdf",
            "--default-paper",
            "legal",
        ]))
        .is_err());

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

        let bracketed_v6 =
            parse_connect_target("[::1]:7981").expect("bracketed ipv6 host preserved");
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
            let cmd = parse_cli_args(args(&["rocx-cli", "inspect", "--story", raw]))
                .expect("valid story");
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
}
