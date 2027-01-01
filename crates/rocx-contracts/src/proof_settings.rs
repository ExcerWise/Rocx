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
    /// Paragraph, zone, typography, and page layout rules.
    Layout = 3,
    /// Document structure, heading numbering, and cross-reference rules.
    Structure = 4,
}

impl ComplianceDomain {
    /// Every compliance domain in deterministic enum order.
    pub const ALL: [Self; 5] = [
        Self::Writing,
        Self::Orthography,
        Self::Typography,
        Self::Layout,
        Self::Structure,
    ];

    /// Returns the canonical camelCase identifier for this domain.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Writing => "writing",
            Self::Orthography => "orthography",
            Self::Typography => "typography",
            Self::Layout => "layout",
            Self::Structure => "structure",
        }
    }
}

/// Severity level for a compliance rule (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ComplianceSeverity {
    /// Hard compliance violation requiring correction.
    Error = 0,
    /// Standard compliance warning.
    #[default]
    Warning = 1,
    /// Optional style suggestion.
    Suggestion = 2,
}

/// Combination semantics for a compliance rule package (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum CompliancePackMode {
    /// Overrides the bundled package for the same BCP-47 language.
    #[default]
    Replace = 0,
    /// Inherits rules and zones from `extends`, overriding matching IDs and appending new ones.
    Extend = 1,
    /// Runs alongside bundled and other active packages (required for `language: "*"`).
    Additive = 2,
}

impl CompliancePackMode {
    /// Returns the canonical camelCase identifier for this pack mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Replace => "replace",
            Self::Extend => "extend",
            Self::Additive => "additive",
        }
    }
}

/// Paragraph horizontal alignment used in compliance rules and auto-fixes (`1` byte).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComplianceAlignment {
    /// Align text to the left margin.
    Left = 0,
    /// Center text between margins.
    Center = 1,
    /// Align text to the right margin.
    Right = 2,
    /// Justify text across the column width.
    Justify = 3,
}

/// Exact integer line-spacing specification preserving `Eq` across compliance contracts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ComplianceLineSpacing {
    /// Multiple of single spacing expressed in hundredths (e.g., `150` = 1.5x, `200` = 2.0x).
    Multiple {
        /// Line-spacing multiplier in hundredths (e.g., `100` for single spacing).
        hundredths: u16,
    },
    /// Exact line height in twips (`1 pt = 20 twips`).
    Exact {
        /// Exact line height in twips.
        twips: u32,
    },
    /// Minimum line height in twips (`1 pt = 20 twips`).
    AtLeast {
        /// Minimum line height in twips.
        twips: u32,
    },
}

/// Typed structured auto-fix action attached to compliance diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ComplianceFixAction {
    /// Replaces the matched UTF-16 text slice with `replacement`.
    ReplaceText {
        /// Replacement text string.
        replacement: String,
    },
    /// Applies run-level character formatting properties to the offending span.
    #[serde(rename_all = "camelCase")]
    SetRunFormat {
        /// Optional target font family name.
        #[serde(default)]
        font_family: Option<String>,
        /// Optional font size in half-points (`12 pt = 24`).
        #[serde(default)]
        font_size_half_pt: Option<u16>,
        /// Optional bold flag.
        #[serde(default)]
        bold: Option<bool>,
        /// Optional italic flag.
        #[serde(default)]
        italic: Option<bool>,
        /// Optional underline flag.
        #[serde(default)]
        underline: Option<bool>,
        /// Optional all-caps flag.
        #[serde(default)]
        all_caps: Option<bool>,
        /// Optional small-caps flag.
        #[serde(default)]
        small_caps: Option<bool>,
        /// Optional superscript flag.
        #[serde(default)]
        superscript: Option<bool>,
        /// Optional subscript flag.
        #[serde(default)]
        subscript: Option<bool>,
        /// Optional sRGB text color `[r, g, b]`.
        #[serde(default)]
        color_rgb: Option<[u8; 3]>,
    },
    /// Applies paragraph-level layout formatting properties to the target paragraph.
    #[serde(rename_all = "camelCase")]
    SetParagraphFormat {
        /// Optional horizontal alignment.
        #[serde(default)]
        alignment: Option<ComplianceAlignment>,
        /// Optional line spacing specification.
        #[serde(default)]
        line_spacing: Option<ComplianceLineSpacing>,
        /// Optional left indentation in twips.
        #[serde(default)]
        indent_left_twips: Option<i32>,
        /// Optional right indentation in twips.
        #[serde(default)]
        indent_right_twips: Option<i32>,
        /// Optional first-line indentation in twips.
        #[serde(default)]
        indent_first_line_twips: Option<i32>,
        /// Optional hanging indentation in twips.
        #[serde(default)]
        indent_hanging_twips: Option<i32>,
        /// Optional space before paragraph in twips.
        #[serde(default)]
        space_before_twips: Option<u32>,
        /// Optional space after paragraph in twips.
        #[serde(default)]
        space_after_twips: Option<u32>,
    },
    /// Applies section-level paper size, margin, and mirror-margin settings.
    #[serde(rename_all = "camelCase")]
    SetSectionPageSetup {
        /// Zero-based section index.
        section_index: usize,
        /// Optional paper width in twips.
        #[serde(default)]
        paper_width_twips: Option<u32>,
        /// Optional paper height in twips.
        #[serde(default)]
        paper_height_twips: Option<u32>,
        /// Optional top margin in twips.
        #[serde(default)]
        margin_top_twips: Option<u32>,
        /// Optional bottom margin in twips.
        #[serde(default)]
        margin_bottom_twips: Option<u32>,
        /// Optional left (or inside) margin in twips.
        #[serde(default)]
        margin_left_twips: Option<u32>,
        /// Optional right (or outside) margin in twips.
        #[serde(default)]
        margin_right_twips: Option<u32>,
        /// Optional mirror-margins toggle.
        #[serde(default)]
        mirror_margins: Option<bool>,
    },
    /// Executes multiple sub-actions atomically inside a single undo transaction (depth 1).
    Composite {
        /// Ordered sub-actions to execute atomically.
        actions: Vec<ComplianceFixAction>,
    },
}

/// Document compliance monitoring toggles and per-rule / per-pack override lists.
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
    /// Enable paragraph, zone, and page layout rules.
    pub check_layout: bool,
    /// Enable document structure, heading, and cross-reference rules.
    pub check_structure: bool,
    /// Deterministically ordered set of disabled compliance rule IDs.
    pub disabled_rules: BTreeSet<String>,
    /// Deterministically ordered set of explicitly enabled opt-in rule IDs.
    pub enabled_rules: BTreeSet<String>,
    /// Deterministically ordered set of disabled compliance pack IDs.
    pub disabled_packs: BTreeSet<String>,
    /// Deterministically ordered set of explicitly enabled opt-in compliance pack IDs.
    pub enabled_packs: BTreeSet<String>,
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
            ComplianceDomain::Layout => self.check_layout,
            ComplianceDomain::Structure => self.check_structure,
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
            check_layout: true,
            check_structure: true,
            disabled_rules: BTreeSet::new(),
            enabled_rules: BTreeSet::new(),
            disabled_packs: BTreeSet::new(),
            enabled_packs: BTreeSet::new(),
        }
    }
}

/// Metadata summary for an installed compliance rule package.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CompliancePackInfo {
    /// Stable pack identifier (e.g. `"compliance.en-US"` or `"abnt.academic-2023"`).
    pub id: String,
    /// Human-readable display name for this pack (falls back to `id`).
    pub name: String,
    /// Optional description of the pack's scope and purpose.
    pub description: String,
    /// Normalized BCP-47 language tag (e.g. `"en-US"`) or `"*"` for all languages.
    pub language: String,
    /// Combination mode (`replace`, `extend`, or `additive`).
    pub mode: CompliancePackMode,
    /// Base pack identifier inherited from when `mode == CompliancePackMode::Extend`.
    pub extends: Option<String>,
    /// Whether the active pack is bundled, user-installed, or IT-managed.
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
    /// Number of layout rules in this package.
    pub layout_count: usize,
    /// Number of structure rules in this package.
    pub structure_count: usize,
    /// Whether this package is enabled by default before user overrides.
    pub enabled_by_default: bool,
    /// Whether this package is currently active under the evaluated config.
    pub enabled: bool,
    /// Whether this package is locked by enterprise policy and cannot be disabled or removed.
    pub locked: bool,
    /// Public style guides, W3C specs, or standards cited by this package.
    pub sources: Vec<String>,
}

/// Summary descriptor for an individual compliance rule.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ComplianceRuleSummary {
    /// Stable rule identifier.
    pub id: String,
    /// Identifier of the owning compliance pack.
    pub pack_id: String,
    /// Compliance domain (`writing`, `orthography`, `typography`, `layout`, or `structure`).
    pub domain: ComplianceDomain,
    /// Rule severity (`error`, `warning`, or `suggestion`).
    pub severity: ComplianceSeverity,
    /// Normalized BCP-47 language tag of the owning package (or `"*"`).
    pub language: String,
    /// Concise human-readable rule title.
    pub title: String,
    /// Detailed rule explanation.
    pub description: String,
    /// Public style guide or standard reference.
    pub source_ref: String,
    /// Whether the rule is enabled by default before user overrides.
    pub enabled_by_default: bool,
    /// Whether the rule is currently enabled under the active [`ComplianceConfig`].
    pub enabled: bool,
    /// Whether the rule is locked by enterprise policy and cannot be toggled off.
    pub locked: bool,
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
    /// Read-only IT-managed pack deployed via enterprise policy or MDM.
    Managed = 2,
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
