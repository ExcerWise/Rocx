//! Zero-external-crate bounded command-line argument parser for `rocx-cli`.

use std::path::PathBuf;

use rocx_api::{
    AuthorIdentity, ComplianceDomain, ConnectOptions, ConvertFormat, Locale, MailMergeOutputMode,
    MarkupViewMode, PageSize, PathSandbox, RetryTier, TemplateOpenMode, WordCountMethod,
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
  compliance  List, export, validate, or check compliance rule packs
  convert     Convert between .docx, .dotx, .md, .odt, .fodt, .hwpx, .rtf, .txt, .html, .epub, and .pdf
  inspect     Inspect document summary, text, paragraphs, tables, outline, or selection
  mail-merge  Execute offline mail merge against a local CSV/JSON dataset
  run         Execute a bounded JSON command script";

const COMPLIANCE_HELP: &str = "\
USAGE:
  rocx-cli compliance list [OPTIONS]
  rocx-cli compliance export <pack-id> [--out <file>] [OPTIONS]
  rocx-cli compliance validate <pack.json> [--sample-text <text>] [--sample-lang <tag>] [OPTIONS]
  rocx-cli compliance check [<file> | --from-template [<dotx>] | --connect <host:port|port>] [OPTIONS]

OPTIONS:
  --out <file>                          Output file path for `export`
  --sample-text <text>                  Dry-run sample text for `validate`
  --sample-lang <tag>                   BCP-47 language tag for `--sample-text`
  --pack <path>                         Install a compliance JSON pack before `check` (repeatable)
  --enable-pack <id>                    Enable an opt-in compliance pack before `check` (repeatable)
  --domain <writing|orthography|typography|layout|structure>  Filter `check` by domain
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
  --word-count-method <method>          uax29|microsoftWord|libreOfficeWriter|whitespace|alphabeticOnly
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
    /// Usage for `rocx-cli compliance`.
    Compliance,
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
    /// Optional word counting method override for summary word counts.
    pub word_count_method: Option<WordCountMethod>,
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

/// Action requested under `rocx-cli compliance`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComplianceAction {
    /// List installed compliance packs.
    List,
    /// Export a compliance pack JSON definition by pack ID.
    Export {
        /// Pack identifier (or BCP-47 language tag).
        pack_id: String,
        /// Optional destination file path.
        out: Option<PathBuf>,
    },
    /// Validate a compliance pack JSON file with optional dry-run sample text.
    Validate {
        /// Path to the compliance pack JSON file.
        path: PathBuf,
        /// Optional sample text for dry-run rule evaluation.
        sample_text: Option<String>,
        /// Optional BCP-47 language tag for `sample_text`.
        sample_lang: Option<String>,
    },
    /// Run compliance checks against a document or live window.
    Check {
        /// Additional compliance pack JSON files to install before checking.
        packs: Vec<PathBuf>,
        /// Opt-in pack IDs to enable before checking.
        enable_packs: Vec<String>,
        /// Optional domain filter.
        domain: Option<ComplianceDomain>,
    },
}

/// Parsed arguments for `rocx-cli compliance`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplianceArgs {
    /// Requested compliance sub-action.
    pub action: ComplianceAction,
    /// Document or live connection target.
    pub target: TargetSpec,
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
    /// List, export, validate, or check compliance rule packs.
    Compliance(Box<ComplianceArgs>),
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

mod compliance_flag;
mod mail_merge_flag;
pub use self::mail_merge_flag::{
    help_text, parse_cli_args, parse_connect_target, validate_control_instance_id, version_text,
};
use self::mail_merge_flag::{
    is_help_flag, next_flag_value, next_path_value, parse_author_flag, parse_locale_flag,
    parse_story, parse_usize_flag, set_once_flag, set_once_opt, try_apply_sandbox_flag,
    validate_key_hex,
};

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
    word_count_method: Option<WordCountMethod>,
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
        word_count_method: b.word_count_method,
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
        "--word-count-method" => {
            let raw = next_flag_value(tokens, idx, "--word-count-method")?;
            let method = WordCountMethod::parse_str(raw).ok_or_else(|| {
                CliError::InvalidArgument(format!("unsupported `--word-count-method` `{raw}`"))
            })?;
            set_once_opt(&mut b.word_count_method, "--word-count-method", method)?;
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

#[cfg(test)]
mod tests;
