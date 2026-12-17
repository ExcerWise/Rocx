use super::{
    AuthorIdentity, CONTROL_KEY_HEX_LEN, CONVERT_HELP, CliCommand, CliError, ConnectOptions,
    ConvertArgs, ConvertBuilder, ConvertFormat, GLOBAL_HELP, HelpTopic, INSPECT_HELP, InspectStory,
    Locale, MAIL_MERGE_HELP, MAX_CLI_ARGS, MAX_CONTROL_INSTANCE_LEN, MailMergeArgs,
    MailMergeBuilder, MailMergeOutputMode, MarkupViewMode, PageSize, PathBuf, RUN_HELP, RetryTier,
    RunArgs, RunBuilder, SandboxParseState, TemplateOpenMode, parse_inspect,
};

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

pub(super) fn normalize_connect_host(raw_host: &str) -> Result<String, CliError> {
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

pub(super) fn parse_nonzero_port(raw_port: &str) -> Result<u16, CliError> {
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

pub(super) fn parse_global_help(rest: &[String]) -> Result<CliCommand, CliError> {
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

pub(super) fn parse_convert(tokens: &[String]) -> Result<CliCommand, CliError> {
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

pub(super) fn apply_convert_flag(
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

pub(super) fn parse_default_paper(raw: &str) -> Result<PageSize, CliError> {
    match raw.to_ascii_lowercase().as_str() {
        "letter" => Ok(PageSize::LETTER),
        "a4" => Ok(PageSize::A4),
        _ => Err(CliError::InvalidArgument(format!(
            "invalid `--default-paper` value `{raw}` (expected `letter` or `a4`)"
        ))),
    }
}

pub(super) fn assign_convert_positional(b: &mut ConvertBuilder, raw: &str) -> Result<(), CliError> {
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

pub(super) fn parse_run(tokens: &[String]) -> Result<CliCommand, CliError> {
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

pub(super) fn apply_run_flag(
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

pub(super) fn parse_mail_merge(tokens: &[String]) -> Result<CliCommand, CliError> {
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

    let data = b.data.ok_or_else(|| {
        CliError::Conflict("`mail-merge` requires `--data <csv|json>`".to_owned())
    })?;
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

pub(super) fn apply_mail_merge_flag(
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

pub(super) fn parse_sandbox_tier(raw: &str) -> Result<RetryTier, CliError> {
    match raw {
        "standard" => Ok(RetryTier::Standard),
        "elevated" => Ok(RetryTier::Elevated),
        _ => Err(CliError::InvalidValue {
            flag: "--sandbox-tier",
            reason: format!("unknown tier `{raw}`; expected `standard` or `elevated`"),
        }),
    }
}

pub(super) fn try_apply_sandbox_flag(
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

pub(super) fn is_help_flag(arg: &str) -> bool {
    matches!(arg, "--help" | "-h")
}

pub(super) fn set_once_flag(slot: &mut bool, flag: &'static str) -> Result<(), CliError> {
    if *slot {
        return Err(CliError::Conflict(format!("duplicate flag `{flag}`")));
    }
    *slot = true;
    Ok(())
}

pub(super) fn set_once_opt<T>(
    slot: &mut Option<T>,
    flag: &'static str,
    val: T,
) -> Result<(), CliError> {
    if slot.is_some() {
        return Err(CliError::Conflict(format!("duplicate flag `{flag}`")));
    }
    *slot = Some(val);
    Ok(())
}

pub(super) fn next_flag_value<'a>(
    tokens: &'a [String],
    idx: &mut usize,
    flag: &'static str,
) -> Result<&'a str, CliError> {
    let val = tokens.get(*idx).ok_or(CliError::MissingValue(flag))?;
    *idx += 1;
    Ok(val.as_str())
}

pub(super) fn next_path_value(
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

pub(super) fn parse_convert_format(
    flag: &'static str,
    raw: &str,
) -> Result<ConvertFormat, CliError> {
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

pub(super) fn parse_markup_mode(raw: &str) -> Result<MarkupViewMode, CliError> {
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

pub(super) fn parse_template_mode(raw: &str) -> Result<TemplateOpenMode, CliError> {
    match raw {
        "new" => Ok(TemplateOpenMode::OpenAsNewDocument),
        "edit" => Ok(TemplateOpenMode::EditTemplate),
        _ => Err(CliError::InvalidValue {
            flag: "--template-mode",
            reason: format!("expected `new` or `edit`, got `{raw}`"),
        }),
    }
}

pub(super) fn parse_story(raw: &str) -> Result<InspectStory, CliError> {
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

pub(super) fn parse_usize_flag(flag: &'static str, raw: &str) -> Result<usize, CliError> {
    raw.parse::<usize>().map_err(|_| CliError::InvalidValue {
        flag,
        reason: format!("expected non-negative integer, got `{raw}`"),
    })
}

pub(super) fn validate_key_hex(raw: &str) -> Result<String, CliError> {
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

pub(super) fn parse_locale_flag(raw: &str) -> Result<Locale, CliError> {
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

pub(super) fn parse_author_flag(raw: &str) -> Result<AuthorIdentity, CliError> {
    AuthorIdentity::new(raw, None).map_err(|err| CliError::InvalidValue {
        flag: "--author",
        reason: err.to_string(),
    })
}
