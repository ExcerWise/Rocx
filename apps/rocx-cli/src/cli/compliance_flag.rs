use std::path::PathBuf;

use rocx_api::ComplianceDomain;

use super::{
    CliCommand, CliError, CommonTargetFlags, ComplianceAction, ComplianceArgs, HelpTopic,
    is_help_flag, next_flag_value, next_path_value, set_once_flag, set_once_opt,
};

const MAX_REPEATED_COMPLIANCE_FLAGS: usize = 64;

pub(super) fn parse_compliance(tokens: &[String]) -> Result<CliCommand, CliError> {
    let Some(first) = tokens.first() else {
        return Err(CliError::Conflict(
            "`compliance` requires an action: list, export, validate, or check".to_owned(),
        ));
    };
    if is_help_flag(first) {
        return Ok(CliCommand::Help(HelpTopic::Compliance));
    }
    let rest = tokens.get(1..).unwrap_or(&[]);
    match first.as_str() {
        "list" => parse_compliance_list(rest),
        "export" => parse_compliance_export(rest),
        "validate" => parse_compliance_validate(rest),
        "check" => parse_compliance_check(rest),
        unknown => Err(CliError::InvalidArgument(format!(
            "unknown `compliance` action `{unknown}`; expected list, export, validate, or check"
        ))),
    }
}

fn parse_compliance_list(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut common = CommonTargetFlags::default();
    let mut json = false;
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::Compliance));
        }
        if !double_dash_only && arg == "--json" {
            set_once_flag(&mut json, "--json")?;
        } else if !double_dash_only && arg.starts_with('-') {
            if !common.try_apply_flag(arg, tokens, &mut idx)? {
                return Err(CliError::InvalidArgument(format!(
                    "unknown `compliance list` flag `{arg}`"
                )));
            }
        } else {
            return Err(CliError::InvalidArgument(format!(
                "unexpected positional argument `{arg}` for `compliance list`"
            )));
        }
    }

    let common = common.finalize()?;
    Ok(CliCommand::Compliance(Box::new(ComplianceArgs {
        action: ComplianceAction::List,
        target: common.target,
        profile_dir: common.profile_dir,
        locale: common.locale,
        author: common.author,
        sandbox: common.sandbox.flags,
        json,
    })))
}

fn parse_compliance_export(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut common = CommonTargetFlags::default();
    let mut pack_id: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut json = false;
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::Compliance));
        }
        if !double_dash_only && arg.starts_with('-') {
            if common.try_apply_flag(arg, tokens, &mut idx)? {
                continue;
            }
            match arg.as_str() {
                "--out" => {
                    let path = next_path_value(tokens, &mut idx, "--out")?;
                    set_once_opt(&mut out, "--out", path)?;
                }
                "--json" => set_once_flag(&mut json, "--json")?,
                unknown => {
                    return Err(CliError::InvalidArgument(format!(
                        "unknown `compliance export` flag `{unknown}`"
                    )));
                }
            }
        } else if arg.is_empty() {
            return Err(CliError::InvalidArgument(
                "pack identifier must not be empty".to_owned(),
            ));
        } else if pack_id.is_none() {
            pack_id = Some(arg.clone());
        } else {
            return Err(CliError::InvalidArgument(format!(
                "unexpected extra positional argument `{arg}` for `compliance export`"
            )));
        }
    }

    let pack_id = pack_id
        .ok_or_else(|| CliError::Conflict("`compliance export` requires `<pack-id>`".to_owned()))?;
    let common = common.finalize()?;
    Ok(CliCommand::Compliance(Box::new(ComplianceArgs {
        action: ComplianceAction::Export { pack_id, out },
        target: common.target,
        profile_dir: common.profile_dir,
        locale: common.locale,
        author: common.author,
        sandbox: common.sandbox.flags,
        json,
    })))
}

fn parse_compliance_validate(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut common = CommonTargetFlags::default();
    let mut path: Option<PathBuf> = None;
    let mut sample_text: Option<String> = None;
    let mut sample_lang: Option<String> = None;
    let mut json = false;
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::Compliance));
        }
        if !double_dash_only && arg.starts_with('-') {
            if common.try_apply_flag(arg, tokens, &mut idx)? {
                continue;
            }
            match arg.as_str() {
                "--sample-text" => {
                    let val = next_flag_value(tokens, &mut idx, "--sample-text")?.to_owned();
                    set_once_opt(&mut sample_text, "--sample-text", val)?;
                }
                "--sample-lang" => {
                    let val = next_flag_value(tokens, &mut idx, "--sample-lang")?.to_owned();
                    set_once_opt(&mut sample_lang, "--sample-lang", val)?;
                }
                "--json" => set_once_flag(&mut json, "--json")?,
                unknown => {
                    return Err(CliError::InvalidArgument(format!(
                        "unknown `compliance validate` flag `{unknown}`"
                    )));
                }
            }
        } else if arg.is_empty() {
            return Err(CliError::InvalidArgument(
                "pack path must not be empty".to_owned(),
            ));
        } else if path.is_none() {
            path = Some(PathBuf::from(arg));
        } else {
            return Err(CliError::InvalidArgument(format!(
                "unexpected extra positional argument `{arg}` for `compliance validate`"
            )));
        }
    }

    let path = path.ok_or_else(|| {
        CliError::Conflict("`compliance validate` requires `<pack.json>`".to_owned())
    })?;
    let common = common.finalize()?;
    Ok(CliCommand::Compliance(Box::new(ComplianceArgs {
        action: ComplianceAction::Validate {
            path,
            sample_text,
            sample_lang,
        },
        target: common.target,
        profile_dir: common.profile_dir,
        locale: common.locale,
        author: common.author,
        sandbox: common.sandbox.flags,
        json,
    })))
}

fn parse_compliance_check(tokens: &[String]) -> Result<CliCommand, CliError> {
    let mut common = CommonTargetFlags::default();
    let mut packs = Vec::new();
    let mut enable_packs = Vec::new();
    let mut domain: Option<ComplianceDomain> = None;
    let mut json = false;
    let mut idx = 0usize;
    let mut double_dash_only = false;

    while let Some(arg) = tokens.get(idx) {
        idx += 1;
        if !double_dash_only && arg == "--" {
            double_dash_only = true;
            continue;
        }
        if !double_dash_only && is_help_flag(arg) {
            return Ok(CliCommand::Help(HelpTopic::Compliance));
        }
        if !double_dash_only && arg.starts_with('-') {
            if common.try_apply_flag(arg, tokens, &mut idx)? {
                continue;
            }
            match arg.as_str() {
                "--pack" => {
                    if packs.len() >= MAX_REPEATED_COMPLIANCE_FLAGS {
                        return Err(CliError::Conflict(format!(
                            "`--pack` exceeds limit ({MAX_REPEATED_COMPLIANCE_FLAGS})"
                        )));
                    }
                    packs.push(next_path_value(tokens, &mut idx, "--pack")?);
                }
                "--enable-pack" => {
                    if enable_packs.len() >= MAX_REPEATED_COMPLIANCE_FLAGS {
                        return Err(CliError::Conflict(format!(
                            "`--enable-pack` exceeds limit ({MAX_REPEATED_COMPLIANCE_FLAGS})"
                        )));
                    }
                    let id = next_flag_value(tokens, &mut idx, "--enable-pack")?;
                    if id.trim().is_empty() {
                        return Err(CliError::InvalidValue {
                            flag: "--enable-pack",
                            reason: "pack id must not be empty".to_owned(),
                        });
                    }
                    enable_packs.push(id.trim().to_owned());
                }
                "--domain" => {
                    let raw = next_flag_value(tokens, &mut idx, "--domain")?;
                    let parsed = parse_compliance_domain(raw)?;
                    set_once_opt(&mut domain, "--domain", parsed)?;
                }
                "--json" => set_once_flag(&mut json, "--json")?,
                unknown => {
                    return Err(CliError::InvalidArgument(format!(
                        "unknown `compliance check` flag `{unknown}`"
                    )));
                }
            }
        } else {
            common.apply_positional(arg)?;
        }
    }

    let common = common.finalize()?;
    Ok(CliCommand::Compliance(Box::new(ComplianceArgs {
        action: ComplianceAction::Check {
            packs,
            enable_packs,
            domain,
        },
        target: common.target,
        profile_dir: common.profile_dir,
        locale: common.locale,
        author: common.author,
        sandbox: common.sandbox.flags,
        json,
    })))
}

fn parse_compliance_domain(raw: &str) -> Result<ComplianceDomain, CliError> {
    match raw {
        "writing" => Ok(ComplianceDomain::Writing),
        "orthography" => Ok(ComplianceDomain::Orthography),
        "typography" => Ok(ComplianceDomain::Typography),
        "layout" => Ok(ComplianceDomain::Layout),
        "structure" => Ok(ComplianceDomain::Structure),
        other => Err(CliError::InvalidValue {
            flag: "--domain",
            reason: format!(
                "expected writing|orthography|typography|layout|structure, got `{other}`"
            ),
        }),
    }
}
