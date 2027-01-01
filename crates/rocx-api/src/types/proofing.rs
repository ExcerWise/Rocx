use super::{
    BTreeMap, ComplianceConfig, ComplianceDomain, CompliancePackInfo, ComplianceRuleSummary,
    Deserialize, LanguageToolConfig, NodeId, ProofRuleConfig, Serialize,
};

/// Classification of a proofing diagnostic returned by [`crate::DocxClient::check_spelling`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ProofCategory {
    /// Misspelled or unknown word.
    Spelling,
    /// Grammatical issue such as a repeated word.
    Grammar,
    /// Stylistic suggestion such as double spacing.
    Style,
    /// Writing, orthography, or typography compliance diagnostic.
    Compliance,
}

/// Severity level of a proofing diagnostic returned by [`crate::DocxClient::check_spelling`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ProofSeverity {
    /// Spelling or severe language error.
    Error,
    /// Grammar or structural warning.
    Warning,
    /// Optional style improvement.
    Suggestion,
}

/// Proofing diagnostic span returned by [`crate::DocxClient::check_spelling`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofIssue {
    /// Target paragraph node identifier.
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_start: u32,
    /// Exclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_end: u32,
    /// Diagnostic category.
    pub category: ProofCategory,
    /// Diagnostic severity.
    pub severity: ProofSeverity,
    /// Stable rule or diagnostic code (for example `"spelling.unknown_word"`).
    pub code: String,
    /// Human-readable explanation suitable for tooltips or screen readers.
    pub message: String,
    /// Ordered replacement suggestions.
    pub suggestions: Vec<String>,
}

/// Static descriptor for a built-in grammar or style rule returned inside [`GrammarConfigInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRuleInfo {
    /// Stable rule identifier (e.g. `"grammar.repeated_word"`).
    pub id: String,
    /// Diagnostic category produced by this rule.
    pub category: ProofCategory,
    /// Default diagnostic severity for spans emitted by this rule.
    pub default_severity: ProofSeverity,
    /// Localization key for the human-readable rule title.
    pub title_key: String,
    /// Localization key for the human-readable rule description.
    pub description_key: String,
}

/// Active grammar/style rule configuration, optional LanguageTool settings, and rule catalog
/// returned by [`crate::DocxClient::get_grammar_config`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrammarConfigInfo {
    /// Active spell/grammar/style toggles and disabled rule identifiers.
    pub config: ProofRuleConfig,
    /// Active optional LanguageTool configuration.
    pub language_tool: LanguageToolConfig,
    /// Static metadata for all built-in grammar and style rules.
    pub rules: Vec<ProofRuleInfo>,
}

/// Summary counters returned inside [`ComplianceCheckReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceSummary {
    /// Total active compliance issues matching the query filters.
    pub total: usize,
    /// Count of writing issues.
    pub writing: usize,
    /// Count of orthography issues.
    pub orthography: usize,
    /// Count of typography issues.
    pub typography: usize,
    /// Count of layout issues.
    #[serde(default)]
    pub layout: usize,
    /// Count of structure issues.
    #[serde(default)]
    pub structure: usize,
    /// Number of session-ignored compliance occurrences.
    pub ignored_count: usize,
}

/// Single compliance diagnostic returned by [`crate::DocxClient::check_compliance`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceIssue {
    /// Target paragraph node identifier.
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_start: u32,
    /// Exclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_end: u32,
    /// Identifier of the compliance pack that emitted this diagnostic.
    #[serde(default)]
    pub pack_id: String,
    /// Stable compliance rule identifier.
    pub rule_id: String,
    /// Human-readable rule title.
    pub rule_title: String,
    /// Compliance domain (`writing`, `orthography`, `typography`, `layout`, or `structure`).
    pub domain: ComplianceDomain,
    /// Diagnostic severity (`Error`, `Warning`, or `Suggestion`).
    #[serde(default)]
    pub severity: Option<ProofSeverity>,
    /// Normalized BCP-47 language tag of the owning package (or `"*"`).
    pub language: String,
    /// Human-readable diagnostic explanation.
    pub message: String,
    /// Public style guide or W3C citation.
    pub source_ref: String,
    /// Deterministic context-anchored occurrence hash.
    pub occurrence_hash: u64,
    /// Whether batch "Correct All Safe" may apply this fix automatically.
    pub auto_fix_safe: bool,
    /// Current paragraph text slice covered by the violation.
    pub current_text: String,
    /// Up to 24 UTF-16 units before the offending slice.
    pub context_before: String,
    /// Up to 24 UTF-16 units after the offending slice.
    pub context_after: String,
    /// Ordered replacement suggestions.
    pub suggestions: Vec<String>,
    /// Optional structured auto-fix action (text, run format, paragraph format, page setup, or composite).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_action: Option<rocx_contracts::ComplianceFixAction>,
}

/// Report returned by [`crate::DocxClient::check_compliance`] (`proof.checkCompliance`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceCheckReport {
    /// Active compliance diagnostics.
    pub issues: Vec<ComplianceIssue>,
    /// Detected document languages mapped to paragraph counts.
    pub detected_languages: BTreeMap<String, usize>,
    /// Aggregate summary counts.
    pub summary: ComplianceSummary,
}

/// Active compliance configuration, installed packages, and rule catalog returned by
/// [`crate::DocxClient::get_compliance_config`] (`proof.getComplianceConfig`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceConfigInfo {
    /// Active compliance toggles and disabled rules.
    pub config: ComplianceConfig,
    /// Installed compliance packages.
    pub packs: Vec<CompliancePackInfo>,
    /// Rule catalog entries.
    pub rules: Vec<ComplianceRuleSummary>,
    /// Number of session-ignored compliance occurrences.
    pub ignored_occurrence_count: usize,
}
