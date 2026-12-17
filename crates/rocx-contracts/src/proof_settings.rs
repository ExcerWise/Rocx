use super::{BTreeSet, Deserialize, EngineError, Serialize};

/// Compliance rule domain (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ComplianceDomain {
    /// Writing clarity, style, and phrasing rules.
    Writing = 0,
    /// Orthography, spelling variants, and capitalization rules.
    Orthography = 1,
    /// Typographic punctuation, spacing, quotes, dashes, and script rules.
    #[default]
    Typography = 2,
}

impl ComplianceDomain {
    /// Every compliance domain in deterministic enum order.
    pub const ALL: [Self; 3] = [Self::Writing, Self::Orthography, Self::Typography];

    /// Returns the canonical camelCase identifier for this domain.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Writing => "writing",
            Self::Orthography => "orthography",
            Self::Typography => "typography",
        }
    }
}

/// Document compliance monitoring toggles and per-rule disable list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ComplianceConfig {
    /// Master switch enabling live compliance checking while editing.
    pub enabled: bool,
    /// Enable writing rules.
    pub check_writing: bool,
    /// Enable orthography rules.
    pub check_orthography: bool,
    /// Enable typography rules.
    pub check_typography: bool,
    /// Deterministically ordered set of disabled compliance rule IDs.
    pub disabled_rules: BTreeSet<String>,
}

impl ComplianceConfig {
    /// Returns `true` when both master monitoring and `domain` are active.
    #[must_use]
    pub const fn is_domain_enabled(&self, domain: ComplianceDomain) -> bool {
        if !self.enabled {
            return false;
        }
        match domain {
            ComplianceDomain::Writing => self.check_writing,
            ComplianceDomain::Orthography => self.check_orthography,
            ComplianceDomain::Typography => self.check_typography,
        }
    }
}

impl Default for ComplianceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_writing: true,
            check_orthography: true,
            check_typography: true,
            disabled_rules: BTreeSet::new(),
        }
    }
}

/// Metadata summary for an installed compliance rule package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompliancePackInfo {
    /// Normalized BCP-47 language tag (e.g. `"en-US"`).
    pub language: String,
    /// Whether the active pack is bundled or user-installed.
    pub source: DictionaryPackSource,
    /// Semantic version string for the rule package.
    pub version: String,
    /// Total number of rules in this package.
    pub rule_count: usize,
    /// Number of writing rules in this package.
    pub writing_count: usize,
    /// Number of orthography rules in this package.
    pub orthography_count: usize,
    /// Number of typography rules in this package.
    pub typography_count: usize,
    /// Public style guides, W3C specs, or standards cited by this package.
    pub sources: Vec<String>,
}

/// Summary descriptor for an individual compliance rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceRuleSummary {
    /// Stable rule identifier.
    pub id: String,
    /// Compliance domain (`writing`, `orthography`, or `typography`).
    pub domain: ComplianceDomain,
    /// Normalized BCP-47 language tag of the owning package.
    pub language: String,
    /// Concise human-readable rule title.
    pub title: String,
    /// Detailed rule explanation.
    pub description: String,
    /// Public style guide or standard reference.
    pub source_ref: String,
    /// Whether the rule is currently enabled under the active [`ComplianceConfig`].
    pub enabled: bool,
    /// Whether batch "Correct All Safe" may apply this rule automatically.
    pub auto_fix_safe: bool,
}

/// Proofing category toggles and per-rule disable list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProofRuleConfig {
    /// Enable spell checking.
    pub check_spelling: bool,
    /// Enable grammar rule checking.
    pub check_grammar: bool,
    /// Enable style suggestions.
    pub check_style: bool,
    /// Deterministically ordered set of disabled rule identifiers (e.g. `"style.passive_voice"`).
    pub disabled_rules: BTreeSet<String>,
}

impl Default for ProofRuleConfig {
    fn default() -> Self {
        Self {
            check_spelling: true,
            check_grammar: true,
            check_style: true,
            disabled_rules: BTreeSet::new(),
        }
    }
}

/// Opt-in configuration for optional local/remote LanguageTool grammar checking (`enabled: false` by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageToolConfig {
    /// Whether LanguageTool integration is enabled (`false` by default).
    pub enabled: bool,
    /// HTTP `/v2/check` endpoint URL (loopback `http://127.0.0.1:8081/v2/check` by default).
    pub endpoint: String,
    /// Explicit opt-in allowing non-loopback HTTP hosts (`false` by default).
    pub allow_remote: bool,
    /// Request connect/read timeout in milliseconds (`100..=30_000`, default `3_000`).
    pub timeout_ms: u32,
}

impl LanguageToolConfig {
    /// Default local loopback LanguageTool endpoint.
    pub const DEFAULT_ENDPOINT: &'static str = "http://127.0.0.1:8081/v2/check";
    /// Maximum permitted endpoint URL byte length.
    pub const MAX_ENDPOINT_BYTES: usize = 512;
    /// Minimum permitted request timeout in milliseconds.
    pub const MIN_TIMEOUT_MS: u32 = 100;
    /// Maximum permitted request timeout in milliseconds.
    pub const MAX_TIMEOUT_MS: u32 = 30_000;
    /// Default request timeout in milliseconds.
    pub const DEFAULT_TIMEOUT_MS: u32 = 3_000;

    /// Validates timeout bounds, endpoint length, `http://` prefix, non-empty host, and absence of whitespace/control chars.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_TIMEOUT_MS..=Self::MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(EngineError::InvalidDimension(format!(
                "LanguageTool timeout_ms {} must be in {}..={}",
                self.timeout_ms,
                Self::MIN_TIMEOUT_MS,
                Self::MAX_TIMEOUT_MS
            )));
        }
        if self.endpoint.len() > Self::MAX_ENDPOINT_BYTES {
            return Err(EngineError::ResourceLimitExceeded(format!(
                "LanguageTool endpoint ({} bytes) exceeds {} bytes",
                self.endpoint.len(),
                Self::MAX_ENDPOINT_BYTES
            )));
        }
        if self
            .endpoint
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(EngineError::SecurityViolation(
                "LanguageTool endpoint cannot contain whitespace or control characters".to_owned(),
            ));
        }
        let Some(rest) = self.endpoint.strip_prefix("http://") else {
            return Err(EngineError::SecurityViolation(
                "LanguageTool endpoint must use the http:// scheme".to_owned(),
            ));
        };
        if rest.is_empty() || rest.starts_with(['/', '\\', ':', '@', '?', '#']) {
            return Err(EngineError::SecurityViolation(
                "LanguageTool endpoint must include a host".to_owned(),
            ));
        }
        Ok(())
    }
}

impl Default for LanguageToolConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: Self::DEFAULT_ENDPOINT.to_owned(),
            allow_remote: false,
            timeout_ms: Self::DEFAULT_TIMEOUT_MS,
        }
    }
}

/// Origin of an installed proofing dictionary pack (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum DictionaryPackSource {
    /// Embedded read-only bundled pack (default).
    #[default]
    Bundled = 0,
    /// User-installed pack or override from `<profile>/dictionaries/` or `proof.installDictionary`.
    User = 1,
}

/// Metadata summary for an installed language pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryPackInfo {
    /// Normalized BCP-47 language tag (e.g. `"en-US"`).
    pub language: String,
    /// Whether the active pack is bundled or user-installed.
    pub source: DictionaryPackSource,
    /// Approximate lexicon entry count.
    pub word_count: usize,
    /// Whether automatic Liang hyphenation patterns are available for this language.
    pub has_hyphenation: bool,
    /// Whether an offline MyThes thesaurus dataset is available for this language.
    pub has_thesaurus: bool,
}

/// One part-of-speech grouped sense entry in a thesaurus lookup result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThesaurusSense {
    /// Part-of-speech label (e.g. `"noun"`, `"verb"`, `"adj"`, `"adv"`).
    pub part_of_speech: String,
    /// Primary meaning / gloss label for this sense group.
    pub meaning: String,
    /// Ordered synonym suggestions (preserving query casing).
    pub synonyms: Vec<String>,
    /// Ordered antonym suggestions (preserving query casing).
    pub antonyms: Vec<String>,
}

/// Offline thesaurus lookup result for a headword and language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThesaurusEntry {
    /// Matched headword (or queried word).
    pub headword: String,
    /// Language tag used for the lookup.
    pub language: String,
    /// Grouped senses ordered deterministically.
    pub senses: Vec<ThesaurusSense>,
}
