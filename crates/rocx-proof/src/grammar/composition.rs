use super::{
    FlattenedParagraph, MAX_SPANS_PER_PARAGRAPH, NodeId, ParagraphRuleContext, ProofCategory,
    ProofRule, ProofRunInput, ProofSeverity, ProofSpan, ProofSpanRequest, check_ascii_ellipsis,
    check_double_hyphen, is_capitalized_proper_noun, is_english_at, is_horizontal_whitespace_only,
    is_past_participle_token, match_leading_case, match_wordy_phrase, push_span,
};

/// Built-in style rule flagging simple English `be`-auxiliary + past-participle passive voice.
#[derive(Debug, Clone, Copy, Default)]
pub struct PassiveVoiceRule;

impl PassiveVoiceRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let tokens = ctx.tokens();

        for pair in tokens.windows(2) {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let aux = &pair[0];
            let part = &pair[1];
            if aux.skip || part.skip || !is_english_at(flattened, aux.start) {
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
                flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in style rule flagging curated redundant English phrases with concise replacements.
#[derive(Debug, Clone, Copy, Default)]
pub struct WordinessRule;

pub(super) const WORDY_PHRASES: &[(&[&str], &str)] = &[
    (&["due", "to", "the", "fact", "that"], "because"),
    (&["at", "this", "point", "in", "time"], "now"),
    (&["for", "the", "purpose", "of"], "for"),
    (&["in", "the", "event", "that"], "if"),
    (&["in", "order", "to"], "to"),
];

impl WordinessRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let tokens = ctx.tokens();
        let mut idx = 0usize;

        while idx < tokens.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
            if tokens[idx].skip || !is_english_at(flattened, tokens[idx].start) {
                idx += 1;
                continue;
            }
            if let Some((len, replacement)) = match_wordy_phrase(&flattened.text, &tokens[idx..]) {
                let first = &tokens[idx];
                let last = &tokens[idx + len - 1];
                let suggestion = match_leading_case(first.text, replacement);
                push_span(
                    flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in style rule suggesting typographic em-dashes (`—`) and ellipses (`…`).
#[derive(Debug, Clone, Copy, Default)]
pub struct TypographyQuotesDashesRule;

impl TypographyQuotesDashesRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let excluded = ctx.excluded();
        let bytes = flattened.text.as_bytes();
        let mut idx = 0usize;

        while idx < bytes.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
            if bytes[idx] == b'-' {
                idx = check_double_hyphen(self.id(), paragraph_id, flattened, excluded, idx, out);
            } else if bytes[idx] == b'.' {
                idx = check_ascii_ellipsis(self.id(), paragraph_id, flattened, excluded, idx, out);
            } else {
                idx += 1;
            }
        }
    }
}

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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}
