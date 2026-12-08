use std::ops::Range;

use rocx_contracts::NodeId;
use unicode_segmentation::UnicodeSegmentation;

use crate::hunspell::{is_email, is_url};
use crate::language::ProofRunInput;
use crate::limits::MAX_SPANS_PER_PARAGRAPH;
pub use crate::rules::ProofRuleMetadata;
use crate::rules::{
    FlattenedParagraph, ProofCategory, ProofRule, ProofSeverity, ProofSpan,
    is_horizontal_whitespace_only, is_word_token,
};

const BUILTIN_RULE_METADATA: [ProofRuleMetadata; 14] = [
    ProofRuleMetadata {
        id: "grammar.repeated_word",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarRepeatedWord.title",
        description_key: "proofing.rules.grammarRepeatedWord.desc",
    },
    ProofRuleMetadata {
        id: "grammar.article_an",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarArticleAn.title",
        description_key: "proofing.rules.grammarArticleAn.desc",
    },
    ProofRuleMetadata {
        id: "grammar.sentence_capitalization",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarSentenceCapitalization.title",
        description_key: "proofing.rules.grammarSentenceCapitalization.desc",
    },
    ProofRuleMetadata {
        id: "grammar.unpaired_brackets",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarUnpairedBrackets.title",
        description_key: "proofing.rules.grammarUnpairedBrackets.desc",
    },
    ProofRuleMetadata {
        id: "grammar.mixed_case_word",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarMixedCaseWord.title",
        description_key: "proofing.rules.grammarMixedCaseWord.desc",
    },
    ProofRuleMetadata {
        id: "grammar.subject_verb_common",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarSubjectVerbCommon.title",
        description_key: "proofing.rules.grammarSubjectVerbCommon.desc",
    },
    ProofRuleMetadata {
        id: "grammar.confused_words",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarConfusedWords.title",
        description_key: "proofing.rules.grammarConfusedWords.desc",
    },
    ProofRuleMetadata {
        id: "grammar.multilingual_punctuation",
        category: ProofCategory::Grammar,
        default_severity: ProofSeverity::Warning,
        title_key: "proofing.rules.grammarMultilingualPunctuation.title",
        description_key: "proofing.rules.grammarMultilingualPunctuation.desc",
    },
    ProofRuleMetadata {
        id: "style.double_space",
        category: ProofCategory::Style,
        default_severity: ProofSeverity::Suggestion,
        title_key: "proofing.rules.styleDoubleSpace.title",
        description_key: "proofing.rules.styleDoubleSpace.desc",
    },
    ProofRuleMetadata {
        id: "style.punctuation_spacing",
        category: ProofCategory::Style,
        default_severity: ProofSeverity::Suggestion,
        title_key: "proofing.rules.stylePunctuationSpacing.title",
        description_key: "proofing.rules.stylePunctuationSpacing.desc",
    },
    ProofRuleMetadata {
        id: "style.repeated_punctuation",
        category: ProofCategory::Style,
        default_severity: ProofSeverity::Suggestion,
        title_key: "proofing.rules.styleRepeatedPunctuation.title",
        description_key: "proofing.rules.styleRepeatedPunctuation.desc",
    },
    ProofRuleMetadata {
        id: "style.passive_voice",
        category: ProofCategory::Style,
        default_severity: ProofSeverity::Suggestion,
        title_key: "proofing.rules.stylePassiveVoice.title",
        description_key: "proofing.rules.stylePassiveVoice.desc",
    },
    ProofRuleMetadata {
        id: "style.wordiness",
        category: ProofCategory::Style,
        default_severity: ProofSeverity::Suggestion,
        title_key: "proofing.rules.styleWordiness.title",
        description_key: "proofing.rules.styleWordiness.desc",
    },
    ProofRuleMetadata {
        id: "style.typography_quotes_dashes",
        category: ProofCategory::Style,
        default_severity: ProofSeverity::Suggestion,
        title_key: "proofing.rules.styleTypographyQuotesDashes.title",
        description_key: "proofing.rules.styleTypographyQuotesDashes.desc",
    },
];

/// Returns static metadata descriptors for all 14 built-in grammar and style rules.
#[must_use]
pub const fn builtin_rule_metadata() -> &'static [ProofRuleMetadata] {
    &BUILTIN_RULE_METADATA
}

/// Built-in grammar rule flagging English `"a"` / `"an"` article mismatches.
#[derive(Debug, Clone, Copy, Default)]
pub struct ArticleAnRule;

impl ProofRule for ArticleAnRule {
    fn id(&self) -> &'static str {
        "grammar.article_an"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let tokens = collect_word_tokens(&flattened, &excluded);

        for (idx, pair) in tokens.windows(2).enumerate() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let article = &pair[0];
            let next = &pair[1];
            if article.skip || next.skip || !is_english_at(&flattened, article.start) {
                continue;
            }
            if !is_horizontal_whitespace_only(&flattened.text[article.end..next.start]) {
                continue;
            }
            if !matches!(article.text, "a" | "A" | "an" | "An") {
                continue;
            }
            if article.text == "A" && is_mid_sentence_label(&flattened.text, &tokens, idx) {
                continue;
            }
            if is_non_article_follower(&next.lower) {
                continue;
            }

            let Some(expected) =
                expected_article_for_word(next.text, &next.lower, &flattened.text[next.end..])
            else {
                continue;
            };
            if expected == article.lower {
                continue;
            }

            let suggestion = match_leading_case(article.text, expected);
            push_span(
                &flattened,
                out,
                ProofSpanRequest {
                    paragraph_id,
                    byte_range: article.start..article.end,
                    category: ProofCategory::Grammar,
                    severity: ProofSeverity::Warning,
                    code: self.id(),
                    message: format!("Use \"{suggestion}\" before \"{}\"", next.text),
                    suggestions: vec![suggestion],
                },
            );
        }
    }
}

/// Built-in grammar rule flagging lowercase sentence starts after terminal punctuation.
#[derive(Debug, Clone, Copy, Default)]
pub struct SentenceCapitalizationRule;

impl ProofRule for SentenceCapitalizationRule {
    fn id(&self) -> &'static str {
        "grammar.sentence_capitalization"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let text = &flattened.text;

        for (byte_idx, ch) in text.char_indices() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !matches!(ch, '.' | '!' | '?') {
                continue;
            }
            if is_excluded(byte_idx..byte_idx + 1, &excluded)
                || flattened.overlaps_no_proof(byte_idx..byte_idx + 1)
            {
                continue;
            }
            if ch == '.' && should_skip_sentence_dot(text, byte_idx) {
                continue;
            }

            let Some((word_start, word_end, word)) =
                next_sentence_word(text, byte_idx + ch.len_utf8())
            else {
                continue;
            };
            if is_excluded(word_start..word_end, &excluded)
                || flattened.overlaps_no_proof(word_start..word_end)
            {
                continue;
            }
            if is_lowercase_sentence_candidate(word) {
                let capitalized = capitalize_first(word);
                push_span(
                    &flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: word_start..word_end,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: self.id(),
                        message: format!("Capitalize sentence start \"{word}\""),
                        suggestions: vec![capitalized],
                    },
                );
            }
        }
    }
}

/// Built-in grammar rule flagging unmatched brackets, guillemets, and ASCII double quotes.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnpairedBracketsRule;

impl ProofRule for UnpairedBracketsRule {
    fn id(&self) -> &'static str {
        "grammar.unpaired_brackets"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let text = &flattened.text;
        let mut stack: Vec<(char, usize, usize)> = Vec::new();
        let mut open_quote: Option<(usize, usize)> = None;
        let mut unmatched: Vec<(usize, usize, char)> = Vec::new();
        let mut skip_until_byte = 0usize;

        for (byte_idx, ch) in text.char_indices() {
            if byte_idx < skip_until_byte {
                continue;
            }
            let end = byte_idx + ch.len_utf8();
            if is_excluded(byte_idx..end, &excluded) || flattened.overlaps_no_proof(byte_idx..end) {
                continue;
            }

            if ch == '"' {
                handle_ascii_quote(text, byte_idx, &mut open_quote);
                continue;
            }
            if matches!(ch, '(' | '[' | '{') {
                if matches!(ch, '(' | '[')
                    && let Some(interval_end) = find_math_interval_end(text, byte_idx, ch)
                {
                    skip_until_byte = interval_end;
                    continue;
                }
                stack.push((ch, byte_idx, end));
                continue;
            }
            if matches!(ch, '«' | '»') {
                handle_guillemet(&flattened, ch, byte_idx, end, &mut stack, &mut unmatched);
                continue;
            }
            if matches!(ch, ')' | ']' | '}') {
                handle_closing_bracket(&flattened, ch, byte_idx, end, &mut stack, &mut unmatched);
            }
        }

        for (open_ch, start, end) in stack {
            unmatched.push((start, end, open_ch));
        }
        if let Some((start, end)) = open_quote {
            unmatched.push((start, end, '"'));
        }
        unmatched.sort_by_key(|&(start, end, _)| (start, end));

        for (start, end, symbol) in unmatched {
            if !push_span(
                &flattened,
                out,
                ProofSpanRequest {
                    paragraph_id,
                    byte_range: start..end,
                    category: ProofCategory::Grammar,
                    severity: ProofSeverity::Warning,
                    code: self.id(),
                    message: format!("Unpaired delimiter '{symbol}'"),
                    suggestions: Vec::new(),
                },
            ) {
                break;
            }
        }
    }
}

/// Built-in grammar rule flagging accidental Caps-Lock or Shift-slip mixed-case typos.
#[derive(Debug, Clone, Copy, Default)]
pub struct MixedCaseWordRule;

impl ProofRule for MixedCaseWordRule {
    fn id(&self) -> &'static str {
        "grammar.mixed_case_word"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let tokens = collect_word_tokens(&flattened, &excluded);

        for tok in tokens {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if tok.skip {
                continue;
            }
            let Some(suggestions) = mixed_case_suggestions(tok.text, &tok.lower) else {
                continue;
            };
            push_span(
                &flattened,
                out,
                ProofSpanRequest {
                    paragraph_id,
                    byte_range: tok.start..tok.end,
                    category: ProofCategory::Grammar,
                    severity: ProofSeverity::Warning,
                    code: self.id(),
                    message: format!("Unexpected mixed casing in \"{}\"", tok.text),
                    suggestions,
                },
            );
        }
    }
}

/// Built-in grammar rule flagging clear English pronoun/auxiliary agreement errors.
#[derive(Debug, Clone, Copy, Default)]
pub struct SubjectVerbCommonRule;

impl ProofRule for SubjectVerbCommonRule {
    fn id(&self) -> &'static str {
        "grammar.subject_verb_common"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let tokens = collect_word_tokens(&flattened, &excluded);

        for (idx, pair) in tokens.windows(2).enumerate() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let subj = &pair[0];
            let verb = &pair[1];
            if subj.skip || verb.skip || !is_english_at(&flattened, subj.start) {
                continue;
            }
            if !is_horizontal_whitespace_only(&flattened.text[subj.end..verb.start]) {
                continue;
            }

            let replacement_verb = match (subj.lower.as_str(), verb.lower.as_str()) {
                ("they" | "we" | "you", "was") => Some("were"),
                ("he" | "she" | "it", "were")
                    if !is_compound_subject_preceded(&flattened.text, &tokens, idx)
                        && !has_subjunctive_trigger(
                            &flattened.text,
                            &tokens[..idx],
                            subj.start,
                        ) =>
                {
                    Some("was")
                }
                _ => None,
            };

            if let Some(target_verb) = replacement_verb {
                let suggestion =
                    match_leading_case(subj.text, &format!("{} {target_verb}", subj.lower));
                push_span(
                    &flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: subj.start..verb.end,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: self.id(),
                        message: format!("Subject-verb agreement: consider \"{suggestion}\""),
                        suggestions: vec![suggestion],
                    },
                );
            }
        }
    }
}

/// Built-in grammar rule flagging high-confidence English confused words and phrases.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConfusedWordsRule;

impl ProofRule for ConfusedWordsRule {
    fn id(&self) -> &'static str {
        "grammar.confused_words"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let tokens = collect_word_tokens(&flattened, &excluded);

        for (idx, tok) in tokens.iter().enumerate() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if tok.skip || !is_english_at(&flattened, tok.start) {
                continue;
            }
            if tok.lower == "alot" {
                let suggestion = match_leading_case(tok.text, "a lot");
                push_span(
                    &flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: tok.start..tok.end,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: self.id(),
                        message: format!("Did you mean \"{suggestion}\"?"),
                        suggestions: vec![suggestion],
                    },
                );
                continue;
            }

            let Some(next) = tokens.get(idx + 1) else {
                continue;
            };
            if next.skip || !is_horizontal_whitespace_only(&flattened.text[tok.end..next.start]) {
                continue;
            }

            let third = tokens.get(idx + 2).filter(|t| {
                !t.skip && is_horizontal_whitespace_only(&flattened.text[next.end..t.start])
            });
            if let Some(phrase) = match_confused_pair(&tok.lower, &next.lower, third) {
                let suggestion = match_leading_case(tok.text, &phrase);
                push_span(
                    &flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: tok.start..next.end,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: self.id(),
                        message: format!("Did you mean \"{suggestion}\"?"),
                        suggestions: vec![suggestion],
                    },
                );
            }
        }
    }
}

/// Built-in grammar rule checking locale-specific punctuation for French, Spanish, and German.
#[derive(Debug, Clone, Copy, Default)]
pub struct MultilingualPunctuationRule;

impl ProofRule for MultilingualPunctuationRule {
    fn id(&self) -> &'static str {
        "grammar.multilingual_punctuation"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let mut spanish = SpanishQuoteState::default();

        for (byte_idx, ch) in flattened.text.char_indices() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let end = byte_idx + ch.len_utf8();
            if is_excluded(byte_idx..end, &excluded) || flattened.overlaps_no_proof(byte_idx..end) {
                continue;
            }

            let Some(lang) = flattened.language_at_byte(byte_idx) else {
                continue;
            };
            match lang.language() {
                "fr" => check_french_char(self.id(), paragraph_id, &flattened, byte_idx, ch, out),
                "de" => check_german_char(self.id(), paragraph_id, &flattened, byte_idx, ch, out),
                "es" => check_spanish_char(
                    self.id(),
                    paragraph_id,
                    &flattened,
                    byte_idx..end,
                    ch,
                    &mut spanish,
                    out,
                ),
                _ => {
                    if ch == '?' {
                        spanish.open_iq = None;
                    } else if ch == '!' {
                        spanish.open_ex = None;
                    }
                }
            }
        }

        for range in [spanish.open_iq, spanish.open_ex].into_iter().flatten() {
            if !push_span(
                &flattened,
                out,
                ProofSpanRequest {
                    paragraph_id,
                    byte_range: range,
                    category: ProofCategory::Grammar,
                    severity: ProofSeverity::Warning,
                    code: self.id(),
                    message: "Unclosed Spanish opening punctuation mark".to_owned(),
                    suggestions: Vec::new(),
                },
            ) {
                break;
            }
        }
    }
}

/// Built-in style rule checking extraneous space before punctuation and missing space after `,`/`;`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PunctuationSpacingRule;

impl ProofRule for PunctuationSpacingRule {
    fn id(&self) -> &'static str {
        "style.punctuation_spacing"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let text = &flattened.text;

        for (byte_idx, ch) in text.char_indices() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !matches!(ch, ',' | '.' | ';' | ':' | '!' | '?') {
                continue;
            }
            let end = byte_idx + 1;
            if is_excluded(byte_idx..end, &excluded) || flattened.overlaps_no_proof(byte_idx..end) {
                continue;
            }

            check_space_before_punctuation(self.id(), paragraph_id, &flattened, byte_idx, ch, out);
            if matches!(ch, ',' | ';') && out.len() < MAX_SPANS_PER_PARAGRAPH {
                check_missing_space_after_comma_semi(
                    self.id(),
                    paragraph_id,
                    &flattened,
                    byte_idx,
                    ch,
                    out,
                );
            }
        }
    }
}

/// Built-in style rule flagging accidental repeated punctuation (`,,`, `..`, `??`, `!!`, `;;`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RepeatedPunctuationRule;

impl ProofRule for RepeatedPunctuationRule {
    fn id(&self) -> &'static str {
        "style.repeated_punctuation"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let bytes = flattened.text.as_bytes();
        let mut idx = 0usize;

        while idx < bytes.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
            let b = bytes[idx];
            if !matches!(b, b',' | b'.' | b'?' | b'!' | b';') {
                idx += 1;
                continue;
            }
            let start = idx;
            while idx < bytes.len() && bytes[idx] == b {
                idx += 1;
            }
            let count = idx - start;
            let should_flag = if b == b'.' {
                count == 2 && !is_relative_path_dotdot(&flattened.text, start, idx)
            } else {
                count >= 2
            };
            if !should_flag
                || is_excluded(start..idx, &excluded)
                || flattened.overlaps_no_proof(start..idx)
            {
                continue;
            }
            let single = char::from(b).to_string();
            push_span(
                &flattened,
                out,
                ProofSpanRequest {
                    paragraph_id,
                    byte_range: start..idx,
                    category: ProofCategory::Style,
                    severity: ProofSeverity::Suggestion,
                    code: self.id(),
                    message: format!("Repeated punctuation \"{}\"", &flattened.text[start..idx]),
                    suggestions: vec![single],
                },
            );
        }
    }
}

/// Built-in style rule flagging simple English `be`-auxiliary + past-participle passive voice.
#[derive(Debug, Clone, Copy, Default)]
pub struct PassiveVoiceRule;

impl ProofRule for PassiveVoiceRule {
    fn id(&self) -> &'static str {
        "style.passive_voice"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let tokens = collect_word_tokens(&flattened, &excluded);

        for pair in tokens.windows(2) {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let aux = &pair[0];
            let part = &pair[1];
            if aux.skip || part.skip || !is_english_at(&flattened, aux.start) {
                continue;
            }
            if !is_horizontal_whitespace_only(&flattened.text[aux.end..part.start]) {
                continue;
            }
            if !matches!(aux.lower.as_str(), "is" | "was" | "were" | "are" | "been") {
                continue;
            }
            if is_capitalized_proper_noun(part.text) || !is_past_participle_token(&part.lower) {
                continue;
            }
            push_span(
                &flattened,
                out,
                ProofSpanRequest {
                    paragraph_id,
                    byte_range: aux.start..part.end,
                    category: ProofCategory::Style,
                    severity: ProofSeverity::Suggestion,
                    code: self.id(),
                    message: format!("Possible passive voice: \"{} {}\"", aux.text, part.text),
                    suggestions: Vec::new(),
                },
            );
        }
    }
}

/// Built-in style rule flagging curated redundant English phrases with concise replacements.
#[derive(Debug, Clone, Copy, Default)]
pub struct WordinessRule;

const WORDY_PHRASES: &[(&[&str], &str)] = &[
    (&["due", "to", "the", "fact", "that"], "because"),
    (&["at", "this", "point", "in", "time"], "now"),
    (&["for", "the", "purpose", "of"], "for"),
    (&["in", "the", "event", "that"], "if"),
    (&["in", "order", "to"], "to"),
];

impl ProofRule for WordinessRule {
    fn id(&self) -> &'static str {
        "style.wordiness"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let tokens = collect_word_tokens(&flattened, &excluded);
        let mut idx = 0usize;

        while idx < tokens.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
            if tokens[idx].skip || !is_english_at(&flattened, tokens[idx].start) {
                idx += 1;
                continue;
            }
            if let Some((len, replacement)) = match_wordy_phrase(&flattened.text, &tokens[idx..]) {
                let first = &tokens[idx];
                let last = &tokens[idx + len - 1];
                let suggestion = match_leading_case(first.text, replacement);
                push_span(
                    &flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: first.start..last.end,
                        category: ProofCategory::Style,
                        severity: ProofSeverity::Suggestion,
                        code: self.id(),
                        message: format!("Wordy phrase; consider \"{suggestion}\""),
                        suggestions: vec![suggestion],
                    },
                );
                idx += len;
            } else {
                idx += 1;
            }
        }
    }
}

/// Built-in style rule suggesting typographic em-dashes (`—`) and ellipses (`…`).
#[derive(Debug, Clone, Copy, Default)]
pub struct TypographyQuotesDashesRule;

impl ProofRule for TypographyQuotesDashesRule {
    fn id(&self) -> &'static str {
        "style.typography_quotes_dashes"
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
        let excluded = collect_excluded_ranges(&flattened.text);
        let bytes = flattened.text.as_bytes();
        let mut idx = 0usize;

        while idx < bytes.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
            if bytes[idx] == b'-' {
                idx = check_double_hyphen(self.id(), paragraph_id, &flattened, &excluded, idx, out);
            } else if bytes[idx] == b'.' {
                idx =
                    check_ascii_ellipsis(self.id(), paragraph_id, &flattened, &excluded, idx, out);
            } else {
                idx += 1;
            }
        }
    }
}

struct ProofSpanRequest<'a> {
    paragraph_id: NodeId,
    byte_range: Range<usize>,
    category: ProofCategory,
    severity: ProofSeverity,
    code: &'a str,
    message: String,
    suggestions: Vec<String>,
}

fn push_span(
    flattened: &FlattenedParagraph,
    out: &mut Vec<ProofSpan>,
    req: ProofSpanRequest<'_>,
) -> bool {
    if out.len() >= MAX_SPANS_PER_PARAGRAPH || flattened.overlaps_no_proof(req.byte_range.clone()) {
        return out.len() < MAX_SPANS_PER_PARAGRAPH;
    }
    out.push(ProofSpan {
        paragraph_id: req.paragraph_id,
        utf16_start: flattened.utf16_at_byte(req.byte_range.start),
        utf16_end: flattened.utf16_at_byte(req.byte_range.end),
        category: req.category,
        severity: req.severity,
        code: req.code.to_owned(),
        message: req.message,
        suggestions: req.suggestions,
        compliance: None,
    });
    out.len() < MAX_SPANS_PER_PARAGRAPH
}

struct WordToken<'a> {
    text: &'a str,
    lower: String,
    start: usize,
    end: usize,
    skip: bool,
}

fn collect_word_tokens<'a>(
    flattened: &'a FlattenedParagraph,
    excluded: &[Range<usize>],
) -> Vec<WordToken<'a>> {
    let mut tokens = Vec::new();
    for (byte_start, word) in flattened.text.split_word_bound_indices() {
        if !is_word_token(word) {
            continue;
        }
        let byte_end = byte_start + word.len();
        let skip = flattened.overlaps_no_proof(byte_start..byte_end)
            || is_excluded(byte_start..byte_end, excluded);
        tokens.push(WordToken {
            text: word,
            lower: word.to_lowercase(),
            start: byte_start,
            end: byte_end,
            skip,
        });
    }
    tokens
}

pub(crate) fn collect_excluded_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut idx = 0usize;
    while idx < text.len() {
        let Some(rel_start) = text[idx..].find(|c: char| !c.is_whitespace()) else {
            break;
        };
        let chunk_start = idx + rel_start;
        let chunk_end = text[chunk_start..]
            .find(char::is_whitespace)
            .map_or(text.len(), |rel| chunk_start + rel);
        let chunk = &text[chunk_start..chunk_end];
        let (trim_start, trim_end) = trim_wrapper_bounds(chunk, chunk_start);
        if trim_start < trim_end {
            let trimmed = &text[trim_start..trim_end];
            if is_url(trimmed) || is_email(trimmed) {
                ranges.push(trim_start..trim_end);
            }
        }
        idx = chunk_end;
    }
    ranges
}

fn wrapper_open_slot(ch: char) -> Option<usize> {
    match ch {
        '(' => Some(0),
        '[' => Some(1),
        '{' => Some(2),
        '<' => Some(3),
        _ => None,
    }
}

fn wrapper_close_slot(ch: char) -> Option<usize> {
    match ch {
        ')' => Some(0),
        ']' => Some(1),
        '}' => Some(2),
        '>' => Some(3),
        _ => None,
    }
}

fn is_non_bracket_wrapper(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '“' | '”' | '‘' | '’' | ',' | '.' | ';' | ':' | '!' | '?' | '«' | '»'
    )
}

fn trim_wrapper_bounds(chunk: &str, base: usize) -> (usize, usize) {
    let mut leading = 0usize;
    let mut stripped_lead = [0usize; 4];
    for ch in chunk.chars() {
        if let Some(slot) = wrapper_open_slot(ch) {
            stripped_lead[slot] += 1;
            leading += ch.len_utf8();
        } else if wrapper_close_slot(ch).is_some() || is_non_bracket_wrapper(ch) {
            leading += ch.len_utf8();
        } else {
            break;
        }
    }

    let inner = &chunk[leading..];
    let mut open_counts = [0usize; 4];
    let mut close_counts = [0usize; 4];
    for ch in inner.chars() {
        if let Some(slot) = wrapper_open_slot(ch) {
            open_counts[slot] += 1;
        } else if let Some(slot) = wrapper_close_slot(ch) {
            close_counts[slot] += 1;
        }
    }

    let mut trailing = 0usize;
    for ch in inner.chars().rev() {
        if is_non_bracket_wrapper(ch) || wrapper_open_slot(ch).is_some() {
            trailing += ch.len_utf8();
        } else if let Some(slot) = wrapper_close_slot(ch) {
            if stripped_lead[slot] > 0 || close_counts[slot] > open_counts[slot] {
                stripped_lead[slot] = stripped_lead[slot].saturating_sub(1);
                close_counts[slot] = close_counts[slot].saturating_sub(1);
                trailing += ch.len_utf8();
            } else {
                break;
            }
        } else {
            break;
        }
    }

    let start = base + leading;
    let end = (base + chunk.len()).saturating_sub(trailing);
    (start, end)
}

pub(crate) fn is_excluded(range: Range<usize>, excluded: &[Range<usize>]) -> bool {
    let idx = excluded.partition_point(|ex| ex.end <= range.start);
    excluded
        .get(idx)
        .is_some_and(|ex| ex.start < range.end && range.start < ex.end)
}

fn is_english_at(flattened: &FlattenedParagraph, byte_offset: usize) -> bool {
    flattened
        .language_at_byte(byte_offset)
        .is_some_and(|tag| tag.language() == "en")
}

fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().collect();
    out.push_str(chars.as_str());
    out
}

fn match_leading_case(source: &str, replacement: &str) -> String {
    if source.chars().next().is_some_and(char::is_uppercase) {
        capitalize_first(replacement)
    } else {
        replacement.to_owned()
    }
}

fn is_mid_sentence_label(text: &str, tokens: &[WordToken<'_>], idx: usize) -> bool {
    let Some(prev) = idx.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return false;
    };
    let gap = &text[prev.end..tokens[idx].start];
    !gap.contains(['.', '!', '?', '\n', '\r', ':', '"', '“', '('])
}

fn is_non_article_follower(lower: &str) -> bool {
    matches!(
        lower,
        "and"
            | "or"
            | "nor"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "equals"
            | "vs"
            | "versus"
    )
}

fn expected_article_for_word(word: &str, lower: &str, after: &str) -> Option<&'static str> {
    let stem = lower
        .strip_suffix("'s")
        .or_else(|| lower.strip_suffix("’s"))
        .unwrap_or(lower);
    if is_silent_h_word(stem) {
        return Some("an");
    }
    if is_consonant_u_eu_o_word(stem) {
        return Some("a");
    }
    if is_ascii_initialism_token(word) {
        return expected_article_for_initialism(word, after);
    }
    let first = word.chars().next()?.to_lowercase().next()?;
    if is_vowel_letter(first) {
        Some("an")
    } else if first.is_alphabetic() {
        Some("a")
    } else {
        None
    }
}

fn is_silent_h_word(stem: &str) -> bool {
    stem.starts_with("hour")
        || stem.starts_with("honest")
        || stem.starts_with("honor")
        || stem.starts_with("honour")
        || stem.starts_with("heir")
        || matches!(stem, "herb" | "herbs" | "herbal" | "herbaceous")
}

fn is_consonant_u_eu_o_word(stem: &str) -> bool {
    stem.starts_with("eu")
        || matches!(stem, "ewe" | "ewes" | "one" | "once")
        || stem.starts_with("univers")
        || stem.starts_with("uniform")
        || stem.starts_with("unique")
        || stem.starts_with("unify")
        || stem.starts_with("unific")
        || stem.starts_with("unilat")
        || stem.starts_with("union")
        || stem.starts_with("unisex")
        || stem.starts_with("unicorn")
        || stem.starts_with("unicycl")
        || stem.starts_with("unival")
        || matches!(
            stem,
            "unit"
                | "units"
                | "unitary"
                | "unity"
                | "unite"
                | "united"
                | "unites"
                | "uniting"
                | "use"
                | "used"
                | "uses"
        )
        || stem.starts_with("user")
        || stem.starts_with("usag")
        || stem.starts_with("usabl")
        || stem.starts_with("useful")
        || stem.starts_with("useless")
        || stem.starts_with("usual")
        || stem.starts_with("usurp")
        || stem.starts_with("utensil")
        || stem.starts_with("utilit")
        || stem.starts_with("utiliz")
        || stem.starts_with("utop")
        || stem.starts_with("ukulel")
        || stem.starts_with("uranium")
        || stem.starts_with("urinal")
        || stem.starts_with("urolog")
        || stem.starts_with("uvula")
}

fn is_ascii_initialism_token(word: &str) -> bool {
    let bytes = word.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_uppercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn expected_article_for_initialism(word: &str, after: &str) -> Option<&'static str> {
    let first = word.as_bytes()[0];
    if word.len() == 1 {
        return if after.starts_with('-') {
            Some(if is_vowel_sound_letter(first) {
                "an"
            } else {
                "a"
            })
        } else {
            None
        };
    }

    let alpha_only: String = word.chars().filter(|ch| ch.is_ascii_uppercase()).collect();
    let has_digits = word.bytes().any(|b| b.is_ascii_digit());
    if has_digits && alpha_only.len() == 1 {
        return Some(if is_vowel_sound_letter(first) {
            "an"
        } else {
            "a"
        });
    }
    if is_known_vowel_initialism(word) || is_known_vowel_initialism(&alpha_only) {
        return Some("an");
    }
    if is_known_consonant_initialism(word)
        || is_known_consonant_initialism(&alpha_only)
        || (has_digits && first == b'U')
    {
        return Some("a");
    }
    let has_vowel = alpha_only
        .bytes()
        .any(|b| matches!(b, b'A' | b'E' | b'I' | b'O' | b'U' | b'Y'));
    if !has_vowel {
        return Some(if is_vowel_sound_letter(first) {
            "an"
        } else {
            "a"
        });
    }
    Some(if matches!(first, b'A' | b'E' | b'I' | b'O' | b'U') {
        "an"
    } else {
        "a"
    })
}

fn is_vowel_sound_letter(ch: u8) -> bool {
    matches!(
        ch,
        b'A' | b'E' | b'F' | b'H' | b'I' | b'L' | b'M' | b'N' | b'O' | b'R' | b'S' | b'X'
    )
}

fn is_known_vowel_initialism(word: &str) -> bool {
    matches!(
        word,
        "MBA"
            | "MFA"
            | "MPA"
            | "MSA"
            | "MVA"
            | "MIT"
            | "MRI"
            | "MSN"
            | "MSI"
            | "FBI"
            | "FDA"
            | "FHA"
            | "FMLA"
            | "FOIA"
            | "FYI"
            | "HMO"
            | "HBO"
            | "HSA"
            | "HUD"
            | "LED"
            | "LRU"
            | "NBA"
            | "NCAA"
            | "NDA"
            | "NGO"
            | "NRA"
            | "NSA"
            | "OPEC"
            | "OS"
            | "RFI"
            | "RFP"
            | "RFQ"
            | "RMA"
            | "ROI"
            | "RSA"
            | "SBA"
            | "SEC"
            | "SEO"
            | "SLA"
            | "SLR"
            | "SME"
            | "SNA"
            | "SOA"
            | "SOP"
            | "SRE"
            | "SSO"
            | "SUV"
            | "XHTML"
            | "XRAY"
            | "AI"
            | "API"
            | "AR"
            | "ER"
            | "ES"
            | "EU"
    )
}

fn is_known_consonant_initialism(word: &str) -> bool {
    matches!(
        word,
        "URL"
            | "URI"
            | "URN"
            | "USB"
            | "UI"
            | "UX"
            | "UUID"
            | "UDP"
            | "UTF"
            | "USA"
            | "US"
            | "UK"
            | "UN"
            | "UFO"
            | "UHF"
            | "UCLA"
            | "UPS"
            | "UNESCO"
            | "UNICEF"
            | "USSR"
    )
}

fn is_vowel_letter(ch: char) -> bool {
    matches!(
        ch,
        'a' | 'e'
            | 'i'
            | 'o'
            | 'u'
            | 'á'
            | 'à'
            | 'â'
            | 'ä'
            | 'é'
            | 'è'
            | 'ê'
            | 'ë'
            | 'í'
            | 'ì'
            | 'î'
            | 'ï'
            | 'ó'
            | 'ò'
            | 'ô'
            | 'ö'
            | 'ú'
            | 'ù'
            | 'û'
            | 'ü'
    )
}

fn should_skip_sentence_dot(text: &str, dot_idx: usize) -> bool {
    if text[..dot_idx].ends_with('.') || text[dot_idx + 1..].starts_with('.') {
        return true;
    }
    if text[..dot_idx].ends_with(". ") || text[dot_idx + 1..].starts_with(" .") {
        return true;
    }
    let chunk_start = text[..dot_idx]
        .char_indices()
        .rev()
        .find(|&(_, ch)| ch.is_whitespace())
        .map_or(0, |(ws_idx, ch)| ws_idx + ch.len_utf8());
    let raw_token = &text[chunk_start..=dot_idx];
    let trimmed = raw_token.trim_start_matches(['(', '[', '{', '"', '\'', '“', '‘', '«']);
    if is_abbreviation_dot(trimmed) {
        return true;
    }
    let before_chunk = &text[..chunk_start];
    let digits = trimmed.trim_end_matches('.');
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && before_chunk.chars().all(|c| c == ' ' || c == '\t')
}

fn is_abbreviation_dot(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if let Some(prefix) = lower.strip_suffix('.')
        && prefix.contains('.')
    {
        return true;
    }
    matches!(
        lower.as_str(),
        "e.g."
            | "i.e."
            | "etc."
            | "vs."
            | "v."
            | "dr."
            | "mr."
            | "mrs."
            | "ms."
            | "prof."
            | "fig."
            | "no."
            | "st."
            | "jr."
            | "sr."
            | "inc."
            | "ltd."
            | "corp."
            | "co."
            | "est."
            | "approx."
            | "cf."
            | "al."
            | "p."
            | "pp."
            | "vol."
            | "ch."
            | "sec."
            | "dept."
            | "gov."
            | "gen."
            | "col."
            | "lt."
            | "sgt."
            | "capt."
            | "rev."
            | "hon."
            | "jan."
            | "feb."
            | "mar."
            | "apr."
            | "aug."
            | "sep."
            | "sept."
            | "oct."
            | "nov."
            | "dec."
            | "mon."
            | "tue."
            | "wed."
            | "thu."
            | "fri."
            | "sat."
            | "sun."
    )
}

fn next_sentence_word(text: &str, after_punct: usize) -> Option<(usize, usize, &str)> {
    let mut cursor = after_punct;
    while let Some(ch) = text[cursor..].chars().next() {
        if matches!(ch, ')' | ']' | '"' | '\'' | '”' | '’' | '»') {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    let ws_start = cursor;
    while let Some(ch) = text[cursor..].chars().next() {
        if ch.is_whitespace() {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    if cursor == ws_start {
        return None;
    }
    let (rel_start, token) = text[cursor..].split_word_bound_indices().next()?;
    if rel_start != 0 || !is_word_token(token) {
        return None;
    }
    Some((cursor, cursor + token.len(), token))
}

fn is_lowercase_sentence_candidate(word: &str) -> bool {
    let Some(first) = word.chars().next() else {
        return false;
    };
    if !first.is_lowercase() {
        return false;
    }
    !word.chars().skip(1).any(char::is_uppercase)
}

fn handle_ascii_quote(text: &str, byte_idx: usize, open_quote: &mut Option<(usize, usize)>) {
    if open_quote.is_some() {
        *open_quote = None;
        return;
    }
    let prev_is_digit = text[..byte_idx]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_digit());
    let next_is_alpha = text[byte_idx + 1..]
        .chars()
        .next()
        .is_some_and(char::is_alphabetic);
    if prev_is_digit && !next_is_alpha {
        return;
    }
    *open_quote = Some((byte_idx, byte_idx + 1));
}

fn find_math_interval_end(text: &str, open_idx: usize, open_ch: char) -> Option<usize> {
    let target_close = if open_ch == '(' { ']' } else { ')' };
    let rest = &text[open_idx + 1..];
    let mut has_comma = false;
    for (rel_idx, ch) in rest.char_indices() {
        if ch == target_close {
            return has_comma.then_some(open_idx + 1 + rel_idx + 1);
        }
        if ch == ',' {
            has_comma = true;
            continue;
        }
        if !matches!(ch, '0'..='9' | '.' | '-' | '+' | ' ' | '∞') {
            return None;
        }
    }
    None
}

fn pop_matching_opener(
    expected_open: char,
    stack: &mut Vec<(char, usize, usize)>,
    unmatched: &mut Vec<(usize, usize, char)>,
) -> bool {
    let Some(pos) = stack
        .iter()
        .rposition(|&(open, _, _)| open == expected_open)
    else {
        return false;
    };
    while stack.len() > pos + 1 {
        if let Some((unclosed, start, open_end)) = stack.pop() {
            unmatched.push((start, open_end, unclosed));
        }
    }
    stack.pop();
    true
}

fn handle_guillemet(
    flattened: &FlattenedParagraph,
    ch: char,
    byte_idx: usize,
    end: usize,
    stack: &mut Vec<(char, usize, usize)>,
    unmatched: &mut Vec<(usize, usize, char)>,
) {
    let is_de = flattened
        .language_at_byte(byte_idx)
        .is_some_and(|l| l.language() == "de");
    if ch == '«' {
        if is_de && pop_matching_opener('»', stack, unmatched) {
            return;
        }
        stack.push(('«', byte_idx, end));
        return;
    }
    if pop_matching_opener('«', stack, unmatched) {
        return;
    }
    if is_de {
        stack.push(('»', byte_idx, end));
    } else {
        unmatched.push((byte_idx, end, '»'));
    }
}

fn handle_closing_bracket(
    flattened: &FlattenedParagraph,
    close_ch: char,
    byte_idx: usize,
    end: usize,
    stack: &mut Vec<(char, usize, usize)>,
    unmatched: &mut Vec<(usize, usize, char)>,
) {
    let expected_open = match close_ch {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        _ => return,
    };
    if pop_matching_opener(expected_open, stack, unmatched) {
        return;
    }
    if close_ch == ')'
        && stack.is_empty()
        && (is_list_label_before(&flattened.text, byte_idx)
            || is_emoticon_before(&flattened.text, byte_idx))
    {
        return;
    }
    unmatched.push((byte_idx, end, close_ch));
}

fn is_list_label_before(text: &str, close_idx: usize) -> bool {
    let prefix = text[..close_idx].trim_start_matches([' ', '\t']);
    (1..=4).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn is_emoticon_before(text: &str, close_idx: usize) -> bool {
    let before = &text[..close_idx];
    before.ends_with(':')
        || before.ends_with(';')
        || before.ends_with(":-")
        || before.ends_with(";-")
}

const BRAND_MIXED_CASE_ALLOWLIST: &[&str] = &[
    "iOS",
    "iPad",
    "iPadOS",
    "iPhone",
    "iMac",
    "iPod",
    "iTunes",
    "iCloud",
    "iMessage",
    "eBay",
    "eBook",
    "eBooks",
    "ePub",
    "eCommerce",
    "macOS",
    "watchOS",
    "tvOS",
    "visionOS",
    "GitHub",
    "GitLab",
    "LaTeX",
    "BibTeX",
    "XeTeX",
    "LuaTeX",
    "OpenType",
    "TrueType",
    "FreeType",
    "JavaScript",
    "TypeScript",
    "PowerPoint",
    "OneDrive",
    "SharePoint",
    "WordPress",
    "LibreOffice",
    "YouTube",
    "LinkedIn",
    "TikTok",
    "PayPal",
    "PostScript",
    "QuickTime",
    "DirectX",
    "OpenGL",
    "WebGL",
    "DevOps",
    "GraphQL",
    "MySQL",
    "PostgreSQL",
    "SQLite",
    "mRNA",
    "tRNA",
    "cDNA",
    "siRNA",
    "miRNA",
    "pH",
    "dB",
    "dBm",
    "kHz",
    "MHz",
    "GHz",
    "kW",
    "mW",
    "mL",
    "kB",
    "MB",
    "GB",
    "TB",
    "kV",
    "eV",
];

fn mixed_case_suggestions(word: &str, lower: &str) -> Option<Vec<String>> {
    if word.chars().count() < 2 || !word.chars().all(char::is_alphabetic) {
        return None;
    }
    if BRAND_MIXED_CASE_ALLOWLIST.contains(&word) {
        return None;
    }
    if word.chars().all(char::is_lowercase) || word.chars().all(char::is_uppercase) {
        return None;
    }
    if is_title_case(word) || is_plural_acronym(word) || is_camel_or_pascal(word) {
        return None;
    }
    let titled = capitalize_first(lower);
    if is_shift_slip_word(word) {
        Some(vec![titled])
    } else {
        Some(vec![titled, lower.to_owned()])
    }
}

fn is_title_case(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase() && chars.all(char::is_lowercase)
}

fn is_plural_acronym(word: &str) -> bool {
    let stem = word
        .strip_suffix("es")
        .or_else(|| word.strip_suffix('s'))
        .unwrap_or("");
    stem.len() >= 2 && stem.bytes().all(|b| b.is_ascii_uppercase())
}

fn is_camel_or_pascal(word: &str) -> bool {
    let mut chars = word.chars().peekable();
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_lowercase() {
        while chars.next_if(|c| c.is_lowercase()).is_some() {}
    } else if !first.is_uppercase() {
        return false;
    } else {
        let mut lower_count = 0usize;
        while chars.next_if(|c| c.is_lowercase()).is_some() {
            lower_count += 1;
        }
        if lower_count == 0 {
            return false;
        }
    }
    let mut segment_count = 0usize;
    while let Some(ch) = chars.next() {
        if !ch.is_uppercase() {
            return false;
        }
        let mut tail_lower = 0usize;
        while chars.next_if(|c| c.is_lowercase()).is_some() {
            tail_lower += 1;
        }
        if tail_lower == 0 {
            return false;
        }
        segment_count += 1;
    }
    segment_count > 0
}

fn is_shift_slip_word(word: &str) -> bool {
    let leading_upper = word.chars().take_while(|c| c.is_uppercase()).count();
    let trailing_lower = word.chars().skip(leading_upper).all(char::is_lowercase);
    leading_upper >= 2 && trailing_lower
}

fn is_compound_subject_preceded(text: &str, tokens: &[WordToken<'_>], idx: usize) -> bool {
    let Some(prev) = idx.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return false;
    };
    let gap = &text[prev.end..tokens[idx].start];
    is_horizontal_whitespace_only(gap) && matches!(prev.lower.as_str(), "and" | "or" | "nor")
}

fn has_subjunctive_trigger(text: &str, preceding: &[WordToken<'_>], subj_start: usize) -> bool {
    let start_idx = preceding.len().saturating_sub(12);
    let window = &preceding[start_idx..];
    let Some(last) = window.last() else {
        return false;
    };
    if text[last.end..subj_start].contains(['.', '!', '?', ';', ':']) {
        return false;
    }
    for (pos, tok) in window.iter().enumerate().rev() {
        if pos + 1 < window.len() {
            let gap = &text[tok.end..window[pos + 1].start];
            if gap.contains(['.', '!', '?', ';', ':']) {
                break;
            }
        }
        if matches!(
            tok.lower.as_str(),
            "if" | "wish"
                | "wishes"
                | "wished"
                | "wishing"
                | "whether"
                | "suppose"
                | "supposing"
                | "lest"
        ) {
            return true;
        }
        if tok.lower == "though"
            && let Some(before) = pos.checked_sub(1).and_then(|i| window.get(i))
            && matches!(before.lower.as_str(), "as" | "even")
        {
            return true;
        }
        if tok.lower == "that"
            && let Some(before) = pos.checked_sub(1).and_then(|i| window.get(i))
            && before.lower == "would"
        {
            return true;
        }
    }
    false
}

fn match_confused_pair(first: &str, second: &str, third: Option<&WordToken<'_>>) -> Option<String> {
    match (first, second) {
        ("could" | "should" | "would", "of") => {
            if third.is_some_and(|t| t.lower == "course") {
                None
            } else {
                Some(format!("{first} have"))
            }
        }
        ("their", "is" | "are") => Some(format!("there {second}")),
        ("better" | "more" | "less" | "greater", "then") => Some(format!("{first} than")),
        _ => None,
    }
}

fn is_french_space_char(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\u{00A0}' | '\u{202F}' | '\u{2009}')
}

fn check_french_char(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    let text = &flattened.text;
    let end = byte_idx + ch.len_utf8();
    if matches!(ch, ';' | ':' | '!' | '?') {
        let Some(prev) = text[..byte_idx].chars().next_back() else {
            return;
        };
        if is_french_space_char(prev)
            || matches!(prev, '!' | '?' | ':' | ';' | '(' | '[' | '{' | '«')
        {
            return;
        }
        if ch == ':'
            && prev.is_ascii_digit()
            && text[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        {
            return;
        }
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: byte_idx..end,
                category: ProofCategory::Grammar,
                severity: ProofSeverity::Warning,
                code: rule_id,
                message: format!("French typography requires a space before '{ch}'"),
                suggestions: vec![format!("\u{00A0}{ch}"), format!(" {ch}")],
            },
        );
    } else if ch == '«'
        && let Some(next) = text[end..].chars().next()
        && !is_french_space_char(next)
        && next != '»'
    {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: byte_idx..end,
                category: ProofCategory::Grammar,
                severity: ProofSeverity::Warning,
                code: rule_id,
                message: "French guillemets require an inner space after '«'".to_owned(),
                suggestions: vec!["«\u{00A0}".to_owned(), "« ".to_owned()],
            },
        );
    } else if ch == '»'
        && let Some(prev) = text[..byte_idx].chars().next_back()
        && !is_french_space_char(prev)
        && prev != '«'
    {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: byte_idx..end,
                category: ProofCategory::Grammar,
                severity: ProofSeverity::Warning,
                code: rule_id,
                message: "French guillemets require an inner space before '»'".to_owned(),
                suggestions: vec!["\u{00A0}»".to_owned(), " »".to_owned()],
            },
        );
    }
}

fn check_german_char(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    if !matches!(ch, ',' | '.') {
        return;
    }
    let text = &flattened.text;
    if ch == '.' && (text[..byte_idx].ends_with('.') || text[byte_idx + 1..].starts_with('.')) {
        return;
    }
    let Some(space_start) = horizontal_space_run_start(text, byte_idx) else {
        return;
    };
    if space_start == 0 {
        return;
    }
    let end = byte_idx + 1;
    let punct = ch.to_string();
    push_span(
        flattened,
        out,
        ProofSpanRequest {
            paragraph_id,
            byte_range: space_start..end,
            category: ProofCategory::Grammar,
            severity: ProofSeverity::Warning,
            code: rule_id,
            message: format!("German punctuation prohibits space before '{ch}'"),
            suggestions: vec![punct],
        },
    );
}

#[derive(Default)]
struct SpanishQuoteState {
    open_iq: Option<Range<usize>>,
    open_ex: Option<Range<usize>>,
}

fn check_spanish_char(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    range: Range<usize>,
    ch: char,
    state: &mut SpanishQuoteState,
    out: &mut Vec<ProofSpan>,
) {
    match ch {
        '¿' => {
            if let Some(prev) = state.open_iq.replace(range) {
                push_span(
                    flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: prev,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: rule_id,
                        message: "Unclosed Spanish opening '¿'".to_owned(),
                        suggestions: Vec::new(),
                    },
                );
            }
        }
        '?' => {
            state.open_iq = None;
        }
        '¡' => {
            if let Some(prev) = state.open_ex.replace(range) {
                push_span(
                    flattened,
                    out,
                    ProofSpanRequest {
                        paragraph_id,
                        byte_range: prev,
                        category: ProofCategory::Grammar,
                        severity: ProofSeverity::Warning,
                        code: rule_id,
                        message: "Unclosed Spanish opening '¡'".to_owned(),
                        suggestions: Vec::new(),
                    },
                );
            }
        }
        '!' => {
            state.open_ex = None;
        }
        _ => {}
    }
}

fn horizontal_space_run_start(text: &str, byte_idx: usize) -> Option<usize> {
    let mut start = byte_idx;
    while let Some(prev) = text[..start].chars().next_back() {
        if is_french_space_char(prev) {
            start -= prev.len_utf8();
        } else {
            break;
        }
    }
    (start < byte_idx).then_some(start)
}

fn check_space_before_punctuation(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    let text = &flattened.text;
    let Some(space_start) = horizontal_space_run_start(text, byte_idx) else {
        return;
    };
    if space_start == 0 {
        return;
    }
    if matches!(ch, ';' | ':' | '!' | '?')
        && flattened
            .language_at_byte(byte_idx)
            .is_some_and(|tag| tag.language() == "fr")
    {
        return;
    }
    if ch == '.' && is_dot_spacing_exception(text, byte_idx) {
        return;
    }
    if ch == ':'
        && text[byte_idx + 1..]
            .chars()
            .next()
            .is_some_and(|next| matches!(next, ')' | '(' | '-'))
    {
        return;
    }

    push_span(
        flattened,
        out,
        ProofSpanRequest {
            paragraph_id,
            byte_range: space_start..byte_idx + 1,
            category: ProofCategory::Style,
            severity: ProofSeverity::Suggestion,
            code: rule_id,
            message: format!("Remove extra space before '{ch}'"),
            suggestions: vec![ch.to_string()],
        },
    );
}

fn is_dot_spacing_exception(text: &str, dot_idx: usize) -> bool {
    if text[..dot_idx].ends_with('.') || text[dot_idx + 1..].starts_with('.') {
        return true;
    }
    if text[..dot_idx].ends_with(". ") || text[dot_idx + 1..].starts_with(" .") {
        return true;
    }
    let after = &text[dot_idx + 1..];
    let Some(next) = after.chars().next() else {
        return false;
    };
    if next.is_ascii_digit() {
        return true;
    }
    if next.is_ascii_lowercase() {
        let ext_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        return (1..=10).contains(&ext_len);
    }
    false
}

fn check_missing_space_after_comma_semi(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    byte_idx: usize,
    ch: char,
    out: &mut Vec<ProofSpan>,
) {
    let text = &flattened.text;
    let end = byte_idx + 1;
    let Some(next) = text[end..].chars().next() else {
        return;
    };
    if !next.is_alphabetic() {
        return;
    }
    if ch == ';' && is_xml_entity_before(&text[..byte_idx]) {
        return;
    }
    push_span(
        flattened,
        out,
        ProofSpanRequest {
            paragraph_id,
            byte_range: byte_idx..end,
            category: ProofCategory::Style,
            severity: ProofSeverity::Suggestion,
            code: rule_id,
            message: format!("Add space after '{ch}'"),
            suggestions: vec![format!("{ch} ")],
        },
    );
}

fn is_xml_entity_before(before: &str) -> bool {
    let Some(amp) = before.rfind('&') else {
        return false;
    };
    let entity = &before[amp + 1..];
    (2..=8).contains(&entity.len()) && entity.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn is_relative_path_dotdot(text: &str, start: usize, end: usize) -> bool {
    text[end..].starts_with('/')
        || text[end..].starts_with('\\')
        || text[..start].ends_with('/')
        || text[..start].ends_with('\\')
}

fn is_capitalized_proper_noun(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase() && chars.any(char::is_lowercase)
}

fn is_past_participle_token(lower: &str) -> bool {
    if matches!(
        lower,
        "written"
            | "built"
            | "sent"
            | "made"
            | "done"
            | "broken"
            | "chosen"
            | "driven"
            | "forgotten"
            | "forgiven"
            | "frozen"
            | "given"
            | "grown"
            | "hidden"
            | "known"
            | "paid"
            | "proven"
            | "shown"
            | "sold"
            | "spoken"
            | "stolen"
            | "taken"
            | "taught"
            | "thrown"
            | "told"
            | "understood"
            | "worn"
            | "won"
            | "caught"
            | "found"
            | "held"
            | "kept"
            | "led"
            | "left"
            | "lost"
            | "seen"
            | "spent"
            | "struck"
            | "torn"
            | "woken"
    ) {
        return true;
    }
    if lower.len() < 4 || !lower.ends_with("ed") || !lower.chars().all(char::is_alphabetic) {
        return false;
    }
    if matches!(
        lower,
        "red"
            | "bed"
            | "shed"
            | "sled"
            | "hundred"
            | "kindred"
            | "hatred"
            | "biped"
            | "quadruped"
            | "sacred"
            | "wicked"
            | "naked"
            | "crooked"
            | "jagged"
            | "ragged"
            | "rugged"
            | "wretched"
    ) {
        return false;
    }
    if lower.ends_with("eed")
        && !matches!(
            lower,
            "freed" | "agreed" | "disagreed" | "decreed" | "guaranteed" | "refereed"
        )
    {
        return false;
    }
    true
}

fn match_wordy_phrase<'a>(text: &str, window: &[WordToken<'_>]) -> Option<(usize, &'a str)> {
    for &(phrase, replacement) in WORDY_PHRASES {
        if window.len() < phrase.len() {
            continue;
        }
        let slice = &window[..phrase.len()];
        let all_match = slice
            .iter()
            .zip(phrase)
            .all(|(tok, expected)| !tok.skip && tok.lower == *expected);
        if !all_match {
            continue;
        }
        let contiguous = slice
            .windows(2)
            .all(|pair| is_horizontal_whitespace_only(&text[pair[0].end..pair[1].start]));
        if contiguous {
            return Some((phrase.len(), replacement));
        }
    }
    None
}

fn check_double_hyphen(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    excluded: &[Range<usize>],
    start: usize,
    out: &mut Vec<ProofSpan>,
) -> usize {
    let bytes = flattened.text.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end] == b'-' {
        end += 1;
    }
    if end - start != 2
        || is_excluded(start..end, excluded)
        || flattened.overlaps_no_proof(start..end)
    {
        return end;
    }
    if is_dash_between_words(&flattened.text, start, end) {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: start..end,
                category: ProofCategory::Style,
                severity: ProofSeverity::Suggestion,
                code: rule_id,
                message: "Consider replacing \"--\" with an em dash \"—\"".to_owned(),
                suggestions: vec!["—".to_owned()],
            },
        );
    }
    end
}

fn is_dash_between_words(text: &str, start: usize, end: usize) -> bool {
    let left_char = text[..start].chars().next_back();
    let right_char = text[end..].chars().next();
    let (Some(left), Some(right)) = (left_char, right_char) else {
        return false;
    };
    if is_dash_word_edge(left) && is_dash_word_edge(right) {
        return true;
    }
    if is_french_space_char(left) && is_french_space_char(right) {
        let left_word = text[..start]
            .trim_end_matches(is_french_space_char)
            .chars()
            .next_back();
        let right_word = text[end..]
            .trim_start_matches(is_french_space_char)
            .chars()
            .next();
        return left_word.is_some_and(is_dash_word_edge)
            && right_word.is_some_and(is_dash_word_edge);
    }
    false
}

fn is_dash_word_edge(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '"' | '\'' | '”' | '’' | ')' | '“' | '‘' | '(')
}

fn check_ascii_ellipsis(
    rule_id: &str,
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    excluded: &[Range<usize>],
    start: usize,
    out: &mut Vec<ProofSpan>,
) -> usize {
    let bytes = flattened.text.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end] == b'.' {
        end += 1;
    }
    if end - start == 3
        && !is_excluded(start..end, excluded)
        && !flattened.overlaps_no_proof(start..end)
    {
        push_span(
            flattened,
            out,
            ProofSpanRequest {
                paragraph_id,
                byte_range: start..end,
                category: ProofCategory::Style,
                severity: ProofSeverity::Suggestion,
                code: rule_id,
                message: "Consider replacing \"...\" with ellipsis \"…\"".to_owned(),
                suggestions: vec!["…".to_owned()],
            },
        );
    }
    end
}

#[cfg(test)]
mod tests {
    use rocx_contracts::NodeId;

    use super::{
        ArticleAnRule, ConfusedWordsRule, MixedCaseWordRule, MultilingualPunctuationRule,
        PassiveVoiceRule, PunctuationSpacingRule, RepeatedPunctuationRule,
        SentenceCapitalizationRule, SubjectVerbCommonRule, TypographyQuotesDashesRule,
        UnpairedBracketsRule, WordinessRule, builtin_rule_metadata,
    };
    use crate::language::ProofRunInput;
    use crate::limits::MAX_SPANS_PER_PARAGRAPH;
    use crate::rules::{ProofCategory, ProofRule, ProofSeverity};

    fn check_single(rule: &dyn ProofRule, lang: &str, text: &str) -> Vec<crate::ProofSpan> {
        let mut spans = Vec::new();
        rule.check_paragraph(
            NodeId(1),
            &[ProofRunInput {
                text,
                lang: Some(lang),
                no_proof: false,
            }],
            &mut spans,
        );
        spans
    }

    #[test]
    fn metadata_covers_all_fourteen_rules_and_serializes_cleanly() {
        fn assert_serialize<T: serde::Serialize>(_: &T) {}

        let meta = builtin_rule_metadata();
        assert_serialize(&meta);
        assert_eq!(meta.len(), 14);
        assert_eq!(
            meta.iter()
                .filter(|m| m.category == ProofCategory::Grammar)
                .count(),
            8
        );
        assert_eq!(
            meta.iter()
                .filter(|m| m.category == ProofCategory::Style)
                .count(),
            6
        );
        for item in meta {
            assert!(!item.id.is_empty());
            assert!(item.title_key.starts_with("proofing.rules."));
            assert!(item.description_key.starts_with("proofing.rules."));
            if item.category == ProofCategory::Grammar {
                assert_eq!(item.default_severity, ProofSeverity::Warning);
            } else {
                assert_eq!(item.default_severity, ProofSeverity::Suggestion);
            }
        }
    }

    #[test]
    fn article_an_rule_handles_phonetic_exceptions_and_labels() {
        let rule = ArticleAnRule;
        assert_eq!(rule.category(), ProofCategory::Grammar);

        let a_apple = check_single(&rule, "en-US", "a apple");
        assert_eq!(a_apple.len(), 1);
        assert_eq!(a_apple[0].suggestions, vec!["an".to_owned()]);

        let an_book = check_single(&rule, "en-US", "An book");
        assert_eq!(an_book.len(), 1);
        assert_eq!(an_book[0].suggestions, vec!["A".to_owned()]);

        let init_bad = check_single(&rule, "en-US", "a MRI and a HTML and a SQL and an URL");
        assert_eq!(init_bad.len(), 4);

        let valid = check_single(
            &rule,
            "en-US",
            "An hour, an honest heir, an honor, an herb, a university, a uniform, a unique unit, a user, a European, a one-time pass, an MRI, an HTML, an SQL, a URL, Option A allows, Use a or an.",
        );
        assert!(valid.is_empty(), "unexpected false positives: {valid:?}");

        // Non-English text must not trigger English article checks.
        assert!(check_single(&rule, "es-ES", "a otro lugar").is_empty());

        // Alphanumeric initialisms route through initialism phonetics.
        assert!(
            check_single(
                &rule,
                "en-US",
                "an MP3 and an HTML5 and an F1 and an S3 and a U2 and a USB3"
            )
            .is_empty()
        );
        let alnum_bad = check_single(
            &rule,
            "en-US",
            "a MP3 and a HTML5 and a F1 and a S3 and an U2",
        );
        assert_eq!(alnum_bad.len(), 5);
    }

    #[test]
    fn sentence_capitalization_and_unpaired_brackets_edge_cases() {
        let cap = SentenceCapitalizationRule;
        let bad = check_single(&cap, "en-US", "Hello. world! next? last.");
        assert_eq!(bad.len(), 3);
        assert_eq!(bad[0].suggestions, vec!["World".to_owned()]);
        assert_eq!(bad[1].suggestions, vec!["Next".to_owned()]);
        assert_eq!(bad[2].suggestions, vec!["Last".to_owned()]);

        let valid_cap = check_single(
            &cap,
            "en-US",
            "1. item. Dr. smith went to e.g. next\u{00A0}e.g. again i.e. etc. vs. Mr. Mrs. Ms. Prof. Fig. No. 3.14 and... next https://a.b/c.d Hello. iOS works.",
        );
        assert!(valid_cap.is_empty(), "unexpected cap spans: {valid_cap:?}");

        // Surrogate-pair emoji before lowercase sentence start calculates exact UTF-16 offsets.
        let emoji_cap = check_single(&cap, "en-US", "😀 Hi. there");
        assert_eq!(emoji_cap.len(), 1);
        assert_eq!(emoji_cap[0].utf16_start, 7);
        assert_eq!(emoji_cap[0].utf16_end, 12);

        let br = UnpairedBracketsRule;
        assert_eq!(check_single(&br, "en-US", "Hello (world").len(), 1);
        assert_eq!(check_single(&br, "en-US", "Hello world]").len(), 1);
        assert_eq!(check_single(&br, "en-US", "Say \"hello").len(), 1);
        assert_eq!(check_single(&br, "en-US", "([foo)").len(), 1);
        let valid_br = check_single(
            &br,
            "en-US",
            "1) First [0, 1) screen 12\" don't \"ok\" {a} «b» :) (ok)",
        );
        assert!(
            valid_br.is_empty(),
            "unexpected bracket spans: {valid_br:?}"
        );
        assert!(check_single(&br, "de-DE", "»Hallo«").is_empty());
        assert_eq!(check_single(&br, "de-DE", "»Hallo").len(), 1);

        // Parenthesized URLs must not emit false positives for balanced internal parentheses.
        assert!(
            check_single(
                &br,
                "en-US",
                "See https://en.wikipedia.org/wiki/Rust_(programming_language) and (https://en.wikipedia.org/wiki/Rust_(programming_language))."
            )
            .is_empty()
        );
        // Unbalanced external '(' around a plain URL must still be caught when ')' is missing.
        assert_eq!(
            check_single(&br, "en-US", "(see https://example.com").len(),
            1
        );
        // Nested unmatched delimiters inside German »...« guillemets must still be flagged.
        let de_nested = check_single(&br, "de-DE", "»Hallo (Welt«");
        assert_eq!(de_nested.len(), 1);
        assert_eq!(de_nested[0].utf16_start, 7);
        assert_eq!(de_nested[0].utf16_end, 8);
        let de_nested_quote = check_single(&br, "de-DE", "»Hallo \"Welt«");
        assert_eq!(de_nested_quote.len(), 1);
        assert_eq!(de_nested_quote[0].utf16_start, 7);
        assert_eq!(de_nested_quote[0].utf16_end, 8);
        assert!(check_single(&br, "de-DE", "»Hallo (Welt)«").is_empty());
    }

    #[test]
    fn mixed_case_subject_verb_and_confused_words_edge_cases() {
        let mc = MixedCaseWordRule;
        let mc_bad = check_single(&mc, "en-US", "tHE THe hELLO");
        assert_eq!(mc_bad.len(), 3);
        let mc_ok = check_single(
            &mc,
            "en-US",
            "iOS eBay macOS GitHub LaTeX OpenType NASA URLs APIs McDonald",
        );
        assert!(mc_ok.is_empty(), "unexpected mixed case spans: {mc_ok:?}");

        let sv = SubjectVerbCommonRule;
        let sv_bad = check_single(
            &sv,
            "en-US",
            "They was here. We was late. You was right. He were cold. She were sad. It were odd.",
        );
        assert_eq!(sv_bad.len(), 6);
        let sv_ok = check_single(
            &sv,
            "en-US",
            "If he were king. I wish she were here. As though it were true. John and he were late.",
        );
        assert!(sv_ok.is_empty(), "unexpected subject-verb spans: {sv_ok:?}");

        // Sentence boundary right before subject must reset prior-sentence subjunctive triggers.
        let sv_boundary = check_single(&sv, "en-US", "If it rains. He were wrong.");
        assert_eq!(sv_boundary.len(), 1);
        assert_eq!(sv_boundary[0].suggestions, vec!["He was".to_owned()]);

        let cw = ConfusedWordsRule;
        let cw_bad = check_single(
            &cw,
            "en-US",
            "Alot could of should of would of their is their are better then more then less then greater then.",
        );
        assert_eq!(cw_bad.len(), 10);
        assert!(check_single(&cw, "en-US", "He would of course agree.").is_empty());
    }

    #[test]
    fn multilingual_punctuation_and_style_rules_edge_cases() {
        let ml = MultilingualPunctuationRule;
        assert_eq!(check_single(&ml, "fr-FR", "Bonjour! «monde»").len(), 3);
        assert!(check_single(&ml, "fr-FR", "Bonjour ; monde ! « monde » 12:30.").is_empty());
        assert_eq!(check_single(&ml, "es-ES", "¿Hola ¡Mundo").len(), 2);
        assert!(check_single(&ml, "es-ES", "¡Hola! ¿Qué tal?").is_empty());
        assert_eq!(check_single(&ml, "de-DE", "Hallo , Welt .").len(), 2);
        assert!(check_single(&ml, "de-DE", "Hallo, Welt ...").is_empty());

        let ps = PunctuationSpacingRule;
        assert_eq!(check_single(&ps, "en-US", "Hello ; world,next").len(), 2);
        assert!(
            check_single(
                &ps,
                "en-US",
                "Value is .5 in .docx file, 1,000 items, https://a.b/c,d and... :)"
            )
            .is_empty()
        );
        assert!(check_single(&ps, "fr-FR", "Bonjour ; monde : oui ! non ?").is_empty());

        let rp = RepeatedPunctuationRule;
        assert_eq!(check_single(&rp, "en-US", "a,, b.. c?? d!! e;;").len(), 5);
        assert!(check_single(&rp, "en-US", "Wait... ../src").is_empty());

        let pv = PassiveVoiceRule;
        assert_eq!(
            check_single(
                &pv,
                "en-US",
                "It is built, was written, were sent, are made, been done."
            )
            .len(),
            5
        );
        assert!(
            check_single(
                &pv,
                "en-US",
                "Apples are red. They are United fans. We are in need."
            )
            .is_empty()
        );

        let wd = WordinessRule;
        let wd_spans = check_single(
            &wd,
            "en-US",
            "In order to win, due to the fact that at this point in time for the purpose of in the event that.",
        );
        assert_eq!(wd_spans.len(), 5);
        assert_eq!(wd_spans[0].suggestions, vec!["To".to_owned()]);

        let td = TypographyQuotesDashesRule;
        let td_spans = check_single(&td, "en-US", "word--word and word -- word...");
        assert_eq!(td_spans.len(), 3);
        assert!(check_single(&td, "en-US", "use --flag ----").is_empty());

        // Span cap respected even when input exceeds MAX_SPANS_PER_PARAGRAPH.
        let overflow_text = "a,, ".repeat(MAX_SPANS_PER_PARAGRAPH + 50);
        let capped = check_single(&rp, "en-US", &overflow_text);
        assert_eq!(capped.len(), MAX_SPANS_PER_PARAGRAPH);
    }
}
