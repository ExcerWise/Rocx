use std::collections::{BTreeMap, BTreeSet};

use regex::{Regex, RegexBuilder};
use rocx_contracts::CompliancePackMode;

use crate::ProofError;
use crate::compliance::schema::{
    CompiledCompliancePack, CompiledRuleRegexes, CompiledZoneRegexes, ComplianceMatcher,
    ComplianceRuleDef, ComplianceRulePack, CrossReferenceMode, LengthRangeSpec, LengthSpec,
    LineSpacingConstraint, MarginsSpec, NumericRangeSpec, PaperSpec, ZoneSelector,
};
use crate::language::LanguageTag;
use crate::limits::{
    MAX_COMPLIANCE_EXCLUDE_PATTERNS_PER_RULE, MAX_COMPLIANCE_PACK_BYTES,
    MAX_COMPLIANCE_REGEX_COMPILE_BYTES, MAX_COMPLIANCE_REGEX_DFA_BYTES,
    MAX_COMPLIANCE_REGEX_PATTERN_BYTES, MAX_COMPLIANCE_REGEX_PER_PACK,
    MAX_COMPLIANCE_RULES_PER_PACK, MAX_COMPLIANCE_TERMS_PER_PACK, MAX_COMPLIANCE_ZONES_PER_PACK,
};
use crate::packs::{is_valid_canonical_bcp47, parse_strict_bcp47_tag};

const MAX_PACK_ID_BYTES: usize = 96;
const MAX_RULE_ID_BYTES: usize = 128;
const MAX_VERSION_BYTES: usize = 64;

const WINDOWS_RESERVED_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validates that `id` is a safe compliance pack slug usable as a filename stem.
#[must_use]
pub fn is_valid_pack_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_PACK_ID_BYTES || id.contains("..") {
        return false;
    }
    let mut bytes = id.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    if !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        return false;
    }
    let stem = id.split('.').next().unwrap_or(id);
    !WINDOWS_RESERVED_STEMS
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// Parses a [`LengthSpec`] (`cm`, `mm`, `in`, or `pt`) into exact twips (`1 pt = 20 twips`).
pub fn parse_length_to_twips(spec: &LengthSpec) -> Result<i32, ProofError> {
    let (value, unit) = match spec {
        LengthSpec::Text(raw) => parse_length_text(raw)?,
        LengthSpec::Object { value, unit } => (*value, unit.trim().to_ascii_lowercase()),
    };
    if !value.is_finite() || value < 0.0 {
        return Err(ProofError::InvalidCompliancePack(format!(
            "length value `{value}` must be finite and non-negative"
        )));
    }
    let pt = match unit.as_str() {
        "pt" => value,
        "in" => value * 72.0,
        "cm" => value * (72.0 / 2.54),
        "mm" => value * (72.0 / 25.4),
        other => {
            return Err(ProofError::InvalidCompliancePack(format!(
                "unsupported length unit `{other}`; expected cm, mm, in, or pt"
            )));
        }
    };
    let twips = (pt * 20.0).round();
    if !twips.is_finite() || twips > f64::from(i32::MAX) {
        return Err(ProofError::InvalidCompliancePack(
            "length value overflows twips bounds".to_owned(),
        ));
    }
    Ok(twips as i32)
}

fn parse_length_text(raw: &str) -> Result<(f64, String), ProofError> {
    let trimmed = raw.trim();
    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .ok_or_else(|| {
            ProofError::InvalidCompliancePack(format!(
                "length `{raw}` is missing a unit (cm, mm, in, or pt)"
            ))
        })?;
    let (num_part, unit_part) = trimmed.split_at(split_idx);
    let value = num_part.trim().parse::<f64>().map_err(|err| {
        ProofError::InvalidCompliancePack(format!("invalid length number `{raw}`: {err}"))
    })?;
    Ok((value, unit_part.trim().to_ascii_lowercase()))
}

/// Parses, validates, and precompiles a JSON compliance rule package (supports BCP-47 and `"*"`).
pub fn parse_and_compile_pack(raw_json: &str) -> Result<CompiledCompliancePack, ProofError> {
    if raw_json.len() > MAX_COMPLIANCE_PACK_BYTES {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "compliance pack ({} bytes) exceeds MAX_COMPLIANCE_PACK_BYTES ({MAX_COMPLIANCE_PACK_BYTES})",
            raw_json.len()
        )));
    }

    let mut pack: ComplianceRulePack = serde_json::from_str(raw_json).map_err(|err| {
        ProofError::InvalidCompliancePack(format!("malformed compliance JSON: {err}"))
    })?;

    validate_pack_header(&mut pack)?;

    let mut regex_count = 0usize;
    let mut term_count = 0usize;
    let mut zone_regexes = BTreeMap::new();
    for (zone_name, selector) in &pack.zones {
        if zone_name.trim().is_empty() {
            return Err(ProofError::InvalidCompliancePack(
                "compliance zone name must not be empty".to_owned(),
            ));
        }
        let compiled_zone = compile_zone_selector(zone_name, selector, &mut regex_count)?;
        zone_regexes.insert(zone_name.clone(), compiled_zone);
    }

    let mut seen_ids = BTreeSet::new();
    let mut rule_regexes = Vec::with_capacity(pack.rules.len());
    for rule in &pack.rules {
        let compiled =
            validate_and_compile_rule(rule, &mut seen_ids, &mut regex_count, &mut term_count)?;
        rule_regexes.push(compiled);
    }

    Ok(CompiledCompliancePack {
        pack,
        rule_regexes,
        zone_regexes,
    })
}

/// Parses and validates a BCP-47-scoped JSON compliance rule package (legacy entry point).
pub fn parse_and_validate_pack(
    raw_json: &str,
) -> Result<(LanguageTag, ComplianceRulePack), ProofError> {
    let compiled = parse_and_compile_pack(raw_json)?;
    if compiled.pack.language == "*" {
        return Err(ProofError::InvalidCompliancePack(
            "language `*` requires `parse_and_compile_pack`".to_owned(),
        ));
    }
    let tag = parse_strict_bcp47_tag(&compiled.pack.language)?;
    Ok((tag, compiled.pack))
}

fn validate_pack_header(pack: &mut ComplianceRulePack) -> Result<(), ProofError> {
    if !matches!(pack.schema_version, 1 | 2) {
        return Err(ProofError::InvalidCompliancePack(format!(
            "unsupported compliance pack schemaVersion {}; expected 1 or 2",
            pack.schema_version
        )));
    }
    if !is_valid_pack_id(&pack.id) {
        return Err(ProofError::InvalidCompliancePack(format!(
            "invalid compliance pack id `{}`",
            pack.id
        )));
    }
    if pack.version.trim().is_empty() || pack.version.len() > MAX_VERSION_BYTES {
        return Err(ProofError::InvalidCompliancePack(
            "compliance pack `version` must be non-empty and <= 64 bytes".to_owned(),
        ));
    }
    validate_pack_language_and_mode(pack)?;

    if pack.zones.len() > MAX_COMPLIANCE_ZONES_PER_PACK {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "compliance pack zone count {} exceeds MAX_COMPLIANCE_ZONES_PER_PACK ({MAX_COMPLIANCE_ZONES_PER_PACK})",
            pack.zones.len()
        )));
    }
    if pack.rules.len() > MAX_COMPLIANCE_RULES_PER_PACK {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "compliance pack rule count {} exceeds MAX_COMPLIANCE_RULES_PER_PACK ({MAX_COMPLIANCE_RULES_PER_PACK})",
            pack.rules.len()
        )));
    }
    let extend_has_payload = pack.mode == CompliancePackMode::Extend
        && (!pack.disabled_rule_ids.is_empty() || !pack.zones.is_empty());
    if pack.rules.is_empty() && !extend_has_payload {
        return Err(ProofError::InvalidCompliancePack(
            "compliance pack must contain at least one rule".to_owned(),
        ));
    }
    Ok(())
}

fn validate_pack_language_and_mode(pack: &mut ComplianceRulePack) -> Result<(), ProofError> {
    if pack.language.trim() == "*" {
        pack.language = "*".to_owned();
        if pack.mode != CompliancePackMode::Additive {
            return Err(ProofError::InvalidCompliancePack(
                "language `*` requires mode `additive`".to_owned(),
            ));
        }
    } else {
        let tag = parse_strict_bcp47_tag(&pack.language).map_err(|err| {
            ProofError::InvalidCompliancePack(format!(
                "invalid pack language `{}`: {err}",
                pack.language
            ))
        })?;
        if !is_valid_canonical_bcp47(tag.as_str()) {
            return Err(ProofError::InvalidCompliancePack(format!(
                "non-canonical BCP-47 language tag `{}`",
                tag.as_str()
            )));
        }
        pack.language = tag.as_str().to_owned();
    }

    match pack.mode {
        CompliancePackMode::Extend => {
            let Some(ref target) = pack.extends else {
                return Err(ProofError::InvalidCompliancePack(
                    "mode `extend` requires `extends` pack id".to_owned(),
                ));
            };
            if !is_valid_pack_id(target) || target == &pack.id {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "invalid `extends` target pack id `{target}`"
                )));
            }
        }
        CompliancePackMode::Replace | CompliancePackMode::Additive => {
            if pack.extends.is_some() {
                return Err(ProofError::InvalidCompliancePack(
                    "`extends` is only allowed when mode is `extend`".to_owned(),
                ));
            }
            if !pack.disabled_rule_ids.is_empty() {
                return Err(ProofError::InvalidCompliancePack(
                    "`disabledRuleIds` is only allowed when mode is `extend`".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

fn compile_bounded_regex(
    label: &str,
    pattern: &str,
    case_insensitive: bool,
    unicode: bool,
    regex_count: &mut usize,
) -> Result<Regex, ProofError> {
    if pattern.is_empty() {
        return Err(ProofError::InvalidCompliancePack(format!(
            "{label} regex pattern must not be empty"
        )));
    }
    if pattern.len() > MAX_COMPLIANCE_REGEX_PATTERN_BYTES {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "{label} regex pattern ({} bytes) exceeds MAX_COMPLIANCE_REGEX_PATTERN_BYTES ({MAX_COMPLIANCE_REGEX_PATTERN_BYTES})",
            pattern.len()
        )));
    }
    let next_count = regex_count.saturating_add(1);
    if next_count > MAX_COMPLIANCE_REGEX_PER_PACK {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "compiled regex count exceeds MAX_COMPLIANCE_REGEX_PER_PACK ({MAX_COMPLIANCE_REGEX_PER_PACK})"
        )));
    }
    let compiled = RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .unicode(unicode)
        .size_limit(MAX_COMPLIANCE_REGEX_COMPILE_BYTES)
        .dfa_size_limit(MAX_COMPLIANCE_REGEX_DFA_BYTES)
        .build()
        .map_err(|err| {
            ProofError::InvalidCompliancePack(format!("{label} invalid regex: {err}"))
        })?;
    *regex_count = next_count;
    Ok(compiled)
}

fn compile_zone_selector(
    zone_name: &str,
    selector: &ZoneSelector,
    regex_count: &mut usize,
) -> Result<CompiledZoneRegexes, ProofError> {
    let mut out = CompiledZoneRegexes::default();
    match selector {
        ZoneSelector::SectionByHeading {
            heading_regex,
            end_heading_regex,
            end_paragraph_regex,
            ..
        } => {
            out.heading_regex = Some(compile_bounded_regex(
                &format!("zone `{zone_name}`.headingRegex"),
                heading_regex,
                false,
                true,
                regex_count,
            )?);
            if let Some(pat) = end_heading_regex {
                out.end_heading_regex = Some(compile_bounded_regex(
                    &format!("zone `{zone_name}`.endHeadingRegex"),
                    pat,
                    false,
                    true,
                    regex_count,
                )?);
            }
            if let Some(pat) = end_paragraph_regex {
                out.end_paragraph_regex = Some(compile_bounded_regex(
                    &format!("zone `{zone_name}`.endParagraphRegex"),
                    pat,
                    false,
                    true,
                    regex_count,
                )?);
            }
        }
        ZoneSelector::ParagraphPredicate {
            text_regex,
            min_indent_left,
            max_indent_left,
            ..
        } => {
            if let Some(pat) = text_regex {
                out.text_regex = Some(compile_bounded_regex(
                    &format!("zone `{zone_name}`.textRegex"),
                    pat,
                    false,
                    true,
                    regex_count,
                )?);
            }
            if let Some(spec) = min_indent_left {
                let _ = parse_length_to_twips(spec)?;
            }
            if let Some(spec) = max_indent_left {
                let _ = parse_length_to_twips(spec)?;
            }
        }
    }
    Ok(out)
}

fn validate_and_compile_rule(
    rule: &ComplianceRuleDef,
    seen_ids: &mut BTreeSet<String>,
    regex_count: &mut usize,
    term_count: &mut usize,
) -> Result<CompiledRuleRegexes, ProofError> {
    if rule.id.trim().is_empty()
        || rule.id.len() > MAX_RULE_ID_BYTES
        || rule.title.trim().is_empty()
        || rule.description.trim().is_empty()
        || rule.source_ref.trim().is_empty()
    {
        return Err(ProofError::InvalidCompliancePack(
            "compliance rule id, title, description, and sourceRef must not be empty".to_owned(),
        ));
    }
    if !seen_ids.insert(rule.id.clone()) {
        return Err(ProofError::InvalidCompliancePack(format!(
            "duplicate compliance rule id `{}`",
            rule.id
        )));
    }
    if rule.exclude_patterns.len() > MAX_COMPLIANCE_EXCLUDE_PATTERNS_PER_RULE {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "rule `{}` excludePatterns count exceeds {MAX_COMPLIANCE_EXCLUDE_PATTERNS_PER_RULE}",
            rule.id
        )));
    }

    let mut compiled = CompiledRuleRegexes::default();
    for pat in &rule.exclude_patterns {
        compiled.exclude_regexes.push(compile_bounded_regex(
            &format!("rule `{}` excludePatterns", rule.id),
            pat,
            false,
            true,
            regex_count,
        )?);
    }

    validate_matcher(
        &rule.id,
        &rule.matcher,
        regex_count,
        term_count,
        &mut compiled,
    )?;
    Ok(compiled)
}

/// Parses a `#RRGGBB` hex color string into `[r, g, b]`.
pub fn parse_hex_color_rgb(raw: &str) -> Result<[u8; 3], ProofError> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ProofError::InvalidCompliancePack(format!(
            "invalid hex color `{raw}`; expected `#RRGGBB`"
        )));
    }
    let r = u8::from_str_radix(&hex[0..2], 16)
        .map_err(|_| ProofError::InvalidCompliancePack(format!("invalid hex color `{raw}`")))?;
    let g = u8::from_str_radix(&hex[2..4], 16)
        .map_err(|_| ProofError::InvalidCompliancePack(format!("invalid hex color `{raw}`")))?;
    let b = u8::from_str_radix(&hex[4..6], 16)
        .map_err(|_| ProofError::InvalidCompliancePack(format!("invalid hex color `{raw}`")))?;
    Ok([r, g, b])
}

fn validate_numeric_range(label: &str, spec: Option<&NumericRangeSpec>) -> Result<(), ProofError> {
    let Some(s) = spec else {
        return Ok(());
    };
    if s.exact.is_none() && s.min.is_none() && s.max.is_none() {
        return Err(ProofError::InvalidCompliancePack(format!(
            "{label} must specify exact, min, or max"
        )));
    }
    for v in [s.exact, s.min, s.max, s.tolerance].into_iter().flatten() {
        if !v.is_finite() || v < 0.0 {
            return Err(ProofError::InvalidCompliancePack(format!(
                "{label} value `{v}` must be finite and non-negative"
            )));
        }
    }
    if let (Some(min), Some(max)) = (s.min, s.max)
        && min > max
    {
        return Err(ProofError::InvalidCompliancePack(format!(
            "{label} min ({min}) exceeds max ({max})"
        )));
    }
    Ok(())
}

fn validate_length_range(label: &str, spec: Option<&LengthRangeSpec>) -> Result<(), ProofError> {
    let Some(s) = spec else {
        return Ok(());
    };
    if s.exact.is_none() && s.min.is_none() && s.max.is_none() {
        return Err(ProofError::InvalidCompliancePack(format!(
            "{label} must specify exact, min, or max"
        )));
    }
    if let Some(ref ex) = s.exact {
        let _ = parse_length_to_twips(ex)?;
    }
    if let Some(ref min) = s.min {
        let _ = parse_length_to_twips(min)?;
    }
    if let Some(ref max) = s.max {
        let _ = parse_length_to_twips(max)?;
    }
    if let Some(ref tol) = s.tolerance {
        let _ = parse_length_to_twips(tol)?;
    }
    Ok(())
}

fn validate_line_spacing(
    label: &str,
    spec: Option<&LineSpacingConstraint>,
) -> Result<(), ProofError> {
    let Some(s) = spec else {
        return Ok(());
    };
    if s.multiple.is_none() && s.exact.is_none() && s.at_least.is_none() {
        return Err(ProofError::InvalidCompliancePack(format!(
            "{label} must specify multiple, exact, or atLeast"
        )));
    }
    if let Some(mult) = s.multiple
        && (!mult.is_finite() || mult <= 0.0)
    {
        return Err(ProofError::InvalidCompliancePack(format!(
            "{label}.multiple must be finite and > 0"
        )));
    }
    if let Some(ref ex) = s.exact {
        let _ = parse_length_to_twips(ex)?;
    }
    if let Some(ref al) = s.at_least {
        let _ = parse_length_to_twips(al)?;
    }
    Ok(())
}

fn validate_paper_spec(rule_id: &str, paper: &PaperSpec) -> Result<(), ProofError> {
    match paper {
        PaperSpec::Named(name) => {
            if !matches!(name.trim().to_ascii_lowercase().as_str(), "a4" | "letter") {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` unsupported paper name `{name}`; expected A4 or Letter"
                )));
            }
        }
        PaperSpec::Custom {
            width,
            height,
            tolerance,
        } => {
            let _ = parse_length_to_twips(width)?;
            let _ = parse_length_to_twips(height)?;
            if let Some(tol) = tolerance {
                let _ = parse_length_to_twips(tol)?;
            }
        }
    }
    Ok(())
}

fn validate_margins_spec(margins: &MarginsSpec) -> Result<(), ProofError> {
    for spec in [
        margins.top.as_ref(),
        margins.bottom.as_ref(),
        margins.left.as_ref(),
        margins.right.as_ref(),
        margins.tolerance.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        let _ = parse_length_to_twips(spec)?;
    }
    Ok(())
}

fn add_terms(term_count: &mut usize, delta: usize) -> Result<(), ProofError> {
    let next = term_count.saturating_add(delta);
    if next > MAX_COMPLIANCE_TERMS_PER_PACK {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "compliance pack term count exceeds MAX_COMPLIANCE_TERMS_PER_PACK ({MAX_COMPLIANCE_TERMS_PER_PACK})"
        )));
    }
    *term_count = next;
    Ok(())
}

fn validate_matcher(
    rule_id: &str,
    matcher: &ComplianceMatcher,
    regex_count: &mut usize,
    term_count: &mut usize,
    compiled: &mut CompiledRuleRegexes,
) -> Result<(), ProofError> {
    match matcher {
        ComplianceMatcher::Literal { pattern, .. } => {
            if pattern.is_empty() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` literal pattern must not be empty"
                )));
            }
        }
        ComplianceMatcher::PunctuationSpacing { punctuation, .. } => {
            if punctuation.is_empty() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` punctuation list must not be empty"
                )));
            }
        }
        ComplianceMatcher::StraightQuotes {
            open_double,
            close_double,
            open_single,
            close_single,
            ..
        } => {
            if open_double.is_empty()
                || close_double.is_empty()
                || open_single.is_empty()
                || close_single.is_empty()
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` quote delimiters must not be empty"
                )));
            }
        }
        ComplianceMatcher::DashAndSymbol { .. } => {}
        ComplianceMatcher::NumberUnitSpace { units, .. } => {
            if units.is_empty() || units.iter().any(String::is_empty) {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` numberUnitSpace requires non-empty units"
                )));
            }
        }
        ComplianceMatcher::Capitalization {
            forbidden_capitalized_words,
            required_casing,
            require_sentence_initial,
        } => {
            if forbidden_capitalized_words.is_empty()
                && required_casing.is_empty()
                && !*require_sentence_initial
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` capitalization requires words or requireSentenceInitial"
                )));
            }
            if forbidden_capitalized_words.iter().any(String::is_empty)
                || required_casing.iter().any(String::is_empty)
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` capitalization entries must not be empty"
                )));
            }
            add_terms(
                term_count,
                forbidden_capitalized_words
                    .len()
                    .saturating_add(required_casing.len()),
            )?;
        }
        ComplianceMatcher::ScriptPunctuation { replacements, .. } => {
            if replacements.is_empty()
                || replacements
                    .iter()
                    .any(|r| r.replacement.is_empty() || r.message.trim().is_empty())
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` scriptPunctuation requires non-empty replacements"
                )));
            }
        }
        ComplianceMatcher::Terminology {
            entries,
            exact_casing,
        } => {
            if entries.is_empty() && exact_casing.is_empty() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` terminology requires entries or exactCasing"
                )));
            }
            let mut delta = exact_casing.len();
            if exact_casing.iter().any(String::is_empty) {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` terminology exactCasing entries must not be empty"
                )));
            }
            for entry in entries {
                if entry.patterns.is_empty() || entry.patterns.iter().any(String::is_empty) {
                    return Err(ProofError::InvalidCompliancePack(format!(
                        "rule `{rule_id}` terminology entry patterns must not be empty"
                    )));
                }
                delta = delta.saturating_add(entry.patterns.len());
            }
            add_terms(term_count, delta)?;
        }
        ComplianceMatcher::Pattern {
            regex,
            case_insensitive,
            unicode,
            ..
        } => {
            compiled.matcher_regex = Some(compile_bounded_regex(
                &format!("rule `{rule_id}`"),
                regex,
                *case_insensitive,
                *unicode,
                regex_count,
            )?);
        }
        ComplianceMatcher::PairedDelimiter { pairs, .. } => {
            if pairs.is_empty()
                || pairs
                    .iter()
                    .any(|p| p.open.is_empty() || p.close.is_empty() || p.open == p.close)
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` pairedDelimiter requires distinct non-empty pairs"
                )));
            }
        }
        ComplianceMatcher::Whitespace {
            forbid_multiple_spaces,
            forbid_trailing_spaces,
            forbid_tabs,
            forbid_chars,
            replace_chars,
        } => {
            if !*forbid_multiple_spaces
                && !*forbid_trailing_spaces
                && !*forbid_tabs
                && forbid_chars.is_empty()
                && replace_chars.is_empty()
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` whitespace must enable at least one check"
                )));
            }
            if replace_chars.iter().any(|r| r.message.trim().is_empty()) {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` whitespace replaceChars entries require non-empty message"
                )));
            }
        }
        ComplianceMatcher::ParagraphMetrics {
            max_sentence_words,
            max_paragraph_words,
            max_paragraph_sentences,
            max_consecutive_all_caps_words,
            max_exclamation_marks,
        } => {
            if max_sentence_words.is_none()
                && max_paragraph_words.is_none()
                && max_paragraph_sentences.is_none()
                && max_consecutive_all_caps_words.is_none()
                && max_exclamation_marks.is_none()
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` paragraphMetrics must specify at least one bound"
                )));
            }
        }
        ComplianceMatcher::ZoneTypography {
            allowed_font_families,
            forbid_font_families,
            required_style,
            require_bold,
            require_italic,
            require_underline,
            require_all_caps,
            require_small_caps,
            font_size_pt,
            allowed_colors_hex,
            ..
        } => {
            let has_constraint = !allowed_font_families.is_empty()
                || !forbid_font_families.is_empty()
                || required_style.is_some()
                || require_bold.is_some()
                || require_italic.is_some()
                || require_underline.is_some()
                || require_all_caps.is_some()
                || require_small_caps.is_some()
                || font_size_pt.is_some()
                || !allowed_colors_hex.is_empty();
            if !has_constraint {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` zoneTypography must specify at least one constraint"
                )));
            }
            if allowed_font_families.iter().any(|s| s.trim().is_empty())
                || forbid_font_families.iter().any(|s| s.trim().is_empty())
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` font family names must not be empty"
                )));
            }
            validate_numeric_range(
                &format!("rule `{rule_id}` fontSizePt"),
                font_size_pt.as_ref(),
            )?;
            for hex in allowed_colors_hex {
                let _ = parse_hex_color_rgb(hex)?;
            }
        }
        ComplianceMatcher::RunFormat {
            pattern,
            is_regex,
            case_insensitive,
            require_italic,
            require_bold,
            require_underline,
            require_superscript,
            require_subscript,
            allowed_font_families,
            font_size_pt,
        } => {
            if pattern.is_empty() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` runFormat pattern must not be empty"
                )));
            }
            let has_prop = require_italic.is_some()
                || require_bold.is_some()
                || require_underline.is_some()
                || require_superscript.is_some()
                || require_subscript.is_some()
                || !allowed_font_families.is_empty()
                || font_size_pt.is_some();
            if !has_prop {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` runFormat must specify at least one formatting requirement"
                )));
            }
            validate_numeric_range(
                &format!("rule `{rule_id}` fontSizePt"),
                font_size_pt.as_ref(),
            )?;
            if *is_regex {
                compiled.matcher_regex = Some(compile_bounded_regex(
                    &format!("rule `{rule_id}` runFormat"),
                    pattern,
                    *case_insensitive,
                    true,
                    regex_count,
                )?);
            }
        }
        ComplianceMatcher::ParagraphFormat {
            allowed_alignments,
            line_spacing,
            indent_left,
            indent_right,
            indent_first_line,
            indent_hanging,
            space_before,
            space_after,
            require_blank_line_between_entries,
            forbid_outer_quotes,
            require_outer_quotes,
        } => {
            let has_prop = !allowed_alignments.is_empty()
                || line_spacing.is_some()
                || indent_left.is_some()
                || indent_right.is_some()
                || indent_first_line.is_some()
                || indent_hanging.is_some()
                || space_before.is_some()
                || space_after.is_some()
                || require_blank_line_between_entries.is_some()
                || *forbid_outer_quotes
                || *require_outer_quotes;
            if !has_prop {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` paragraphFormat must specify at least one constraint"
                )));
            }
            validate_line_spacing(
                &format!("rule `{rule_id}` lineSpacing"),
                line_spacing.as_deref(),
            )?;
            validate_length_range(
                &format!("rule `{rule_id}` indentLeft"),
                indent_left.as_deref(),
            )?;
            validate_length_range(
                &format!("rule `{rule_id}` indentRight"),
                indent_right.as_deref(),
            )?;
            validate_length_range(
                &format!("rule `{rule_id}` indentFirstLine"),
                indent_first_line.as_deref(),
            )?;
            validate_length_range(
                &format!("rule `{rule_id}` indentHanging"),
                indent_hanging.as_deref(),
            )?;
            validate_length_range(
                &format!("rule `{rule_id}` spaceBefore"),
                space_before.as_deref(),
            )?;
            validate_length_range(
                &format!("rule `{rule_id}` spaceAfter"),
                space_after.as_deref(),
            )?;
        }
        ComplianceMatcher::ZoneMetrics { zone, .. } => {
            if zone.trim().is_empty() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` zoneMetrics requires a non-empty zone name"
                )));
            }
        }
        ComplianceMatcher::PageSetup {
            paper,
            margins,
            page_numbering,
        } => {
            if paper.is_none() && margins.is_none() && page_numbering.is_none() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` pageSetup must specify paper, margins, or pageNumbering"
                )));
            }
            if let Some(p) = paper.as_deref() {
                validate_paper_spec(rule_id, p)?;
            }
            if let Some(m) = margins.as_deref() {
                validate_margins_spec(m)?;
            }
        }
        ComplianceMatcher::DocumentStructure {
            required_zones,
            heading_numbering,
            forbid_trailing_punctuation_on_headings,
        } => {
            if required_zones.is_empty()
                && heading_numbering.is_none()
                && forbid_trailing_punctuation_on_headings.is_empty()
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` documentStructure must specify at least one check"
                )));
            }
        }
        ComplianceMatcher::CrossReference {
            mode,
            citation_regex,
            entry_key_regex,
            ..
        } => {
            if let Some(pat) = citation_regex {
                compiled.citation_regex = Some(compile_bounded_regex(
                    &format!("rule `{rule_id}` citationRegex"),
                    pat,
                    false,
                    true,
                    regex_count,
                )?);
            }
            if let Some(pat) = entry_key_regex {
                compiled.entry_key_regex = Some(compile_bounded_regex(
                    &format!("rule `{rule_id}` entryKeyRegex"),
                    pat,
                    false,
                    true,
                    regex_count,
                )?);
            }
            if *mode == CrossReferenceMode::CitationToBibliography
                && citation_regex.is_none()
                && entry_key_regex.is_none()
            {
                // Allowed when relying on native OOXML/Zotero citation tags; no extra check required.
            }
        }
    }
    Ok(())
}
