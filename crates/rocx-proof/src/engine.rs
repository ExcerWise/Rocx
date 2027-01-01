use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use rocx_contracts::{
    ComplianceConfig, CompliancePackInfo, ComplianceRuleSummary, DictionaryPackInfo,
    LanguageToolConfig, NodeId, ProofRuleConfig, ThesaurusEntry,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::ProofError;
use crate::compliance::ComplianceRegistry;
use crate::grammar::{
    ArticleAnRule, ConfusedWordsRule, MixedCaseWordRule, MultilingualPunctuationRule,
    ParagraphRuleContext, PassiveVoiceRule, PunctuationSpacingRule, RepeatedPunctuationRule,
    SentenceCapitalizationRule, SubjectVerbCommonRule, TypographyQuotesDashesRule,
    UnpairedBracketsRule, WordinessRule,
};
use crate::hunspell::{CustomDictionary, DictionaryProvider, should_skip_token};
use crate::hyphenation::{HyphenatorRegistry, LiangHyphenator};
use crate::language::{LanguageTag, ProofRunInput, RunFormatSnapshot, StyledProofRunInput};
use crate::languagetool::validate_languagetool_endpoint;
use crate::limits::{
    MAX_IGNORED_COMPLIANCE_OCCURRENCES, MAX_PROOF_CACHE_ENTRIES, MAX_PROOF_PARAGRAPH_CHARS,
    MAX_SPANS_PER_PARAGRAPH, MAX_SUGGESTIONS_PER_WORD,
};
use crate::ordinals::{OrdinalCheck, check_ordinal_token};
use crate::packs::DictionaryRegistry;
use crate::rules::{
    DoubleSpaceRule, FlattenedParagraph, ProofCategory, ProofRule, ProofSeverity, ProofSpan,
    RepeatedWordRule,
};
use crate::thesaurus::{ThesaurusIndex, ThesaurusRegistry};

const MAX_SUGGESTION_CACHE_ENTRIES: usize = 4_096;

#[derive(Debug, Clone)]
struct CachedProofEntry {
    content_hash: u64,
    spans: Arc<[ProofSpan]>,
    has_suggestions: bool,
    stamp: u64,
}

#[derive(Clone, Copy)]
enum BuiltinProofRule {
    RepeatedWord,
    ArticleAn,
    SentenceCapitalization,
    UnpairedBrackets,
    MixedCaseWord,
    SubjectVerbCommon,
    ConfusedWords,
    MultilingualPunctuation,
    DoubleSpace,
    PunctuationSpacing,
    RepeatedPunctuation,
    PassiveVoice,
    Wordiness,
    TypographyQuotesDashes,
}

impl BuiltinProofRule {
    const ALL: [Self; 14] = [
        Self::RepeatedWord,
        Self::ArticleAn,
        Self::SentenceCapitalization,
        Self::UnpairedBrackets,
        Self::MixedCaseWord,
        Self::SubjectVerbCommon,
        Self::ConfusedWords,
        Self::MultilingualPunctuation,
        Self::DoubleSpace,
        Self::PunctuationSpacing,
        Self::RepeatedPunctuation,
        Self::PassiveVoice,
        Self::Wordiness,
        Self::TypographyQuotesDashes,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::RepeatedWord => RepeatedWordRule.id(),
            Self::ArticleAn => ArticleAnRule.id(),
            Self::SentenceCapitalization => SentenceCapitalizationRule.id(),
            Self::UnpairedBrackets => UnpairedBracketsRule.id(),
            Self::MixedCaseWord => MixedCaseWordRule.id(),
            Self::SubjectVerbCommon => SubjectVerbCommonRule.id(),
            Self::ConfusedWords => ConfusedWordsRule.id(),
            Self::MultilingualPunctuation => MultilingualPunctuationRule.id(),
            Self::DoubleSpace => DoubleSpaceRule.id(),
            Self::PunctuationSpacing => PunctuationSpacingRule.id(),
            Self::RepeatedPunctuation => RepeatedPunctuationRule.id(),
            Self::PassiveVoice => PassiveVoiceRule.id(),
            Self::Wordiness => WordinessRule.id(),
            Self::TypographyQuotesDashes => TypographyQuotesDashesRule.id(),
        }
    }

    fn category(self) -> ProofCategory {
        match self {
            Self::RepeatedWord => RepeatedWordRule.category(),
            Self::ArticleAn => ArticleAnRule.category(),
            Self::SentenceCapitalization => SentenceCapitalizationRule.category(),
            Self::UnpairedBrackets => UnpairedBracketsRule.category(),
            Self::MixedCaseWord => MixedCaseWordRule.category(),
            Self::SubjectVerbCommon => SubjectVerbCommonRule.category(),
            Self::ConfusedWords => ConfusedWordsRule.category(),
            Self::MultilingualPunctuation => MultilingualPunctuationRule.category(),
            Self::DoubleSpace => DoubleSpaceRule.category(),
            Self::PunctuationSpacing => PunctuationSpacingRule.category(),
            Self::RepeatedPunctuation => RepeatedPunctuationRule.category(),
            Self::PassiveVoice => PassiveVoiceRule.category(),
            Self::Wordiness => WordinessRule.category(),
            Self::TypographyQuotesDashes => TypographyQuotesDashesRule.category(),
        }
    }

    fn check(
        self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        match self {
            Self::RepeatedWord => {
                RepeatedWordRule.check_flattened(paragraph_id, ctx.flattened, out)
            }
            Self::ArticleAn => ArticleAnRule.check_with_ctx(paragraph_id, ctx, out),
            Self::SentenceCapitalization => {
                SentenceCapitalizationRule.check_with_ctx(paragraph_id, ctx, out)
            }
            Self::UnpairedBrackets => UnpairedBracketsRule.check_with_ctx(paragraph_id, ctx, out),
            Self::MixedCaseWord => MixedCaseWordRule.check_with_ctx(paragraph_id, ctx, out),
            Self::SubjectVerbCommon => SubjectVerbCommonRule.check_with_ctx(paragraph_id, ctx, out),
            Self::ConfusedWords => ConfusedWordsRule.check_with_ctx(paragraph_id, ctx, out),
            Self::MultilingualPunctuation => {
                MultilingualPunctuationRule.check_with_ctx(paragraph_id, ctx, out)
            }
            Self::DoubleSpace => DoubleSpaceRule.check_flattened(paragraph_id, ctx.flattened, out),
            Self::PunctuationSpacing => {
                PunctuationSpacingRule.check_with_ctx(paragraph_id, ctx, out)
            }
            Self::RepeatedPunctuation => {
                RepeatedPunctuationRule.check_with_ctx(paragraph_id, ctx, out)
            }
            Self::PassiveVoice => PassiveVoiceRule.check_with_ctx(paragraph_id, ctx, out),
            Self::Wordiness => WordinessRule.check_with_ctx(paragraph_id, ctx, out),
            Self::TypographyQuotesDashes => {
                TypographyQuotesDashesRule.check_with_ctx(paragraph_id, ctx, out)
            }
        }
    }
}

enum RegisteredRule {
    Builtin(BuiltinProofRule),
    Custom(Box<dyn ProofRule>),
}

impl RegisteredRule {
    fn id(&self) -> &str {
        match self {
            Self::Builtin(rule) => rule.id(),
            Self::Custom(rule) => rule.id(),
        }
    }

    fn category(&self) -> ProofCategory {
        match self {
            Self::Builtin(rule) => rule.category(),
            Self::Custom(rule) => rule.category(),
        }
    }
}

/// Stateful paragraph proofing coordinator combining Hunspell spellchecking,
/// [`CustomDictionary`] exclusions, pluggable [`ProofRule`] checks, and dirty-paragraph caching.
pub struct ProofEngine {
    registry: DictionaryRegistry,
    compliance_registry: ComplianceRegistry,
    hyphenators: HyphenatorRegistry,
    thesaurus: ThesaurusRegistry,
    dictionaries: BTreeMap<String, Arc<dyn DictionaryProvider>>,
    custom_dictionary: CustomDictionary,
    managed_custom_dictionary: CustomDictionary,
    ignored_words: CustomDictionary,
    rule_config: ProofRuleConfig,
    compliance_config: ComplianceConfig,
    ignored_rules: BTreeSet<String>,
    ignored_compliance_occurrences: BTreeSet<(NodeId, String, u64)>,
    rules: Vec<RegisteredRule>,
    languagetool_config: LanguageToolConfig,
    languagetool_overlays: BTreeMap<NodeId, (u64, Arc<[ProofSpan]>)>,
    cache: BTreeMap<NodeId, CachedProofEntry>,
    cache_order: BTreeMap<u64, NodeId>,
    suggestion_cache: HashMap<(String, String), Arc<[String]>>,
    next_cache_stamp: u64,
}

impl fmt::Debug for ProofEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProofEngine")
            .field("languages", &self.dictionaries.keys().collect::<Vec<_>>())
            .field("custom_word_count", &self.custom_dictionary.len())
            .field(
                "managed_custom_word_count",
                &self.managed_custom_dictionary.len(),
            )
            .field("ignored_word_count", &self.ignored_words.len())
            .field("rule_config", &self.rule_config)
            .field("compliance_config", &self.compliance_config)
            .field("ignored_rule_count", &self.ignored_rules.len())
            .field(
                "ignored_compliance_count",
                &self.ignored_compliance_occurrences.len(),
            )
            .field("rule_count", &self.rules.len())
            .field("languagetool_enabled", &self.languagetool_config.enabled)
            .field(
                "languagetool_overlay_count",
                &self.languagetool_overlays.len(),
            )
            .field("cached_paragraphs", &self.cache.len())
            .finish()
    }
}

impl Default for ProofEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ProofEngine {
    fn check_paragraph_with_mode(
        &mut self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        run_formats: &[Option<RunFormatSnapshot<'_>>],
        cache_hash: u64,
        overlay_hash: u64,
        include_suggestions: bool,
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        validate_paragraph_char_budget(runs)?;

        if let Some(cached_spans) =
            self.get_cached_spans(paragraph_id, cache_hash, include_suggestions)
        {
            return Ok(cached_spans);
        }

        let flattened = FlattenedParagraph::from_runs(runs);
        let mut spans = Vec::new();
        if self.rule_config.check_spelling {
            self.spellcheck_paragraph(paragraph_id, &flattened, &mut spans, include_suggestions);
        }
        self.run_rules(paragraph_id, runs, &flattened, &mut spans);
        let mut compliance_spans = Vec::new();
        if self.compliance_config.enabled || self.compliance_registry.is_managed_locked() {
            self.compliance_registry.check_flattened_paragraph(
                paragraph_id,
                &flattened,
                run_formats,
                &self.compliance_config,
                &self.ignored_compliance_occurrences,
                &mut compliance_spans,
            );
        }
        deduplicate_overlapped_legacy_spans(&mut spans, &compliance_spans);
        spans.extend(compliance_spans);
        self.merge_languagetool_overlay(paragraph_id, overlay_hash, &mut spans);

        spans.sort_by_key(|span| {
            (
                span.utf16_start,
                span.utf16_end,
                span.category,
                span.severity,
            )
        });
        spans.truncate(MAX_SPANS_PER_PARAGRAPH);

        let result: Arc<[ProofSpan]> = Arc::from(spans);
        self.store_cache_entry(
            paragraph_id,
            cache_hash,
            Arc::clone(&result),
            include_suggestions,
        );
        Ok(result)
    }

    fn spellcheck_paragraph(
        &mut self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        spans: &mut Vec<ProofSpan>,
        include_suggestions: bool,
    ) {
        let mut idx = 0usize;
        let text = &flattened.text;

        while idx < text.len() && spans.len() < MAX_SPANS_PER_PARAGRAPH {
            let Some(rel_start) = text[idx..].find(|ch: char| !ch.is_whitespace()) else {
                break;
            };
            let chunk_start = idx + rel_start;
            let chunk_end = text[chunk_start..]
                .find(char::is_whitespace)
                .map_or(text.len(), |rel| chunk_start + rel);

            self.spellcheck_chunk(
                paragraph_id,
                flattened,
                (chunk_start, chunk_end),
                spans,
                include_suggestions,
            );
            idx = chunk_end;
        }
    }

    fn spellcheck_chunk(
        &mut self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        chunk_range: (usize, usize),
        spans: &mut Vec<ProofSpan>,
        include_suggestions: bool,
    ) {
        let (chunk_start, chunk_end) = chunk_range;
        let chunk = &flattened.text[chunk_start..chunk_end];
        let after_leading = chunk.trim_start_matches(is_wrapper_punctuation);
        let leading_len = chunk.len() - after_leading.len();
        let trimmed = after_leading.trim_end_matches(is_wrapper_punctuation);
        if trimmed.is_empty() || should_skip_token(trimmed) {
            return;
        }

        // Check chunk-level trimmed token before `split_word_bound_indices` so
        // colon/hyphen ordinals (e.g. `1:a`, `1-й`, `2-lea`) are evaluated as one unit.
        let trimmed_start = chunk_start + leading_len;
        let trimmed_end = trimmed_start + trimmed.len();
        if !flattened.overlaps_no_proof(trimmed_start..trimmed_end)
            && let Some(lang) = flattened.language_at_byte(trimmed_start)
        {
            match check_ordinal_token(trimmed, lang.as_str()) {
                OrdinalCheck::ValidOrdinal => return,
                OrdinalCheck::InvalidOrdinal { suggestion } => {
                    if !self.is_exempt_word(trimmed) && spans.len() < MAX_SPANS_PER_PARAGRAPH {
                        spans.push(ProofSpan {
                            paragraph_id,
                            utf16_start: flattened.utf16_at_byte(trimmed_start),
                            utf16_end: flattened.utf16_at_byte(trimmed_end),
                            category: ProofCategory::Spelling,
                            severity: ProofSeverity::Error,
                            code: "spelling.unknown_word".to_owned(),
                            message: format!("Invalid ordinal \"{trimmed}\""),
                            suggestions: vec![suggestion],
                            compliance: None,
                        });
                    }
                    return;
                }
                OrdinalCheck::NotOrdinal => {}
            }
        }

        for (rel_start, token) in chunk.split_word_bound_indices() {
            if spans.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !token.chars().any(char::is_alphabetic) || should_skip_token(token) {
                continue;
            }

            let word_start = chunk_start + rel_start;
            let word_end = word_start + token.len();
            if flattened.overlaps_no_proof(word_start..word_end) {
                continue;
            }
            if self.is_exempt_word(token) {
                continue;
            }

            let Some(lang) = flattened.language_at_byte(word_start) else {
                continue;
            };
            match check_ordinal_token(token, lang.as_str()) {
                OrdinalCheck::ValidOrdinal => continue,
                OrdinalCheck::InvalidOrdinal { suggestion } => {
                    spans.push(ProofSpan {
                        paragraph_id,
                        utf16_start: flattened.utf16_at_byte(word_start),
                        utf16_end: flattened.utf16_at_byte(word_end),
                        category: ProofCategory::Spelling,
                        severity: ProofSeverity::Error,
                        code: "spelling.unknown_word".to_owned(),
                        message: format!("Invalid ordinal \"{token}\""),
                        suggestions: vec![suggestion],
                        compliance: None,
                    });
                    continue;
                }
                OrdinalCheck::NotOrdinal => {}
            }
            let Some((_, dict)) = self.resolve_dictionary_with_key(lang) else {
                continue;
            };
            if dict.check(token)
                || check_with_unbalanced_leading_glottal(chunk, rel_start, token, dict)
            {
                continue;
            }

            let suggestions = if include_suggestions {
                self.suggest_word(token, lang)
            } else {
                Vec::new()
            };

            spans.push(ProofSpan {
                paragraph_id,
                utf16_start: flattened.utf16_at_byte(word_start),
                utf16_end: flattened.utf16_at_byte(word_end),
                category: ProofCategory::Spelling,
                severity: ProofSeverity::Error,
                code: "spelling.unknown_word".to_owned(),
                message: format!("Unknown word \"{token}\""),
                suggestions,
                compliance: None,
            });
        }
    }

    fn is_exempt_word(&self, token: &str) -> bool {
        self.custom_dictionary.contains(token)
            || self.managed_custom_dictionary.contains(token)
            || self.ignored_words.contains(token)
    }
}

fn deduplicate_overlapped_legacy_spans(spans: &mut Vec<ProofSpan>, compliance_spans: &[ProofSpan]) {
    if compliance_spans.is_empty() {
        return;
    }
    spans.retain(|sp| {
        if !matches!(
            sp.code.as_str(),
            "style.typography_quotes_dashes"
                | "grammar.multilingual_punctuation"
                | "style.punctuation_spacing"
                | "style.double_space"
                | "style.wordiness"
                | "style.passive_voice"
        ) {
            return true;
        }
        !compliance_spans
            .iter()
            .any(|c| c.utf16_start < sp.utf16_end && sp.utf16_start < c.utf16_end)
    });
}

fn validate_paragraph_char_budget(runs: &[ProofRunInput<'_>]) -> Result<(), ProofError> {
    let mut total_chars = 0usize;
    for run in runs {
        for _ in run.text.chars() {
            total_chars += 1;
            if total_chars > MAX_PROOF_PARAGRAPH_CHARS {
                return Err(ProofError::ResourceLimitExceeded(format!(
                    "paragraph character count exceeds MAX_PROOF_PARAGRAPH_CHARS ({MAX_PROOF_PARAGRAPH_CHARS})"
                )));
            }
        }
    }
    Ok(())
}

fn is_wrapper_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '(' | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '<'
            | '>'
            | '"'
            | '\''
            | '“'
            | '”'
            | '‘'
            | '’'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
    )
}

fn check_with_unbalanced_leading_glottal(
    chunk: &str,
    rel_start: usize,
    token: &str,
    dict: &dyn DictionaryProvider,
) -> bool {
    let Some(prev) = chunk[..rel_start].chars().next_back() else {
        return false;
    };
    if !matches!(prev, '\'' | '’' | 'ʼ' | 'ꞌ') {
        return false;
    }
    let after = &chunk[rel_start + token.len()..];
    if after.starts_with(['\'', '’']) {
        return false;
    }
    let mut prefixed = String::with_capacity(prev.len_utf8() + token.len());
    prefixed.push(prev);
    prefixed.push_str(token);
    dict.check(&prefixed)
}

/// Computes the deterministic content hash used by [`ProofEngine`] for paragraph cache and LanguageTool overlays.
#[must_use]
pub fn hash_paragraph_runs(runs: &[ProofRunInput<'_>]) -> u64 {
    hash_runs(runs)
}

/// Computes a deterministic content hash incorporating optional [`RunFormatSnapshot`] metadata.
#[must_use]
pub fn hash_styled_runs(runs: &[StyledProofRunInput<'_>]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = FNV_OFFSET;
    let feed_bytes = |h: &mut u64, bytes: &[u8]| {
        for &byte in bytes {
            *h ^= u64::from(byte);
            *h = h.wrapping_mul(FNV_PRIME);
        }
    };

    feed_bytes(&mut hash, &(runs.len() as u64).to_le_bytes());
    for run in runs {
        feed_bytes(&mut hash, &(run.text.len() as u64).to_le_bytes());
        feed_bytes(&mut hash, run.text.as_bytes());
        let tag = LanguageTag::from_ooxml(run.lang);
        feed_bytes(&mut hash, &(tag.as_str().len() as u64).to_le_bytes());
        feed_bytes(&mut hash, tag.as_str().as_bytes());
        feed_bytes(&mut hash, &[u8::from(run.no_proof)]);
        if let Some(fmt) = run.format {
            feed_bytes(&mut hash, &[1]);
            let family = fmt.font_family.unwrap_or("");
            feed_bytes(&mut hash, &(family.len() as u64).to_le_bytes());
            feed_bytes(&mut hash, family.as_bytes());
            feed_bytes(&mut hash, &fmt.font_size_pt.to_bits().to_le_bytes());
            let flags = u8::from(fmt.bold)
                | (u8::from(fmt.italic) << 1)
                | (u8::from(fmt.underline) << 2)
                | (u8::from(fmt.all_caps) << 3)
                | (u8::from(fmt.small_caps) << 4)
                | (u8::from(fmt.superscript) << 5)
                | (u8::from(fmt.subscript) << 6);
            feed_bytes(&mut hash, &[flags]);
            if let Some(rgb) = fmt.color_rgb {
                feed_bytes(&mut hash, &[1, rgb[0], rgb[1], rgb[2]]);
            } else {
                feed_bytes(&mut hash, &[0]);
            }
        } else {
            feed_bytes(&mut hash, &[0]);
        }
    }

    hash
}

fn hash_runs(runs: &[ProofRunInput<'_>]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = FNV_OFFSET;
    let feed_bytes = |h: &mut u64, bytes: &[u8]| {
        for &byte in bytes {
            *h ^= u64::from(byte);
            *h = h.wrapping_mul(FNV_PRIME);
        }
    };

    feed_bytes(&mut hash, &(runs.len() as u64).to_le_bytes());
    for run in runs {
        feed_bytes(&mut hash, &(run.text.len() as u64).to_le_bytes());
        feed_bytes(&mut hash, run.text.as_bytes());
        let tag = LanguageTag::from_ooxml(run.lang);
        feed_bytes(&mut hash, &(tag.as_str().len() as u64).to_le_bytes());
        feed_bytes(&mut hash, tag.as_str().as_bytes());
        feed_bytes(&mut hash, &[u8::from(run.no_proof)]);
    }

    hash
}

#[cfg(test)]
mod tests;

mod store_cache_entry;
