use std::collections::BTreeSet;

use rocx_contracts::ComplianceDomain;
use serde::{Deserialize, Serialize};

use crate::ProofError;
use crate::language::LanguageTag;
use crate::limits::{MAX_COMPLIANCE_PACK_BYTES, MAX_COMPLIANCE_RULES_PER_PACK};
use crate::packs::{is_valid_canonical_bcp47, parse_strict_bcp47_tag};

/// Replacement entry for [`ComplianceMatcher::ScriptPunctuation`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptPunctuationReplacement {
    /// ASCII punctuation character to detect.
    pub ascii: char,
    /// Target script-native punctuation string.
    pub replacement: String,
    /// Diagnostic explanation displayed to the user.
    pub message: String,
}

/// Linear-time declarative rule matcher evaluated over flattened paragraph text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ComplianceMatcher {
    /// Exact literal phrase or token replacement.
    #[serde(rename_all = "camelCase")]
    Literal {
        /// Literal substring to match.
        pattern: String,
        /// Replacement suggestion.
        replacement: String,
        /// Whether matching is case-sensitive.
        #[serde(default)]
        case_sensitive: bool,
        /// Require UAX #29 word boundaries around the match.
        #[serde(default = "default_true")]
        whole_word: bool,
    },
    /// Spacing rules before and after punctuation characters.
    #[serde(rename_all = "camelCase")]
    PunctuationSpacing {
        /// Target punctuation characters.
        punctuation: Vec<char>,
        /// Required horizontal separator before punctuation (e.g. `"\u{202F}"`).
        #[serde(default)]
        require_before: Option<String>,
        /// Forbid whitespace before punctuation when `require_before` is `None`.
        #[serde(default)]
        forbid_before: bool,
        /// Required separator after punctuation (e.g. `" "`) for comma/semicolon contexts.
        #[serde(default)]
        require_after: Option<String>,
    },
    /// Straight ASCII quotation marks and apostrophes replaced by locale quotes.
    #[serde(rename_all = "camelCase")]
    StraightQuotes {
        /// Opening double quotation mark.
        open_double: String,
        /// Closing double quotation mark.
        close_double: String,
        /// Opening single quotation mark.
        open_single: String,
        /// Closing single quotation mark.
        close_single: String,
        /// Optional apostrophe character (e.g. `"’"`) used inside contractions.
        #[serde(default)]
        apostrophe: Option<String>,
        /// Optional inner spacing inside double quotes (e.g. `"\u{202F}"` in French).
        #[serde(default)]
        inner_space: Option<String>,
    },
    /// Hyphen, dash, ellipsis, and multiplication sign typography rules.
    #[serde(rename_all = "camelCase")]
    DashAndSymbol {
        /// Replacement for `--`.
        #[serde(default)]
        double_hyphen_to: Option<String>,
        /// Replacement for `---`.
        #[serde(default)]
        triple_hyphen_to: Option<String>,
        /// Replacement for ` - ` (spaced hyphen).
        #[serde(default)]
        spaced_hyphen_to: Option<String>,
        /// Replacement for `-` inside numeric ranges like `10-20`.
        #[serde(default)]
        numeric_range_hyphen_to: Option<String>,
        /// Replacement for `...`.
        #[serde(default)]
        triple_dot_to: Option<String>,
        /// Replace ` x ` between digits with ` × `.
        #[serde(default)]
        multiplication_x: bool,
    },
    /// Non-breaking spacing between numeric values and units/symbols.
    #[serde(rename_all = "camelCase")]
    NumberUnitSpace {
        /// Measurement units or symbols (e.g. `"%"`, `"€"`, `"km"`).
        units: Vec<String>,
        /// Desired separator between number and unit (typically `"\u{00A0}"`).
        separator: String,
    },
    /// Lowercase conventions for mid-sentence days/months or specific tokens.
    #[serde(rename_all = "camelCase")]
    Capitalization {
        /// Exact capitalized tokens that should be lowercase mid-sentence.
        forbidden_capitalized_words: Vec<String>,
    },
    /// Script-specific punctuation checks (W3C `w3.org/TR/typography`).
    #[serde(rename_all = "camelCase")]
    ScriptPunctuation {
        /// Mapping from ASCII punctuation to script-native punctuation.
        replacements: Vec<ScriptPunctuationReplacement>,
    },
}

const fn default_true() -> bool {
    true
}

/// Single declarative rule inside a [`ComplianceRulePack`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceRuleDef {
    /// Stable rule identifier (e.g. `"compliance.en-US.typography.smart_quotes"`).
    pub id: String,
    /// Compliance domain (`writing`, `orthography`, or `typography`).
    pub domain: ComplianceDomain,
    /// Concise human-readable title shown in context menus (`"Correct {title} rule"`).
    pub title: String,
    /// Explanation of the rule and rationale.
    pub description: String,
    /// Public style guide or W3C citation.
    pub source_ref: String,
    /// Whether the rule is active by default when not listed in `disabled_rules`.
    #[serde(default = "default_true")]
    pub enabled_by_default: bool,
    /// Whether batch "Correct All Safe" may apply this rule without manual review.
    #[serde(default = "default_true")]
    pub auto_fix_safe: bool,
    /// Declarative matcher configuration.
    pub matcher: ComplianceMatcher,
}

/// Reusable language-scoped package of writing, orthography, and typography rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceRulePack {
    /// Package identifier (e.g. `"compliance.en-US"`).
    pub id: String,
    /// Canonical BCP-47 language tag (e.g. `"en-US"`, `"ar"`, `"zh-CN"`).
    pub language: String,
    /// Semantic version string.
    pub version: String,
    /// Cited public references and style guides.
    pub sources: Vec<String>,
    /// Rules contained in this package.
    pub rules: Vec<ComplianceRuleDef>,
}

/// Parses and validates a JSON compliance rule package against size, schema, and BCP-47 bounds.
pub fn parse_and_validate_pack(
    raw_json: &str,
) -> Result<(LanguageTag, ComplianceRulePack), ProofError> {
    if raw_json.len() > MAX_COMPLIANCE_PACK_BYTES {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "compliance pack ({} bytes) exceeds MAX_COMPLIANCE_PACK_BYTES ({MAX_COMPLIANCE_PACK_BYTES})",
            raw_json.len()
        )));
    }

    let mut pack: ComplianceRulePack = serde_json::from_str(raw_json).map_err(|err| {
        ProofError::InvalidCompliancePack(format!("malformed compliance JSON: {err}"))
    })?;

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

    if pack.id.trim().is_empty() || pack.version.trim().is_empty() {
        return Err(ProofError::InvalidCompliancePack(
            "compliance pack `id` and `version` must not be empty".to_owned(),
        ));
    }
    if pack.rules.is_empty() {
        return Err(ProofError::InvalidCompliancePack(
            "compliance pack must contain at least one rule".to_owned(),
        ));
    }
    if pack.rules.len() > MAX_COMPLIANCE_RULES_PER_PACK {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "compliance pack rule count {} exceeds MAX_COMPLIANCE_RULES_PER_PACK ({MAX_COMPLIANCE_RULES_PER_PACK})",
            pack.rules.len()
        )));
    }

    let mut seen_ids = BTreeSet::new();
    for rule in &pack.rules {
        validate_rule_def(rule, &mut seen_ids)?;
    }

    Ok((tag, pack))
}

fn validate_rule_def(
    rule: &ComplianceRuleDef,
    seen_ids: &mut BTreeSet<String>,
) -> Result<(), ProofError> {
    if rule.id.trim().is_empty()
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
    validate_matcher(&rule.id, &rule.matcher)
}

fn validate_matcher(rule_id: &str, matcher: &ComplianceMatcher) -> Result<(), ProofError> {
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
        ComplianceMatcher::NumberUnitSpace { units, separator } => {
            if units.is_empty() || units.iter().any(String::is_empty) || separator.is_empty() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` numberUnitSpace requires non-empty units and separator"
                )));
            }
        }
        ComplianceMatcher::Capitalization {
            forbidden_capitalized_words,
        } => {
            if forbidden_capitalized_words.is_empty()
                || forbidden_capitalized_words.iter().any(String::is_empty)
            {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "rule `{rule_id}` capitalization requires non-empty word list"
                )));
            }
        }
        ComplianceMatcher::ScriptPunctuation { replacements } => {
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
    }
    Ok(())
}
