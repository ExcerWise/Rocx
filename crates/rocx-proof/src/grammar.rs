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

mod abbreviation_dot;
pub use self::abbreviation_dot::builtin_rule_metadata;
use self::abbreviation_dot::{
    capitalize_first, collect_word_tokens, expected_article_for_word, find_math_interval_end,
    handle_ascii_quote, handle_closing_bracket, handle_guillemet, is_english_at,
    is_lowercase_sentence_candidate, is_mid_sentence_label, is_non_article_follower,
    match_leading_case, next_sentence_word, push_span, should_skip_sentence_dot,
};
pub(crate) use self::abbreviation_dot::{collect_excluded_ranges, is_excluded};

mod past_participle_token;
use self::past_participle_token::{
    check_ascii_ellipsis, check_double_hyphen, check_french_char, check_german_char,
    check_missing_space_after_comma_semi, check_space_before_punctuation, check_spanish_char,
    has_subjunctive_trigger, is_capitalized_proper_noun, is_compound_subject_preceded,
    is_past_participle_token, is_relative_path_dotdot, match_confused_pair, match_wordy_phrase,
    mixed_case_suggestions,
};

/// Lazily computed per-paragraph context shared across all built-in grammar and style rules.
pub(crate) struct ParagraphRuleContext<'a> {
    pub(crate) flattened: &'a FlattenedParagraph,
    excluded: Option<Vec<Range<usize>>>,
    tokens: Option<Vec<WordToken<'a>>>,
}

impl<'a> ParagraphRuleContext<'a> {
    pub(crate) const fn new(flattened: &'a FlattenedParagraph) -> Self {
        Self {
            flattened,
            excluded: None,
            tokens: None,
        }
    }

    fn excluded(&mut self) -> &[Range<usize>] {
        self.excluded
            .get_or_insert_with(|| collect_excluded_ranges(&self.flattened.text))
    }

    fn tokens(&mut self) -> &[WordToken<'a>] {
        if self.tokens.is_none() {
            let excluded = self
                .excluded
                .get_or_insert_with(|| collect_excluded_ranges(&self.flattened.text));
            self.tokens = Some(collect_word_tokens(self.flattened, excluded));
        }
        self.tokens.as_deref().unwrap_or(&[])
    }
}

/// Built-in grammar rule flagging English `"a"` / `"an"` article mismatches.
#[derive(Debug, Clone, Copy, Default)]
pub struct ArticleAnRule;

impl ArticleAnRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let tokens = ctx.tokens();

        for (idx, pair) in tokens.windows(2).enumerate() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let article = &pair[0];
            let next = &pair[1];
            if article.skip || next.skip || !is_english_at(flattened, article.start) {
                continue;
            }
            if !is_horizontal_whitespace_only(&flattened.text[article.end..next.start]) {
                continue;
            }
            if !matches!(article.text, "a" | "A" | "an" | "An") {
                continue;
            }
            if article.text == "A" && is_mid_sentence_label(&flattened.text, tokens, idx) {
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
                flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in grammar rule flagging lowercase sentence starts after terminal punctuation.
#[derive(Debug, Clone, Copy, Default)]
pub struct SentenceCapitalizationRule;

impl SentenceCapitalizationRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let excluded = ctx.excluded();
        let text = &flattened.text;

        for (byte_idx, ch) in text.char_indices() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !matches!(ch, '.' | '!' | '?') {
                continue;
            }
            if is_excluded(byte_idx..byte_idx + 1, excluded)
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
            if is_excluded(word_start..word_end, excluded)
                || flattened.overlaps_no_proof(word_start..word_end)
            {
                continue;
            }
            if is_lowercase_sentence_candidate(word) {
                let capitalized = capitalize_first(word);
                push_span(
                    flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in grammar rule flagging unmatched brackets, guillemets, and ASCII double quotes.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnpairedBracketsRule;

impl UnpairedBracketsRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let excluded = ctx.excluded();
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
            if is_excluded(byte_idx..end, excluded) || flattened.overlaps_no_proof(byte_idx..end) {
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
                handle_guillemet(flattened, ch, byte_idx, end, &mut stack, &mut unmatched);
                continue;
            }
            if matches!(ch, ')' | ']' | '}') {
                handle_closing_bracket(flattened, ch, byte_idx, end, &mut stack, &mut unmatched);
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
                flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in grammar rule flagging accidental Caps-Lock or Shift-slip mixed-case typos.
#[derive(Debug, Clone, Copy, Default)]
pub struct MixedCaseWordRule;

impl MixedCaseWordRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let tokens = ctx.tokens();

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
                flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in grammar rule flagging clear English pronoun/auxiliary agreement errors.
#[derive(Debug, Clone, Copy, Default)]
pub struct SubjectVerbCommonRule;

impl SubjectVerbCommonRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let tokens = ctx.tokens();

        for (idx, pair) in tokens.windows(2).enumerate() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let subj = &pair[0];
            let verb = &pair[1];
            if subj.skip || verb.skip || !is_english_at(flattened, subj.start) {
                continue;
            }
            if !is_horizontal_whitespace_only(&flattened.text[subj.end..verb.start]) {
                continue;
            }

            let replacement_verb = match (subj.lower.as_str(), verb.lower.as_str()) {
                ("they" | "we" | "you", "was") => Some("were"),
                ("he" | "she" | "it", "were")
                    if !is_compound_subject_preceded(&flattened.text, tokens, idx)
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
                    flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in grammar rule flagging high-confidence English confused words and phrases.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConfusedWordsRule;

impl ConfusedWordsRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let tokens = ctx.tokens();

        for (idx, tok) in tokens.iter().enumerate() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if tok.skip || !is_english_at(flattened, tok.start) {
                continue;
            }
            if tok.lower == "alot" {
                let suggestion = match_leading_case(tok.text, "a lot");
                push_span(
                    flattened,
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
                    flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

mod punctuation;
pub use self::punctuation::{
    MultilingualPunctuationRule, PunctuationSpacingRule, RepeatedPunctuationRule,
};

mod composition;
use self::composition::WORDY_PHRASES;
pub use self::composition::{PassiveVoiceRule, TypographyQuotesDashesRule, WordinessRule};

struct ProofSpanRequest<'a> {
    paragraph_id: NodeId,
    byte_range: Range<usize>,
    category: ProofCategory,
    severity: ProofSeverity,
    code: &'a str,
    message: String,
    suggestions: Vec<String>,
}

struct WordToken<'a> {
    text: &'a str,
    lower: String,
    start: usize,
    end: usize,
    skip: bool,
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

#[derive(Default)]
struct SpanishQuoteState {
    open_iq: Option<Range<usize>>,
    open_ex: Option<Range<usize>>,
}

#[cfg(test)]
mod tests;
