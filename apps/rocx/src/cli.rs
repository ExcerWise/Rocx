//! Command-line argument parsing and validation for `rocx`.

use std::path::PathBuf;

use rocx_commands::ChromeMode;
use rocx_i18n::Locale;
use thiserror::Error;

use crate::limits::{MAX_CLI_ARGS, MAX_CONTROL_INSTANCE_LEN};

/// Parsed and validated startup flags for one `rocx` SDI process.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliArgs {
    /// Optional document or template file path passed positionally.
    pub open_path: Option<PathBuf>,
    /// Additional document paths passed positionally to spawn sibling SDI windows.
    pub extra_open_paths: Vec<PathBuf>,
    /// Optional `.dotx` template path passed via `--new-from-template <dotx>`.
    pub new_from_template: Option<PathBuf>,
    /// Optional document path passed via `--open-as-copy <path>` to open as an untitled copy.
    pub open_as_copy: Option<PathBuf>,
    /// When `true`, opening a `.dotx` edits the template itself rather than spawning an untitled `.docx`.
    pub edit_template: bool,
    /// Optional initial chrome architecture override (`--chrome-mode modern|classic`).
    pub chrome_mode: Option<ChromeMode>,
    /// Optional initial UI localization catalog (`--locale <tag>`).
    pub locale: Option<Locale>,
    /// Optional override for the per-user profile root directory (`--profile-dir <dir>`).
    pub profile_dir: Option<PathBuf>,
    /// Optional loopback `127.0.0.1` control TCP port (`--control <port>`).
    pub control_port: Option<u16>,
    /// Optional control instance identifier (`--control-instance <id>`).
    pub control_instance: Option<String>,
    /// Confined read sandbox roots (`--automation-read-root <dir>`, repeatable).
    pub automation_read_roots: Vec<PathBuf>,
    /// Confined write sandbox roots (`--automation-write-root <dir>`, repeatable).
    pub automation_write_roots: Vec<PathBuf>,
    /// Explicitly activates path confinement even when root lists are empty (`--automation-confined`).
    pub automation_confined: bool,
    /// Optional automatic exit delay in milliseconds (`--smoke-exit-ms <ms>`).
    pub smoke_exit_ms: Option<u64>,
    /// Enables non-windowed probe mode when requested (`--headless-probe`).
    pub headless_probe: bool,
    /// Skips the startup splashscreen window (`--no-splash`).
    pub no_splash: bool,
    /// Bypasses the startup Welcome Hub / Start Screen (`--no-start-screen`).
    pub no_start_screen: bool,
    /// Bypasses the first-run Onboarding Wizard (`--no-onboarding`).
    pub no_onboarding: bool,
    /// Skips automatic GitHub Releases update checks on startup (`--no-update-check`).
    pub no_update_check: bool,
}

impl CliArgs {
    /// Returns `true` when interactive startup should show the splashscreen before the main window.
    #[must_use]
    pub const fn should_show_splash(&self) -> bool {
        !self.no_splash && !self.headless_probe && self.smoke_exit_ms.is_none()
    }

    /// Returns `true` when startup should automatically check GitHub Releases for updates.
    #[must_use]
    pub const fn should_check_updates_on_startup(&self) -> bool {
        !self.no_update_check
            && !self.headless_probe
            && self.smoke_exit_ms.is_none()
            && self.control_port.is_none()
    }
}

/// Errors produced when parsing or validating desktop CLI flags.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CliError {
    /// Unknown flag or unexpected extra positional argument.
    #[error("invalid CLI argument: {0}")]
    InvalidArgument(String),
    /// Required value after a CLI flag was missing.
    #[error("missing value for CLI flag `{0}`")]
    MissingValue(&'static str),
    /// Provided flag value failed validation (port, instance ID, path, locale, or mode).
    #[error("invalid value for `{flag}`: {reason}")]
    InvalidValue {
        /// Flag name.
        flag: &'static str,
        /// Validation failure description.
        reason: String,
    },
}

/// Validates `--control-instance` against path-traversal and unsafe characters.
pub fn validate_control_instance_id(id: &str) -> Result<(), CliError> {
    if id.is_empty() || id.len() > MAX_CONTROL_INSTANCE_LEN {
        return Err(CliError::InvalidValue {
            flag: "--control-instance",
            reason: format!("length must be 1..={MAX_CONTROL_INSTANCE_LEN} bytes"),
        });
    }
    if id == "." || id.contains("..") {
        return Err(CliError::InvalidValue {
            flag: "--control-instance",
            reason: "path traversal segments are not allowed".to_owned(),
        });
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(CliError::InvalidValue {
            flag: "--control-instance",
            reason: "instance id must contain only ASCII `[A-Za-z0-9._-]`".to_owned(),
        });
    }
    Ok(())
}

/// Parses desktop startup arguments from `args` (including `argv[0]`).
pub fn parse_cli_args<I>(args: I) -> Result<CliArgs, CliError>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _ = iter.next();
    let mut out = CliArgs::default();
    let mut count = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = iter.next() {
        count += 1;
        if count > MAX_CLI_ARGS {
            return Err(CliError::InvalidArgument(format!(
                "argument count exceeds limit ({MAX_CLI_ARGS})"
            )));
        }
        if arg.contains('\0') {
            return Err(CliError::InvalidArgument(
                "argument contains NUL byte".to_owned(),
            ));
        }
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && arg.starts_with("-psn_") {
            continue;
        }
        if !double_dash_only && arg.starts_with("--") {
            apply_cli_flag(&mut out, &arg, &mut iter)?;
        } else {
            assign_positional_path(&mut out, arg)?;
        }
    }

    validate_flag_combinations(&out)?;
    Ok(out)
}

fn apply_cli_flag<I>(out: &mut CliArgs, flag: &str, iter: &mut I) -> Result<(), CliError>
where
    I: Iterator<Item = String>,
{
    match flag {
        "--edit-template" => out.edit_template = true,
        "--headless-probe" => out.headless_probe = true,
        "--no-splash" => out.no_splash = true,
        "--no-start-screen" => out.no_start_screen = true,
        "--no-onboarding" => out.no_onboarding = true,
        "--no-update-check" => out.no_update_check = true,
        "--new-from-template" => {
            out.new_from_template = Some(next_path_value("--new-from-template", iter)?);
        }
        "--open-as-copy" => {
            out.open_as_copy = Some(next_path_value("--open-as-copy", iter)?);
        }
        "--chrome-mode" => {
            let raw = next_flag_value("--chrome-mode", iter)?;
            out.chrome_mode = Some(parse_chrome_mode(&raw)?);
        }
        "--locale" => {
            let raw = next_flag_value("--locale", iter)?;
            out.locale = Some(parse_locale_flag(&raw)?);
        }
        "--profile-dir" => out.profile_dir = Some(next_path_value("--profile-dir", iter)?),
        "--control" => {
            let raw = next_flag_value("--control", iter)?;
            out.control_port = Some(raw.parse::<u16>().map_err(|_| CliError::InvalidValue {
                flag: "--control",
                reason: format!("expected TCP port 0..=65535, got `{raw}`"),
            })?);
        }
        "--control-instance" => {
            let raw = next_flag_value("--control-instance", iter)?;
            validate_control_instance_id(&raw)?;
            out.control_instance = Some(raw);
        }
        "--automation-confined" => out.automation_confined = true,
        "--automation-read-root" => {
            out.automation_confined = true;
            out.automation_read_roots
                .push(next_path_value("--automation-read-root", iter)?);
        }
        "--automation-write-root" => {
            out.automation_confined = true;
            out.automation_write_roots
                .push(next_path_value("--automation-write-root", iter)?);
        }
        "--smoke-exit-ms" => {
            let raw = next_flag_value("--smoke-exit-ms", iter)?;
            out.smoke_exit_ms = Some(raw.parse::<u64>().map_err(|_| CliError::InvalidValue {
                flag: "--smoke-exit-ms",
                reason: format!("expected non-negative millisecond integer, got `{raw}`"),
            })?);
        }
        unknown => {
            return Err(CliError::InvalidArgument(format!(
                "unknown flag `{unknown}`"
            )));
        }
    }
    Ok(())
}

fn next_flag_value<I>(flag: &'static str, iter: &mut I) -> Result<String, CliError>
where
    I: Iterator<Item = String>,
{
    let val = iter.next().ok_or(CliError::MissingValue(flag))?;
    if val.contains('\0') {
        return Err(CliError::InvalidValue {
            flag,
            reason: "value contains NUL byte".to_owned(),
        });
    }
    Ok(val)
}

fn next_path_value<I>(flag: &'static str, iter: &mut I) -> Result<PathBuf, CliError>
where
    I: Iterator<Item = String>,
{
    let raw = next_flag_value(flag, iter)?;
    if raw.is_empty() {
        return Err(CliError::InvalidValue {
            flag,
            reason: "path must not be empty".to_owned(),
        });
    }
    Ok(PathBuf::from(raw))
}

fn parse_chrome_mode(raw: &str) -> Result<ChromeMode, CliError> {
    match raw {
        "modern" | "modernRibbon" => Ok(ChromeMode::ModernRibbon),
        "classic" | "classicMenus" => Ok(ChromeMode::ClassicMenus),
        _ => Err(CliError::InvalidValue {
            flag: "--chrome-mode",
            reason: format!("expected `modern` or `classic`, got `{raw}`"),
        }),
    }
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

fn decode_percent_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let hi = hex_nibble(*bytes.get(idx + 1)?)?;
            let lo = hex_nibble(*bytes.get(idx + 2)?)?;
            let decoded = (hi << 4) | lo;
            if decoded == 0 {
                return None;
            }
            out.push(decoded);
            idx += 3;
        } else {
            if bytes[idx] == 0 {
                return None;
            }
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || matches!(bytes[3], b'/' | b'\\'))
}

/// Decodes a `file://` URI (used by macOS LaunchServices and Linux `%U` desktop launchers)
/// into a local [`PathBuf`], returning `None` for non-`file://` or malformed URIs.
#[must_use]
pub fn decode_file_uri(raw: &str) -> Option<PathBuf> {
    let prefix = raw.get(..7)?;
    if !prefix.eq_ignore_ascii_case("file://") {
        return None;
    }
    let after_scheme = &raw[7..];
    let slash_idx = after_scheme.find('/')?;
    let (host, raw_path) = (&after_scheme[..slash_idx], &after_scheme[slash_idx..]);

    let decoded_path = decode_percent_utf8(raw_path)?;
    if decoded_path.is_empty() {
        return None;
    }

    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        if has_windows_drive_prefix(&decoded_path) {
            return Some(PathBuf::from(&decoded_path[1..]));
        }
        return Some(PathBuf::from(decoded_path));
    }

    let decoded_host = decode_percent_utf8(host)?;
    if decoded_host.is_empty() {
        return None;
    }
    let unc_rel = decoded_path.replace('/', "\\");
    Some(PathBuf::from(format!("\\\\{decoded_host}{unc_rel}")))
}

fn parse_positional_path(raw: String) -> Result<PathBuf, CliError> {
    if raw.is_empty() {
        return Err(CliError::InvalidArgument(
            "document path must not be empty".to_owned(),
        ));
    }
    if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("file://") {
        return decode_file_uri(&raw)
            .ok_or_else(|| CliError::InvalidArgument(format!("invalid file URI `{raw}`")));
    }
    Ok(PathBuf::from(raw))
}

fn assign_positional_path(out: &mut CliArgs, raw: String) -> Result<(), CliError> {
    let path = parse_positional_path(raw)?;
    if out.open_path.is_none() {
        out.open_path = Some(path);
    } else {
        out.extra_open_paths.push(path);
    }
    Ok(())
}

fn validate_flag_combinations(out: &CliArgs) -> Result<(), CliError> {
    if out.open_path.is_some() && out.new_from_template.is_some() {
        return Err(CliError::InvalidArgument(
            "cannot combine a positional document path with `--new-from-template`".to_owned(),
        ));
    }
    if out.edit_template && out.new_from_template.is_some() {
        return Err(CliError::InvalidArgument(
            "`--edit-template` cannot be combined with `--new-from-template`".to_owned(),
        ));
    }
    if out.open_as_copy.is_some()
        && (out.open_path.is_some() || out.new_from_template.is_some() || out.edit_template)
    {
        return Err(CliError::InvalidArgument(
            "`--open-as-copy` cannot be combined with positional paths, `--new-from-template`, or `--edit-template`".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
                profile_dir: Some(PathBuf::from("C:\\tmp\\profile")),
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
        assert!(
            parse_cli_args(args(&["rocx", "a.docx", "--new-from-template", "b.dotx"])).is_err()
        );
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
            parse_cli_args(args(&["rocx", "--edit-template", "--open-as-copy", "b.dotx"])).is_err()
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

        let smoke = parse_cli_args(args(&["rocx", "--smoke-exit-ms", "150"]))
            .expect("parse --smoke-exit-ms");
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
        let controlled =
            parse_cli_args(args(&["rocx", "--control", "7981"])).expect("parse --control");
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
        assert!(std::mem::size_of::<CliArgs>() <= 256);
    }
}
