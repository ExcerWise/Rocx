use std::ops::Range;

use rocx_contracts::{ComplianceDomain, ComplianceFixAction, ComplianceSeverity, NodeId};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::language::{LanguageTag, ProofRunInput};
use crate::limits::MAX_SPANS_PER_PARAGRAPH;

/// Classification of a proofing diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ProofCategory {
    /// Misspelled or unknown word.
    Spelling = 0,
    /// Grammatical issue such as a repeated word.
    Grammar = 1,
    /// Stylistic suggestion such as double spacing.
    Style = 2,
    /// Writing, orthography, or typography compliance rule diagnostic.
    Compliance = 3,
}

/// Severity level rendered by the UI squiggle layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ProofSeverity {
    /// Spelling or severe language error (red squiggle).
    Error = 0,
    /// Grammar or structural warning (blue/amber squiggle).
    Warning = 1,
    /// Optional style improvement (dotted suggestion).
    Suggestion = 2,
}

impl From<ComplianceSeverity> for ProofSeverity {
    fn from(value: ComplianceSeverity) -> Self {
        match value {
            ComplianceSeverity::Error => Self::Error,
            ComplianceSeverity::Warning => Self::Warning,
            ComplianceSeverity::Suggestion => Self::Suggestion,
        }
    }
}

/// Metadata attached to [`ProofSpan`] when emitted by a compliance rule package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceSpanMeta {
    /// Identifier of the compliance pack that emitted this diagnostic.
    #[serde(default)]
    pub pack_id: String,
    /// Compliance rule domain (`writing`, `orthography`, `typography`, `layout`, or `structure`).
    pub domain: ComplianceDomain,
    /// Canonical BCP-47 language tag of the rule package that matched (or `"*"`).
    pub language: String,
    /// Human-readable rule title (e.g. `"Typographic Quotation Marks"`).
    pub rule_title: String,
    /// Public style guide or standard citation (e.g. `"CMOS 6.115"`).
    pub source_ref: String,
    /// Deterministic context-anchored occurrence hash for `"Don't check this"`.
    pub occurrence_hash: u64,
    /// Whether batch "Correct All Safe" may apply this rule automatically.
    pub auto_fix_safe: bool,
    /// Optional structured auto-fix action for text, formatting, paragraph, or page-setup fixes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_action: Option<ComplianceFixAction>,
}

/// Diagnostic span anchored to paragraph UTF-16 code-unit coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofSpan {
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
    /// Stable rule or diagnostic code (e.g. `"spelling.unknown_word"`, `"grammar.repeated_word"`).
    pub code: String,
    /// Human-readable explanation suitable for tooltips or screen readers.
    pub message: String,
    /// Ordered replacement suggestions capped by [`crate::MAX_SUGGESTIONS_PER_WORD`].
    pub suggestions: Vec<String>,
    /// Optional metadata attached when `category` is [`ProofCategory::Compliance`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compliance: Option<Box<ComplianceSpanMeta>>,
}

/// Static descriptor for a built-in grammar or style rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProofRuleMetadata {
    /// Stable rule identifier (e.g., `"grammar.repeated_word"`).
    pub id: &'static str,
    /// Diagnostic category produced by this rule.
    pub category: ProofCategory,
    /// Default diagnostic severity for spans emitted by this rule.
    pub default_severity: ProofSeverity,
    /// Localization key for the human-readable rule title.
    pub title_key: &'static str,
    /// Localization key for the human-readable rule description.
    pub description_key: &'static str,
}

/// Pluggable paragraph-level proofing rule executed alongside Hunspell spellchecking.
pub trait ProofRule: Send + Sync {
    /// Returns the stable identifier for this rule.
    fn id(&self) -> &'static str;

    /// Returns the diagnostic category produced by this rule.
    fn category(&self) -> ProofCategory {
        if self.id().starts_with("style.") {
            ProofCategory::Style
        } else {
            ProofCategory::Grammar
        }
    }

    /// Inspects `runs` belonging to `paragraph_id` and appends any [`ProofSpan`] diagnostics to `out`.
    fn check_paragraph(
        &self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        out: &mut Vec<ProofSpan>,
    );
}

/// Built-in grammar rule flagging consecutive identical words such as `"the the"`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RepeatedWordRule;

impl RepeatedWordRule {
    pub(crate) fn check_flattened(
        &self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        out: &mut Vec<ProofSpan>,
    ) {
        let mut prev: Option<(usize, &str)> = None;

        for (byte_start, word) in flattened.text.split_word_bound_indices() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !is_word_token(word) {
                continue;
            }

            let byte_end = byte_start + word.len();
            if flattened.overlaps_no_proof(byte_start..byte_end) {
                prev = None;
                continue;
            }

            if let Some((prev_end, prev_word)) = prev
                && is_horizontal_whitespace_only(&flattened.text[prev_end..byte_start])
                && eq_ignore_unicode_case(prev_word, word)
            {
                let utf16_start = flattened.utf16_at_byte(byte_start);
                let utf16_end = flattened.utf16_at_byte(byte_end);
                out.push(ProofSpan {
                    paragraph_id,
                    utf16_start,
                    utf16_end,
                    category: ProofCategory::Grammar,
                    severity: ProofSeverity::Warning,
                    code: self.id().to_owned(),
                    message: format!("Repeated word \"{word}\""),
                    suggestions: vec![word.to_owned()],
                    compliance: None,
                });
            }

            prev = Some((byte_end, word));
        }
    }
}

impl ProofRule for RepeatedWordRule {
    fn id(&self) -> &'static str {
        "grammar.repeated_word"
    }

    fn category(&self) -> ProofCategory {
        ProofCategory::Grammar
    }

    fn check_paragraph(
        &self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = FlattenedParagraph::from_runs(runs);
        self.check_flattened(paragraph_id, &flattened, out);
    }
}

/// Built-in style rule flagging runs of two or more consecutive ASCII spaces.
#[derive(Debug, Clone, Copy, Default)]
pub struct DoubleSpaceRule;

impl DoubleSpaceRule {
    pub(crate) fn check_flattened(
        &self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        out: &mut Vec<ProofSpan>,
    ) {
        let bytes = flattened.text.as_bytes();
        let mut idx = 0usize;

        while idx < bytes.len() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if bytes[idx] != b' ' {
                idx += 1;
                continue;
            }
            let start = idx;
            while idx < bytes.len() && bytes[idx] == b' ' {
                idx += 1;
            }
            if idx - start >= 2 && !flattened.overlaps_no_proof(start..idx) {
                let utf16_start = flattened.utf16_at_byte(start);
                let utf16_end = flattened.utf16_at_byte(idx);
                out.push(ProofSpan {
                    paragraph_id,
                    utf16_start,
                    utf16_end,
                    category: ProofCategory::Style,
                    severity: ProofSeverity::Suggestion,
                    code: self.id().to_owned(),
                    message: "Multiple consecutive spaces".to_owned(),
                    suggestions: vec![" ".to_owned()],
                    compliance: None,
                });
            }
        }
    }
}

impl ProofRule for DoubleSpaceRule {
    fn id(&self) -> &'static str {
        "style.double_space"
    }

    fn category(&self) -> ProofCategory {
        ProofCategory::Style
    }

    fn check_paragraph(
        &self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = FlattenedParagraph::from_runs(runs);
        self.check_flattened(paragraph_id, &flattened, out);
    }
}

/// Returns `true` when `a` and `b` are equal under Unicode lowercasing (`str::to_lowercase`),
/// avoiding heap allocations for ASCII and non-`Σ` Unicode strings while preserving Greek
/// context-sensitive final sigma (`Σ` -> `ς`) semantics.
#[must_use]
pub fn eq_ignore_unicode_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else if !a.contains('Σ') && !b.contains('Σ') {
        a.chars()
            .flat_map(char::to_lowercase)
            .eq(b.chars().flat_map(char::to_lowercase))
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

pub(crate) fn is_word_token(token: &str) -> bool {
    token.chars().any(char::is_alphabetic)
}

pub(crate) fn is_horizontal_whitespace_only(gap: &str) -> bool {
    !gap.is_empty() && gap.chars().all(|c| c == ' ' || c == '\t')
}

/// Run byte-range metadata retained after flattening paragraph runs.
pub(crate) struct RunSpanMeta {
    pub(crate) range: Range<usize>,
    pub(crate) lang: LanguageTag,
    pub(crate) no_proof: bool,
}

/// Flattened paragraph text with run metadata and O(1)/O(log N) UTF-8 byte -> UTF-16 offset mapping.
pub(crate) struct FlattenedParagraph {
    pub(crate) text: String,
    pub(crate) runs: Vec<RunSpanMeta>,
    is_ascii: bool,
    has_no_proof: bool,
    checkpoints: Vec<(usize, u32)>,
}

const CHECKPOINT_STRIDE_BYTES: usize = 64;

impl FlattenedParagraph {
    pub(crate) fn from_runs(runs: &[ProofRunInput<'_>]) -> Self {
        let total_bytes: usize = runs.iter().map(|run| run.text.len()).sum();
        let mut text = String::with_capacity(total_bytes);
        let mut run_spans = Vec::with_capacity(runs.len());
        let mut has_no_proof = false;

        for run in runs {
            let start = text.len();
            text.push_str(run.text);
            let end = text.len();
            has_no_proof |= run.no_proof;
            run_spans.push(RunSpanMeta {
                range: start..end,
                lang: LanguageTag::from_ooxml(run.lang),
                no_proof: run.no_proof,
            });
        }

        let is_ascii = text.is_ascii();
        let checkpoints = if is_ascii {
            Vec::new()
        } else {
            build_utf16_checkpoints(&text)
        };

        Self {
            text,
            runs: run_spans,
            is_ascii,
            has_no_proof,
            checkpoints,
        }
    }

    pub(crate) fn utf16_at_byte(&self, byte_offset: usize) -> u32 {
        let clamped = byte_offset.min(self.text.len());
        if self.is_ascii {
            return clamped as u32;
        }
        let target = self.text.floor_char_boundary(clamped);
        let cp_idx = self
            .checkpoints
            .partition_point(|&(b, _)| b <= target)
            .saturating_sub(1);
        let (cp_byte, cp_utf16) = self.checkpoints.get(cp_idx).copied().unwrap_or((0, 0));
        let delta: u32 = self.text[cp_byte..target]
            .chars()
            .map(|ch| ch.len_utf16() as u32)
            .sum();
        cp_utf16 + delta
    }

    pub(crate) fn overlaps_no_proof(&self, span: Range<usize>) -> bool {
        self.has_no_proof
            && self.runs.iter().any(|meta| {
                meta.no_proof && meta.range.start < span.end && span.start < meta.range.end
            })
    }

    pub(crate) fn language_at_byte(&self, byte_offset: usize) -> Option<&LanguageTag> {
        let idx = self
            .runs
            .partition_point(|meta| meta.range.end <= byte_offset);
        self.runs.get(idx).map(|meta| &meta.lang)
    }
}

fn build_utf16_checkpoints(text: &str) -> Vec<(usize, u32)> {
    let mut checkpoints = vec![(0usize, 0u32)];
    let mut utf16 = 0u32;
    let mut last_cp_byte = 0usize;

    for (byte_idx, ch) in text.char_indices() {
        if byte_idx - last_cp_byte >= CHECKPOINT_STRIDE_BYTES {
            checkpoints.push((byte_idx, utf16));
            last_cp_byte = byte_idx;
        }
        utf16 += ch.len_utf16() as u32;
    }

    checkpoints
}
