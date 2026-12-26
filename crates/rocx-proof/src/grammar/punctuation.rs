use super::{
    FlattenedParagraph, MAX_SPANS_PER_PARAGRAPH, NodeId, ParagraphRuleContext, ProofCategory,
    ProofRule, ProofRunInput, ProofSeverity, ProofSpan, ProofSpanRequest, SpanishQuoteState,
    check_french_char, check_german_char, check_missing_space_after_comma_semi,
    check_space_before_punctuation, check_spanish_char, is_excluded, is_relative_path_dotdot,
    push_span,
};

/// Built-in grammar rule checking locale-specific punctuation for French, Spanish, and German.
#[derive(Debug, Clone, Copy, Default)]
pub struct MultilingualPunctuationRule;

impl MultilingualPunctuationRule {
    pub(crate) fn check_with_ctx(
        &self,
        paragraph_id: NodeId,
        ctx: &mut ParagraphRuleContext<'_>,
        out: &mut Vec<ProofSpan>,
    ) {
        let flattened = ctx.flattened;
        let excluded = ctx.excluded();
        let mut spanish = SpanishQuoteState::default();

        for (byte_idx, ch) in flattened.text.char_indices() {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            let end = byte_idx + ch.len_utf8();
            if is_excluded(byte_idx..end, excluded) || flattened.overlaps_no_proof(byte_idx..end) {
                continue;
            }

            let Some(lang) = flattened.language_at_byte(byte_idx) else {
                continue;
            };
            match lang.language() {
                "fr" => check_french_char(self.id(), paragraph_id, flattened, byte_idx, ch, out),
                "de" => check_german_char(self.id(), paragraph_id, flattened, byte_idx, ch, out),
                "es" => check_spanish_char(
                    self.id(),
                    paragraph_id,
                    flattened,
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
                flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in style rule checking extraneous space before punctuation and missing space after `,`/`;`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PunctuationSpacingRule;

impl PunctuationSpacingRule {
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
            if !matches!(ch, ',' | '.' | ';' | ':' | '!' | '?') {
                continue;
            }
            let end = byte_idx + 1;
            if is_excluded(byte_idx..end, excluded) || flattened.overlaps_no_proof(byte_idx..end) {
                continue;
            }

            check_space_before_punctuation(self.id(), paragraph_id, flattened, byte_idx, ch, out);
            if matches!(ch, ',' | ';') && out.len() < MAX_SPANS_PER_PARAGRAPH {
                check_missing_space_after_comma_semi(
                    self.id(),
                    paragraph_id,
                    flattened,
                    byte_idx,
                    ch,
                    out,
                );
            }
        }
    }
}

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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}

/// Built-in style rule flagging accidental repeated punctuation (`,,`, `..`, `??`, `!!`, `;;`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RepeatedPunctuationRule;

impl RepeatedPunctuationRule {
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
                || is_excluded(start..idx, excluded)
                || flattened.overlaps_no_proof(start..idx)
            {
                continue;
            }
            let single = char::from(b).to_string();
            push_span(
                flattened,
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
        let mut ctx = ParagraphRuleContext::new(&flattened);
        self.check_with_ctx(paragraph_id, &mut ctx, out);
    }
}
