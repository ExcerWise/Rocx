//! Subcommand execution handlers and shared sandbox/client/output helpers.

pub mod convert;
pub mod inspect;
pub mod mail_merge;
pub mod run;

use std::io::Write;
use std::path::PathBuf;

use rocx_api::{
    ApiConfig, ApiError, AuthorIdentity, DocxClient, Locale, PathSandbox, TemplateOpenMode,
};
use serde::Serialize;

use crate::cli::{SandboxFlags, TargetSpec};
use crate::exit_code::{ExitCode, map_api_error};

/// Builds the automation [`PathSandbox`] for `convert`, `inspect`, and `run`.
///
/// Mirrors `apps/rocx` startup behavior: unrestricted unless `--automation-confined`,
/// `--automation-read-root`, or `--automation-write-root` was supplied.
#[must_use]
pub fn build_automation_sandbox(flags: &SandboxFlags) -> PathSandbox {
    flags.to_sandbox()
}

/// Re-validates an [`AuthorIdentity`] using [`AuthorIdentity::new`].
pub fn validate_author_identity(author: &AuthorIdentity) -> Result<AuthorIdentity, ApiError> {
    let initials = (!author.initials.is_empty()).then_some(author.initials.as_str());
    AuthorIdentity::new(&author.name, initials)
        .map_err(|err| ApiError::InvalidArgument(err.to_string()))
}

/// Builds a validated [`ApiConfig`] for headless `DocxClient` initialization.
pub fn build_api_config(
    sandbox: PathSandbox,
    locale: Option<Locale>,
    author: Option<&AuthorIdentity>,
    template_open_mode: Option<TemplateOpenMode>,
    version_profile_dir: Option<PathBuf>,
) -> Result<ApiConfig, ApiError> {
    let validated_author = author.map(validate_author_identity).transpose()?;
    Ok(ApiConfig {
        sandbox,
        locale: locale.unwrap_or(Locale::En),
        author: validated_author,
        template_open_mode: template_open_mode.unwrap_or(TemplateOpenMode::OpenAsNewDocument),
        version_profile_dir,
        ..ApiConfig::default()
    })
}

/// Applies `--sandbox-tier` and `--skip-embedded-media` from `flags` onto `cfg`.
#[must_use]
pub fn with_sandbox_worker_flags(mut cfg: ApiConfig, flags: &SandboxFlags) -> ApiConfig {
    cfg.sandbox_tier = flags.sandbox_tier;
    cfg.skip_embedded_media = flags.skip_embedded_media;
    cfg
}

/// Opens a [`DocxClient`] for `target` using `config` for headless modes or loopback TCP for
/// [`TargetSpec::Connect`].
pub fn open_target_client(target: &TargetSpec, config: ApiConfig) -> Result<DocxClient, ApiError> {
    match target {
        TargetSpec::Blank => DocxClient::new_blank(config),
        TargetSpec::File(path) => DocxClient::open(path, config),
        TargetSpec::FromTemplate(path) => DocxClient::open_from_template(path.as_deref(), config),
        TargetSpec::Connect(opts) => DocxClient::connect(opts.clone()),
    }
}

/// Writes an [`ApiError`] diagnostic to `err_out` and returns its mapped [`ExitCode`].
pub fn report_api_error<E: Write>(err_out: &mut E, context: &str, err: &ApiError) -> ExitCode {
    let _ = writeln!(err_out, "rocx-cli {context}: {err}");
    map_api_error(err)
}

/// Serializes `value` as a single compact JSON line to `out` and flushes.
pub fn write_json_line<W: Write, E: Write, T: Serialize>(
    out: &mut W,
    err_out: &mut E,
    value: &T,
) -> ExitCode {
    let json = match serde_json::to_string(value) {
        Ok(json) => json,
        Err(err) => {
            let _ = writeln!(err_out, "rocx-cli: failed to serialize JSON output: {err}");
            return ExitCode::IoOrConnection;
        }
    };
    write_output_line(out, err_out, &json)
}

/// Writes one line of text to `out` and flushes.
pub fn write_output_line<W: Write, E: Write>(out: &mut W, err_out: &mut E, line: &str) -> ExitCode {
    if let Err(err) = writeln!(out, "{line}").and_then(|()| out.flush()) {
        let _ = writeln!(err_out, "rocx-cli: failed to write stdout: {err}");
        return ExitCode::IoOrConnection;
    }
    ExitCode::Success
}

#[cfg(test)]
mod tests {
    use rocx_api::AuthorIdentity;

    use super::{build_api_config, build_automation_sandbox, report_api_error};
    use crate::ExitCode;
    use crate::cli::SandboxFlags;

    #[test]
    fn sandbox_and_api_config_helpers_enforce_confinement_and_author_validation() {
        let auto_default = build_automation_sandbox(&SandboxFlags::default());
        assert!(!auto_default.is_confined());

        let auto_confined = build_automation_sandbox(&SandboxFlags {
            confined: true,
            ..SandboxFlags::default()
        });
        assert!(auto_confined.is_confined());
        assert!(auto_confined.read_roots().is_empty());
        assert!(auto_confined.write_roots().is_empty());

        let bad_author = AuthorIdentity {
            name: "   ".to_owned(),
            initials: String::new(),
        };
        let err = build_api_config(auto_confined, None, Some(&bad_author), None, None)
            .expect_err("blank author must fail");
        let mut err_buf = Vec::new();
        assert_eq!(
            report_api_error(&mut err_buf, "test", &err),
            ExitCode::BadRequest
        );
        assert!(!err_buf.is_empty());
    }
}
