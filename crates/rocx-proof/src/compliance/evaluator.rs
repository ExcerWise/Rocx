use std::collections::BTreeSet;
use std::ops::Range;

use regex::Regex;
use rocx_contracts::{ComplianceConfig, ComplianceFixAction, NodeId};
use unicode_segmentation::UnicodeSegmentation;

use crate::compliance::format_matchers::{RunFormatSpec, eval_run_format_live};
use crate::compliance::schema::{
    CompiledCompliancePack, ComplianceMatcher, ComplianceRuleDef, ComplianceScript,
    NumberUnitPosition, ScriptPunctuationReplacement,
};
use crate::compliance::text_matchers::{
    MetricsBounds, WhitespaceOptions, eval_exact_casing_list, eval_paired_delimiter,
    eval_paragraph_metrics, eval_pattern, eval_terminology, eval_whitespace,
};
use crate::grammar::{collect_excluded_ranges, is_excluded};
use crate::hunspell::is_hex_id;
use crate::language::RunFormatSnapshot;
use crate::limits::{
    MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH, MAX_SPANS_PER_PARAGRAPH, MAX_SUGGESTIONS_PER_WORD,
};
use crate::rules::{
    ComplianceSpanMeta, FlattenedParagraph, ProofCategory, ProofSeverity, ProofSpan, is_word_token,
};

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;
const HASH_CONTEXT_CHARS: usize = 16;

/// Computes a deterministic 64-bit occurrence hash anchored to surrounding text context
/// so unrelated edits elsewhere in the document keep `"Don't check this"` ignores intact.
#[must_use]
pub fn compute_occurrence_hash(
    rule_id: &str,
    matched_text: &str,
    context_before: &str,
    context_after: &str,
) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    hash = fnv1a_feed(hash, rule_id.as_bytes());
    hash = fnv1a_feed(hash, &[0x1f]);
    hash = fnv1a_feed(hash, matched_text.as_bytes());
    hash = fnv1a_feed(hash, &[0x1e]);
    let before_tail = tail_chars(context_before, HASH_CONTEXT_CHARS);
    hash = fnv1a_feed(hash, before_tail.as_bytes());
    hash = fnv1a_feed(hash, &[0x1d]);
    let after_head = head_chars(context_after, HASH_CONTEXT_CHARS);
    fnv1a_feed(hash, after_head.as_bytes())
}

fn fnv1a_feed(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn tail_chars(text: &str, max_chars: usize) -> &str {
    let mut count = 0usize;
    for (idx, _) in text.char_indices().rev() {
        count = count.saturating_add(1);
        if count >= max_chars {
            return &text[idx..];
        }
    }
    text
}

fn head_chars(text: &str, max_chars: usize) -> &str {
    for (count, (idx, _)) in text.char_indices().enumerate() {
        if count >= max_chars {
            return &text[..idx];
        }
    }
    text
}

pub(crate) struct ComplianceEvalContext<'a> {
    pub(crate) paragraph_id: NodeId,
    pub(crate) flattened: &'a FlattenedParagraph,
    pub(crate) run_formats: &'a [Option<RunFormatSnapshot<'a>>],
    pub(crate) excluded: &'a [Range<usize>],
    pub(crate) pack_id: &'a str,
    pub(crate) pack_language: &'a str,
    pub(crate) config: &'a ComplianceConfig,
    pub(crate) ignored_occurrences: &'a BTreeSet<(NodeId, String, u64)>,
    pub(crate) locked_managed: bool,
}

/// Returns `true` when `rule` is safe and meaningful to run in the live per-paragraph path.
#[must_use]
pub(crate) fn is_rule_live_eligible(rule: &ComplianceRuleDef) -> bool {
    if let Some(ref sc) = rule.scope {
        let has_doc_scope = !sc.zones.is_empty()
            || !sc.exclude_zones.is_empty()
            || !sc.stories.is_empty()
            || !sc.style_ids.is_empty()
            || !sc.outline_levels.is_empty()
            || sc.min_lines.is_some()
            || sc.max_lines.is_some()
            || sc.min_words.is_some();
        if has_doc_scope {
            return false;
        }
    }
    !matches!(
        rule.matcher,
        ComplianceMatcher::ZoneTypography { .. }
            | ComplianceMatcher::ParagraphFormat { .. }
            | ComplianceMatcher::ZoneMetrics { .. }
            | ComplianceMatcher::PageSetup { .. }
            | ComplianceMatcher::DocumentStructure { .. }
            | ComplianceMatcher::CrossReference { .. }
    )
}

pub(crate) struct RuleEvalCtx<'a> {
    pub(crate) ctx: &'a ComplianceEvalContext<'a>,
    pub(crate) rule: &'a ComplianceRuleDef,
    pub(crate) exclude_regexes: &'a [Regex],
    pub(crate) rule_matches: usize,
}

impl RuleEvalCtx<'_> {
    pub(crate) fn can_emit(&self, out: &[ProofSpan]) -> bool {
        out.len() < MAX_SPANS_PER_PARAGRAPH
            && self.rule_matches < MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH
    }
}

/// Evaluates `compiled` over runs in `ctx.flattened` matching `run_matches_pack`.
pub(crate) fn evaluate_pack_on_paragraph<F>(
    ctx: &ComplianceEvalContext<'_>,
    compiled: &CompiledCompliancePack,
    disabled_override_ids: &BTreeSet<String>,
    mut run_matches_pack: F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    for (idx, rule) in compiled.pack.rules.iter().enumerate() {
        if out.len() >= MAX_SPANS_PER_PARAGRAPH {
            break;
        }
        if disabled_override_ids.contains(&rule.id) {
            continue;
        }
        if !is_rule_live_eligible(rule) || !is_rule_enabled(rule, ctx.config, ctx.locked_managed) {
            continue;
        }
        let compiled_rx = compiled.regexes_for_rule(idx);
        let exclude_regexes = compiled_rx.map_or(&[][..], |r| r.exclude_regexes.as_slice());
        let matcher_regex = compiled_rx.and_then(|r| r.matcher_regex.as_ref());
        let mut rctx = RuleEvalCtx {
            ctx,
            rule,
            exclude_regexes,
            rule_matches: 0,
        };
        evaluate_rule(&mut rctx, matcher_regex, &mut run_matches_pack, out);
    }
}

/// Evaluates a single paragraph/text/run-format rule during the document audit pass.
pub(crate) fn evaluate_single_rule_for_document<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    compiled_rx: Option<&crate::compliance::schema::CompiledRuleRegexes>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let exclude_regexes = compiled_rx.map_or(&[][..], |r| r.exclude_regexes.as_slice());
    let matcher_regex = compiled_rx.and_then(|r| r.matcher_regex.as_ref());
    let mut rctx = RuleEvalCtx {
        ctx,
        rule,
        exclude_regexes,
        rule_matches: 0,
    };
    evaluate_rule(&mut rctx, matcher_regex, run_matches_pack, out);
}

/// Returns `true` if `rule` is active under `config` (honoring `enabled_rules`, `disabled_rules`,
/// and `locked_managed`).
#[must_use]
pub(crate) fn is_rule_enabled(
    rule: &ComplianceRuleDef,
    config: &ComplianceConfig,
    locked_managed: bool,
) -> bool {
    if locked_managed {
        return rule.enabled_by_default || config.enabled_rules.contains(&rule.id);
    }
    if !config.is_domain_enabled(rule.domain) {
        return false;
    }
    if rule.enabled_by_default {
        !config.disabled_rules.contains(&rule.id)
    } else {
        config.enabled_rules.contains(&rule.id)
    }
}

fn evaluate_rule<F>(
    rctx: &mut RuleEvalCtx<'_>,
    matcher_regex: Option<&Regex>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    match &rctx.rule.matcher {
        ComplianceMatcher::Literal {
            pattern,
            replacement,
            replacements,
            case_sensitive,
            whole_word,
        } => eval_literal(
            rctx,
            pattern,
            replacement.as_deref(),
            replacements,
            *case_sensitive,
            *whole_word,
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::PunctuationSpacing {
            punctuation,
            require_before,
            forbid_before,
            require_after,
            forbid_after,
        } => eval_punctuation_spacing(
            rctx,
            punctuation,
            &PunctSpacingOpts {
                require_before: require_before.as_deref(),
                forbid_before: *forbid_before,
                require_after: require_after.as_deref(),
                forbid_after: *forbid_after,
            },
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::StraightQuotes {
            open_double,
            close_double,
            open_single,
            close_single,
            apostrophe,
            inner_space,
        } => eval_straight_quotes(
            rctx,
            &QuoteSpec {
                open_double,
                close_double,
                open_single,
                close_single,
                apostrophe: apostrophe.as_deref(),
                inner_space: inner_space.as_deref(),
            },
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::DashAndSymbol {
            double_hyphen_to,
            triple_hyphen_to,
            spaced_hyphen_to,
            numeric_range_hyphen_to,
            triple_dot_to,
            multiplication_x,
        } => eval_dash_and_symbol(
            rctx,
            &DashSpec {
                double_hyphen_to: double_hyphen_to.as_deref(),
                triple_hyphen_to: triple_hyphen_to.as_deref(),
                spaced_hyphen_to: spaced_hyphen_to.as_deref(),
                numeric_range_hyphen_to: numeric_range_hyphen_to.as_deref(),
                triple_dot_to: triple_dot_to.as_deref(),
                multiplication_x: *multiplication_x,
            },
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::NumberUnitSpace {
            units,
            separator,
            position,
        } => eval_number_unit_space(rctx, units, separator, *position, run_matches_pack, out),
        ComplianceMatcher::Capitalization {
            forbidden_capitalized_words,
            required_casing,
            require_sentence_initial,
        } => eval_capitalization(
            rctx,
            forbidden_capitalized_words,
            required_casing,
            *require_sentence_initial,
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::ScriptPunctuation {
            replacements,
            scripts,
        } => eval_script_punctuation(rctx, replacements, scripts, run_matches_pack, out),
        ComplianceMatcher::Terminology {
            entries,
            exact_casing,
        } => eval_terminology(rctx, entries, exact_casing, run_matches_pack, out),
        ComplianceMatcher::Pattern { replacements, .. } => {
            eval_pattern(rctx, matcher_regex, replacements, run_matches_pack, out)
        }
        ComplianceMatcher::PairedDelimiter {
            pairs,
            require_matched,
            forbid_space_after_open,
            forbid_space_before_close,
        } => eval_paired_delimiter(
            rctx,
            pairs,
            *require_matched,
            *forbid_space_after_open,
            *forbid_space_before_close,
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::Whitespace {
            forbid_multiple_spaces,
            forbid_trailing_spaces,
            forbid_tabs,
            forbid_chars,
            replace_chars,
        } => eval_whitespace(
            rctx,
            &WhitespaceOptions {
                forbid_multiple_spaces: *forbid_multiple_spaces,
                forbid_trailing_spaces: *forbid_trailing_spaces,
                forbid_tabs: *forbid_tabs,
                forbid_chars,
                replace_chars,
            },
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::ParagraphMetrics {
            max_sentence_words,
            max_paragraph_words,
            max_paragraph_sentences,
            max_consecutive_all_caps_words,
            max_exclamation_marks,
        } => eval_paragraph_metrics(
            rctx,
            &MetricsBounds {
                max_sentence_words: *max_sentence_words,
                max_paragraph_words: *max_paragraph_words,
                max_paragraph_sentences: *max_paragraph_sentences,
                max_consecutive_all_caps_words: *max_consecutive_all_caps_words,
                max_exclamation_marks: *max_exclamation_marks,
            },
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::RunFormat {
            pattern,
            is_regex,
            case_insensitive,
            require_italic,
            require_bold,
            require_underline,
            require_superscript,
            require_subscript,
            allowed_font_families,
            font_size_pt,
        } => eval_run_format_live(
            rctx,
            &RunFormatSpec {
                pattern,
                is_regex: *is_regex,
                case_insensitive: *case_insensitive,
                require_italic: *require_italic,
                require_bold: *require_bold,
                require_underline: *require_underline,
                require_superscript: *require_superscript,
                require_subscript: *require_subscript,
                allowed_font_families,
                font_size_pt: *font_size_pt,
            },
            matcher_regex,
            rctx.ctx.run_formats,
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::ZoneTypography { .. }
        | ComplianceMatcher::ParagraphFormat { .. }
        | ComplianceMatcher::ZoneMetrics { .. }
        | ComplianceMatcher::PageSetup { .. }
        | ComplianceMatcher::DocumentStructure { .. }
        | ComplianceMatcher::CrossReference { .. } => {}
    }
}

pub(crate) fn push_compliance_span<F>(
    rctx: &mut RuleEvalCtx<'_>,
    range: Range<usize>,
    message: String,
    mut suggestions: Vec<String>,
    fix_action: Option<ComplianceFixAction>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    if !rctx.can_emit(out) || range.start >= range.end {
        return rctx.can_emit(out);
    }
    let ctx = rctx.ctx;
    let rule = rctx.rule;
    if !run_matches_pack(range.start)
        || ctx.flattened.overlaps_no_proof(range.clone())
        || is_excluded(range.clone(), ctx.excluded)
    {
        return true;
    }
    let text = &ctx.flattened.text;
    let matched = &text[range.clone()];
    if rctx.exclude_regexes.iter().any(|rx| rx.is_match(matched)) {
        return true;
    }
    let before = &text[..range.start];
    let after = &text[range.end..];
    let occ_hash = compute_occurrence_hash(&rule.id, matched, before, after);
    if ctx
        .ignored_occurrences
        .contains(&(ctx.paragraph_id, rule.id.clone(), occ_hash))
    {
        return true;
    }

    suggestions.truncate(MAX_SUGGESTIONS_PER_WORD);
    let has_fix = suggestions.iter().any(|s| !s.is_empty()) || fix_action.is_some();
    let auto_fix_safe = rule.auto_fix_safe && has_fix;

    out.push(ProofSpan {
        paragraph_id: ctx.paragraph_id,
        utf16_start: ctx.flattened.utf16_at_byte(range.start),
        utf16_end: ctx.flattened.utf16_at_byte(range.end),
        category: ProofCategory::Compliance,
        severity: ProofSeverity::from(rule.severity),
        code: rule.id.clone(),
        message,
        suggestions,
        compliance: Some(Box::new(ComplianceSpanMeta {
            pack_id: ctx.pack_id.to_owned(),
            domain: rule.domain,
            language: ctx.pack_language.to_owned(),
            rule_title: rule.title.clone(),
            source_ref: rule.source_ref.clone(),
            occurrence_hash: occ_hash,
            auto_fix_safe,
            fix_action,
        })),
    });
    rctx.rule_matches = rctx.rule_matches.saturating_add(1);
    rctx.can_emit(out)
}

/// Emits a paragraph-wide Scope 3 compliance span without rejecting paragraphs that happen
/// to contain inline URLs, emails, or single `no_proof` substrings.
pub(crate) fn push_paragraph_compliance_span<F>(
    rctx: &mut RuleEvalCtx<'_>,
    message: String,
    fix_action: Option<ComplianceFixAction>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    if !rctx.can_emit(out) {
        return false;
    }
    let ctx = rctx.ctx;
    let rule = rctx.rule;
    let text = &ctx.flattened.text;
    if text.is_empty() {
        return true;
    }
    let has_matching_run =
        ctx.flattened.runs.iter().any(|meta| {
            !meta.no_proof && !meta.range.is_empty() && run_matches_pack(meta.range.start)
        });
    if !has_matching_run || rctx.exclude_regexes.iter().any(|rx| rx.is_match(text)) {
        return true;
    }
    let occ_hash = compute_occurrence_hash(&rule.id, text, ctx.pack_id, "");
    if ctx
        .ignored_occurrences
        .contains(&(ctx.paragraph_id, rule.id.clone(), occ_hash))
    {
        return true;
    }
    let has_fix = fix_action.is_some();
    out.push(ProofSpan {
        paragraph_id: ctx.paragraph_id,
        utf16_start: 0,
        utf16_end: ctx.flattened.utf16_at_byte(text.len()),
        category: ProofCategory::Compliance,
        severity: ProofSeverity::from(rule.severity),
        code: rule.id.clone(),
        message,
        suggestions: Vec::new(),
        compliance: Some(Box::new(ComplianceSpanMeta {
            pack_id: ctx.pack_id.to_owned(),
            domain: rule.domain,
            language: ctx.pack_language.to_owned(),
            rule_title: rule.title.clone(),
            source_ref: rule.source_ref.clone(),
            occurrence_hash: occ_hash,
            auto_fix_safe: rule.auto_fix_safe && has_fix,
            fix_action,
        })),
    });
    rctx.rule_matches = rctx.rule_matches.saturating_add(1);
    rctx.can_emit(out)
}

#[allow(clippy::too_many_arguments)]
fn eval_literal<F>(
    rctx: &mut RuleEvalCtx<'_>,
    pattern: &str,
    replacement: Option<&str>,
    replacements: &[String],
    case_sensitive: bool,
    whole_word: bool,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    let mut search_from = 0usize;
    while search_from < text.len() && rctx.can_emit(out) {
        let Some((start, end)) = find_next_literal(text, search_from, pattern, case_sensitive)
        else {
            break;
        };
        if whole_word && !has_word_boundaries(text, start, end) {
            search_from = next_char_boundary(text, start);
            continue;
        }
        let matched = &text[start..end];
        let suggestions =
            collect_literal_suggestions(matched, replacement, replacements, case_sensitive);
        if suggestions.len() == 1 && suggestions.first().is_some_and(|s| s == matched) {
            search_from = end.max(next_char_boundary(text, start));
            continue;
        }
        let msg = format_rule_message(rctx.rule, matched, &suggestions);
        if !push_compliance_span(
            rctx,
            start..end,
            msg,
            suggestions,
            None,
            run_matches_pack,
            out,
        ) {
            break;
        }
        search_from = end.max(next_char_boundary(text, start));
    }
}

fn collect_literal_suggestions(
    matched: &str,
    single: Option<&str>,
    multi: &[String],
    case_sensitive: bool,
) -> Vec<String> {
    let adapt = |raw: &str| {
        if case_sensitive {
            raw.to_owned()
        } else {
            adapt_replacement_case(matched, raw)
        }
    };
    if !multi.is_empty() {
        return multi
            .iter()
            .filter(|s| !s.is_empty())
            .take(MAX_SUGGESTIONS_PER_WORD)
            .map(|s| adapt(s))
            .collect();
    }
    match single {
        Some(rep) if !rep.is_empty() => vec![adapt(rep)],
        _ => Vec::new(),
    }
}

fn format_rule_message(rule: &ComplianceRuleDef, matched: &str, suggestions: &[String]) -> String {
    let first = suggestions.first().map_or("", String::as_str);
    if let Some(tpl) = rule.message.as_deref() {
        return tpl
            .replace("{match}", matched)
            .replace("{suggestion}", first);
    }
    if first.is_empty() {
        format!("{}: \"{matched}\"", rule.title)
    } else {
        format!("{}: \"{matched}\" -> \"{first}\"", rule.title)
    }
}

pub(crate) fn find_next_literal(
    text: &str,
    start_byte: usize,
    pattern: &str,
    case_sensitive: bool,
) -> Option<(usize, usize)> {
    if case_sensitive {
        return text[start_byte..]
            .find(pattern)
            .map(|rel| (start_byte + rel, start_byte + rel + pattern.len()));
    }
    let pat_lower: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    if pat_lower.is_empty() {
        return None;
    }
    for (idx, _) in text[start_byte..].char_indices() {
        let abs_start = start_byte + idx;
        if let Some(abs_end) = match_chars_case_insensitive(&text[abs_start..], &pat_lower) {
            return Some((abs_start, abs_start + abs_end));
        }
    }
    None
}

fn match_chars_case_insensitive(slice: &str, pat_lower: &[char]) -> Option<usize> {
    let mut pat_idx = 0usize;
    let mut consumed = 0usize;
    for ch in slice.chars() {
        for lower_ch in ch.to_lowercase() {
            if pat_lower.get(pat_idx).copied() != Some(lower_ch) {
                return None;
            }
            pat_idx = pat_idx.saturating_add(1);
        }
        consumed = consumed.saturating_add(ch.len_utf8());
        if pat_idx == pat_lower.len() {
            return Some(consumed);
        }
    }
    None
}

pub(crate) fn has_word_boundaries(text: &str, start: usize, end: usize) -> bool {
    let left_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric() && c != '_');
    let right_ok = text[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric() && c != '_');
    left_ok && right_ok
}

pub(crate) fn adapt_replacement_case(matched: &str, replacement: &str) -> String {
    let Some(first_m) = matched.chars().next() else {
        return replacement.to_owned();
    };
    if matched.chars().all(|c| !c.is_lowercase()) && matched.chars().any(char::is_uppercase) {
        return replacement.to_uppercase();
    }
    if first_m.is_uppercase() {
        let mut r_chars = replacement.chars();
        if let Some(first_r) = r_chars.next() {
            let mut out = String::with_capacity(replacement.len());
            out.extend(first_r.to_uppercase());
            out.push_str(r_chars.as_str());
            return out;
        }
    }
    replacement.to_owned()
}

struct PunctSpacingOpts<'a> {
    require_before: Option<&'a str>,
    forbid_before: bool,
    require_after: Option<&'a str>,
    forbid_after: bool,
}

fn eval_punctuation_spacing<F>(
    rctx: &mut RuleEvalCtx<'_>,
    punctuation: &[char],
    opts: &PunctSpacingOpts<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    for (idx, ch) in text.char_indices() {
        if !rctx.can_emit(out) {
            break;
        }
        if !punctuation.contains(&ch) {
            continue;
        }
        let end = idx + ch.len_utf8();
        if should_skip_punct(text, ch, idx, end) {
            continue;
        }
        if !check_before_punct(rctx, ch, idx, end, opts, run_matches_pack, out) {
            break;
        }
        if !check_after_punct(rctx, ch, idx, end, opts, run_matches_pack, out) {
            break;
        }
    }
}

fn should_skip_punct(text: &str, ch: char, idx: usize, end: usize) -> bool {
    (ch == '.' && is_part_of_ellipsis_or_decimal(text, idx, end))
        || (ch == ':' && is_time_or_scheme_colon(text, idx, end))
        || (ch == ',' && is_numeric_comma(text, idx, end))
}

fn check_before_punct<F>(
    rctx: &mut RuleEvalCtx<'_>,
    ch: char,
    idx: usize,
    end: usize,
    opts: &PunctSpacingOpts<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    if let Some(req_before) = opts.require_before {
        if let Some(prev_ch) = text[..idx].chars().next_back()
            && !prev_ch.is_whitespace()
            && !matches!(prev_ch, '(' | '[' | '{' | '«' | '“' | '"' | '\'')
        {
            let span_start = idx - prev_ch.len_utf8();
            let suggestion = format!("{prev_ch}{req_before}{ch}");
            return push_compliance_span(
                rctx,
                span_start..end,
                rctx.rule.description.clone(),
                vec![suggestion],
                None,
                run_matches_pack,
                out,
            );
        }
        if let Some((ws_start, ws_slice)) = trailing_horizontal_ws(&text[..idx])
            && ws_slice != req_before
        {
            let suggestion = format!("{req_before}{ch}");
            return push_compliance_span(
                rctx,
                ws_start..end,
                rctx.rule.description.clone(),
                vec![suggestion],
                None,
                run_matches_pack,
                out,
            );
        }
    } else if opts.forbid_before
        && let Some((ws_start, _)) = trailing_horizontal_ws(&text[..idx])
        && ws_start > 0
    {
        return push_compliance_span(
            rctx,
            ws_start..end,
            format!("Remove extra space before \"{ch}\""),
            vec![ch.to_string()],
            None,
            run_matches_pack,
            out,
        );
    }
    true
}

fn check_after_punct<F>(
    rctx: &mut RuleEvalCtx<'_>,
    ch: char,
    idx: usize,
    end: usize,
    opts: &PunctSpacingOpts<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    if opts.forbid_after {
        if let Some((ws_end, _)) = leading_horizontal_ws(&text[end..]) {
            return push_compliance_span(
                rctx,
                idx..(end + ws_end),
                format!("Remove extra space after \"{ch}\""),
                vec![ch.to_string()],
                None,
                run_matches_pack,
                out,
            );
        }
        return true;
    }
    if let Some(req_after) = opts.require_after
        && let Some(next_ch) = text[end..].chars().next()
        && next_ch.is_alphabetic()
    {
        let suggestion = format!("{ch}{req_after}{next_ch}");
        return push_compliance_span(
            rctx,
            idx..(end + next_ch.len_utf8()),
            format!("Insert space after \"{ch}\""),
            vec![suggestion],
            None,
            run_matches_pack,
            out,
        );
    }
    true
}

fn trailing_horizontal_ws(prefix: &str) -> Option<(usize, &str)> {
    let mut start = prefix.len();
    for (idx, ch) in prefix.char_indices().rev() {
        if matches!(ch, ' ' | '\t' | '\u{00A0}' | '\u{202F}') {
            start = idx;
        } else {
            break;
        }
    }
    (start < prefix.len()).then(|| (start, &prefix[start..]))
}

fn leading_horizontal_ws(suffix: &str) -> Option<(usize, &str)> {
    let mut end = 0usize;
    for ch in suffix.chars() {
        if matches!(ch, ' ' | '\t' | '\u{00A0}' | '\u{202F}') {
            end = end.saturating_add(ch.len_utf8());
        } else {
            break;
        }
    }
    (end > 0).then(|| (end, &suffix[..end]))
}

fn is_part_of_ellipsis_or_decimal(text: &str, idx: usize, end: usize) -> bool {
    let prev = text[..idx].chars().next_back();
    let next = text[end..].chars().next();
    prev == Some('.')
        || next == Some('.')
        || (prev.is_some_and(|c| c.is_ascii_digit()) && next.is_some_and(|c| c.is_ascii_digit()))
}

fn is_time_or_scheme_colon(text: &str, idx: usize, end: usize) -> bool {
    let prev = text[..idx].chars().next_back();
    let next = text[end..].chars().next();
    (prev.is_some_and(|c| c.is_ascii_digit()) && next.is_some_and(|c| c.is_ascii_digit()))
        || text[end..].starts_with("//")
}

fn is_numeric_comma(text: &str, idx: usize, end: usize) -> bool {
    let prev = text[..idx].chars().next_back();
    let next = text[end..].chars().next();
    prev.is_some_and(|c| c.is_ascii_digit()) && next.is_some_and(|c| c.is_ascii_digit())
}

struct QuoteSpec<'a> {
    open_double: &'a str,
    close_double: &'a str,
    open_single: &'a str,
    close_single: &'a str,
    apostrophe: Option<&'a str>,
    inner_space: Option<&'a str>,
}

fn eval_straight_quotes<F>(
    rctx: &mut RuleEvalCtx<'_>,
    spec: &QuoteSpec<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    let mut double_open_active = false;
    for (idx, ch) in text.char_indices() {
        if !rctx.can_emit(out) {
            break;
        }
        let end = idx + ch.len_utf8();
        let prev = text[..idx].chars().next_back();
        let next = text[end..].chars().next();

        let suggestion = if ch == '"' {
            format_double_quote(spec, prev, next, &mut double_open_active)
        } else if ch == '\'' {
            let Some(sug) = format_single_quote(spec, prev, next) else {
                continue;
            };
            sug
        } else {
            continue;
        };

        if !push_compliance_span(
            rctx,
            idx..end,
            rctx.rule.title.clone(),
            vec![suggestion],
            None,
            run_matches_pack,
            out,
        ) {
            break;
        }
    }
}

fn format_double_quote(
    spec: &QuoteSpec<'_>,
    prev: Option<char>,
    next: Option<char>,
    double_open_active: &mut bool,
) -> String {
    let is_opening = if !*double_open_active {
        prev.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '—' | '–'))
            && next.is_some_and(|c| !c.is_whitespace())
    } else {
        false
    };
    if is_opening {
        *double_open_active = true;
        match spec.inner_space {
            Some(sp) if !next.is_some_and(char::is_whitespace) => {
                format!("{}{sp}", spec.open_double)
            }
            _ => spec.open_double.to_owned(),
        }
    } else {
        *double_open_active = false;
        match spec.inner_space {
            Some(sp) if !prev.is_some_and(char::is_whitespace) => {
                format!("{sp}{}", spec.close_double)
            }
            _ => spec.close_double.to_owned(),
        }
    }
}

fn format_single_quote(
    spec: &QuoteSpec<'_>,
    prev: Option<char>,
    next: Option<char>,
) -> Option<String> {
    let is_contraction_or_elision = prev.is_some_and(char::is_alphabetic)
        && next.is_some_and(char::is_alphabetic)
        || (prev.is_some_and(|c| c.eq_ignore_ascii_case(&'s'))
            && next.is_none_or(|c| c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':')));
    if is_contraction_or_elision {
        return spec.apostrophe.map(str::to_owned);
    }
    if prev.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '“' | '"'))
        && next.is_some_and(|c| !c.is_whitespace())
    {
        Some(spec.open_single.to_owned())
    } else {
        Some(spec.close_single.to_owned())
    }
}

struct DashSpec<'a> {
    double_hyphen_to: Option<&'a str>,
    triple_hyphen_to: Option<&'a str>,
    spaced_hyphen_to: Option<&'a str>,
    numeric_range_hyphen_to: Option<&'a str>,
    triple_dot_to: Option<&'a str>,
    multiplication_x: bool,
}

fn eval_dash_and_symbol<F>(
    rctx: &mut RuleEvalCtx<'_>,
    spec: &DashSpec<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && rctx.can_emit(out) {
        if bytes.get(idx) == Some(&b'-') {
            let start = idx;
            while bytes.get(idx) == Some(&b'-') {
                idx = idx.saturating_add(1);
            }
            if !handle_hyphen_run(rctx, bytes, start, idx, spec, run_matches_pack, out) {
                break;
            }
        } else if bytes.get(idx) == Some(&b'.') {
            let start = idx;
            while bytes.get(idx) == Some(&b'.') {
                idx = idx.saturating_add(1);
            }
            if idx.saturating_sub(start) == 3
                && let Some(rep) = spec.triple_dot_to
                && !push_compliance_span(
                    rctx,
                    start..idx,
                    format!("Replace \"...\" with \"{rep}\""),
                    vec![rep.to_owned()],
                    None,
                    run_matches_pack,
                    out,
                )
            {
                break;
            }
        } else if spec.multiplication_x && is_multiplication_x(bytes, idx) {
            if !push_compliance_span(
                rctx,
                idx..(idx + 1),
                "Use multiplication sign \"×\"".to_owned(),
                vec!["×".to_owned()],
                None,
                run_matches_pack,
                out,
            ) {
                break;
            }
            idx = idx.saturating_add(1);
        } else {
            idx = next_char_boundary(text, idx);
        }
    }
}

fn handle_hyphen_run<F>(
    rctx: &mut RuleEvalCtx<'_>,
    bytes: &[u8],
    start: usize,
    end: usize,
    spec: &DashSpec<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    let count = end.saturating_sub(start);
    if count == 3
        && let Some(rep) = spec.triple_hyphen_to
    {
        return push_compliance_span(
            rctx,
            start..end,
            format!("Replace \"---\" with \"{rep}\""),
            vec![rep.to_owned()],
            None,
            run_matches_pack,
            out,
        );
    }
    if count == 2
        && let Some(rep) = spec.double_hyphen_to
    {
        return push_compliance_span(
            rctx,
            start..end,
            format!("Replace \"--\" with \"{rep}\""),
            vec![rep.to_owned()],
            None,
            run_matches_pack,
            out,
        );
    }
    if count == 1 {
        if let Some(rep) = spec.spaced_hyphen_to
            && start > 0
            && bytes.get(start - 1) == Some(&b' ')
            && bytes.get(end) == Some(&b' ')
        {
            return push_compliance_span(
                rctx,
                (start - 1)..(end + 1),
                format!("Use typographic dash \"{rep}\""),
                vec![rep.to_owned()],
                None,
                run_matches_pack,
                out,
            );
        }
        if let Some(rep) = spec.numeric_range_hyphen_to
            && is_numeric_range_hyphen(bytes, start)
        {
            return push_compliance_span(
                rctx,
                start..end,
                format!("Use en dash \"{rep}\" for numeric range"),
                vec![rep.to_owned()],
                None,
                run_matches_pack,
                out,
            );
        }
    }
    true
}

fn is_multiplication_x(bytes: &[u8], idx: usize) -> bool {
    let ch = bytes.get(idx).copied();
    matches!(ch, Some(b'x' | b'X'))
        && idx >= 2
        && bytes.get(idx - 1) == Some(&b' ')
        && bytes.get(idx + 1) == Some(&b' ')
        && bytes.get(idx - 2).is_some_and(u8::is_ascii_digit)
        && bytes.get(idx + 2).is_some_and(u8::is_ascii_digit)
}

fn is_numeric_range_hyphen(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 || pos.saturating_add(1) >= bytes.len() {
        return false;
    }
    if !bytes.get(pos - 1).is_some_and(u8::is_ascii_digit)
        || !bytes.get(pos + 1).is_some_and(u8::is_ascii_digit)
    {
        return false;
    }
    let mut left = pos - 1;
    while left > 0 && bytes.get(left - 1).is_some_and(u8::is_ascii_digit) {
        left -= 1;
    }
    if left > 0 && bytes.get(left - 1) == Some(&b'-') {
        return false;
    }
    let mut right = pos + 1;
    while bytes.get(right).is_some_and(u8::is_ascii_digit) {
        right = right.saturating_add(1);
    }
    bytes.get(right) != Some(&b'-')
}

fn eval_number_unit_space<F>(
    rctx: &mut RuleEvalCtx<'_>,
    units: &[String],
    separator: &str,
    position: NumberUnitPosition,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    match position {
        NumberUnitPosition::After => {
            eval_number_unit_after(rctx, units, separator, run_matches_pack, out)
        }
        NumberUnitPosition::Before => {
            eval_number_unit_before(rctx, units, separator, run_matches_pack, out)
        }
    }
}

fn scan_number_end(bytes: &[u8], start: usize) -> usize {
    let mut idx = start;
    while bytes.get(idx).is_some_and(u8::is_ascii_digit) {
        idx = idx.saturating_add(1);
    }
    while matches!(bytes.get(idx), Some(b'.' | b','))
        && bytes.get(idx + 1).is_some_and(u8::is_ascii_digit)
    {
        idx = idx.saturating_add(1);
        while bytes.get(idx).is_some_and(u8::is_ascii_digit) {
            idx = idx.saturating_add(1);
        }
    }
    idx
}

fn eval_number_unit_after<F>(
    rctx: &mut RuleEvalCtx<'_>,
    units: &[String],
    separator: &str,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && rctx.can_emit(out) {
        if !bytes.get(idx).is_some_and(u8::is_ascii_digit) {
            idx = next_char_boundary(text, idx);
            continue;
        }
        let digit_start = idx;
        let digit_end = scan_number_end(bytes, digit_start);
        idx = digit_end;
        let gap_slice = leading_horizontal_ws(&text[digit_end..]).map_or("", |(_, s)| s);
        let gap_end = digit_end + gap_slice.len();
        let after_gap = &text[gap_end..];
        let Some(unit) = units.iter().find(|u| {
            after_gap.starts_with(u.as_str())
                && after_gap[u.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric())
        }) else {
            continue;
        };
        if gap_slice == separator {
            continue;
        }
        let span_end = gap_end + unit.len();
        let digits = &text[digit_start..digit_end];
        let suggestion = format!("{digits}{separator}{unit}");
        if !push_compliance_span(
            rctx,
            digit_start..span_end,
            rctx.rule.title.clone(),
            vec![suggestion],
            None,
            run_matches_pack,
            out,
        ) {
            break;
        }
        idx = span_end;
    }
}

fn eval_number_unit_before<F>(
    rctx: &mut RuleEvalCtx<'_>,
    units: &[String],
    separator: &str,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx < text.len() && rctx.can_emit(out) {
        let rest = &text[idx..];
        let Some(unit) = units.iter().find(|u| rest.starts_with(u.as_str())) else {
            idx = next_char_boundary(text, idx);
            continue;
        };
        let unit_end = idx + unit.len();
        let gap_slice = leading_horizontal_ws(&text[unit_end..]).map_or("", |(_, s)| s);
        let digit_start = unit_end + gap_slice.len();
        if !bytes.get(digit_start).is_some_and(u8::is_ascii_digit) {
            idx = unit_end;
            continue;
        }
        let digit_end = scan_number_end(bytes, digit_start);
        if gap_slice == separator {
            idx = digit_end;
            continue;
        }
        let digits = &text[digit_start..digit_end];
        let suggestion = format!("{unit}{separator}{digits}");
        if !push_compliance_span(
            rctx,
            idx..digit_end,
            rctx.rule.title.clone(),
            vec![suggestion],
            None,
            run_matches_pack,
            out,
        ) {
            break;
        }
        idx = digit_end;
    }
}

fn eval_capitalization<F>(
    rctx: &mut RuleEvalCtx<'_>,
    forbidden_capitalized_words: &[String],
    required_casing: &[String],
    require_sentence_initial: bool,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    if !forbidden_capitalized_words.is_empty() || require_sentence_initial {
        for (byte_start, word) in text.split_word_bound_indices() {
            if !rctx.can_emit(out) {
                return;
            }
            if !is_word_token(word) {
                continue;
            }
            let sent_start = is_sentence_initial_position(&text[..byte_start]);
            if !sent_start && forbidden_capitalized_words.iter().any(|w| w == word) {
                let lower = word.to_lowercase();
                if !push_compliance_span(
                    rctx,
                    byte_start..(byte_start + word.len()),
                    format!("{}: \"{word}\" -> \"{lower}\"", rctx.rule.title),
                    vec![lower],
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return;
                }
            } else if require_sentence_initial
                && sent_start
                && word.chars().next().is_some_and(char::is_lowercase)
            {
                let cap = capitalize_first(word);
                if !push_compliance_span(
                    rctx,
                    byte_start..(byte_start + word.len()),
                    format!("{}: \"{word}\" -> \"{cap}\"", rctx.rule.title),
                    vec![cap],
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return;
                }
            }
        }
    }
    if !required_casing.is_empty() && rctx.can_emit(out) {
        eval_exact_casing_list(rctx, required_casing, run_matches_pack, out);
    }
}

fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(word.len());
    out.extend(first.to_uppercase());
    out.push_str(chars.as_str());
    out
}

fn is_sentence_initial_position(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    if trimmed.is_empty() {
        return true;
    }
    trimmed
        .chars()
        .next_back()
        .is_some_and(|c| matches!(c, '.' | '!' | '?' | '…' | '।' | ':' | '\n' | '\r'))
}

fn eval_script_punctuation<F>(
    rctx: &mut RuleEvalCtx<'_>,
    replacements: &[ScriptPunctuationReplacement],
    scripts: &[ComplianceScript],
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    for (idx, ch) in text.char_indices() {
        if !rctx.can_emit(out) {
            break;
        }
        let Some(entry) = replacements.iter().find(|r| r.ascii == ch) else {
            continue;
        };
        let end = idx + ch.len_utf8();
        if (ch == '.' || ch == ',')
            && (is_part_of_ellipsis_or_decimal(text, idx, end) || is_numeric_comma(text, idx, end))
        {
            continue;
        }
        let prev = text[..idx].chars().next_back();
        let next = text[end..].chars().next();
        if !prev.is_some_and(|c| matches_script_set(c, scripts))
            && !next.is_some_and(|c| matches_script_set(c, scripts))
        {
            continue;
        }
        if !push_compliance_span(
            rctx,
            idx..end,
            entry.message.clone(),
            vec![entry.replacement.clone()],
            None,
            run_matches_pack,
            out,
        ) {
            break;
        }
    }
}

fn matches_script_set(ch: char, scripts: &[ComplianceScript]) -> bool {
    if scripts.is_empty() {
        return is_default_non_latin_script_char(ch);
    }
    let code = ch as u32;
    scripts.iter().any(|s| match s {
        ComplianceScript::Arabic => matches!(code, 0x0600..=0x06FF),
        ComplianceScript::Hebrew => matches!(code, 0x0590..=0x05FF),
        ComplianceScript::Devanagari => matches!(code, 0x0900..=0x097F),
        ComplianceScript::Cjk => {
            matches!(code, 0x3040..=0x30FF | 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
        }
        ComplianceScript::Hangul => {
            matches!(code, 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF)
        }
        ComplianceScript::Thai => matches!(code, 0x0E00..=0x0E7F),
        ComplianceScript::Cyrillic => matches!(code, 0x0400..=0x04FF),
        ComplianceScript::Greek => matches!(code, 0x0370..=0x03FF),
        ComplianceScript::AnyNonLatin => ch.is_alphabetic() && code > 0x024F,
    })
}

fn is_default_non_latin_script_char(ch: char) -> bool {
    let code = ch as u32;
    matches!(
        code,
        0x0600..=0x06FF // Arabic
            | 0x0590..=0x05FF // Hebrew
            | 0x0900..=0x097F // Devanagari
            | 0x3040..=0x30FF // Hiragana & Katakana
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0x3400..=0x4DBF // CJK Ext A
    )
}

pub(crate) fn collect_compliance_exclusions(flattened: &FlattenedParagraph) -> Vec<Range<usize>> {
    let mut excluded = collect_excluded_ranges(&flattened.text);
    for (start, token) in flattened.text.split_word_bound_indices() {
        if is_hex_id(token) {
            excluded.push(start..(start + token.len()));
        }
    }
    excluded.sort_by_key(|r| (r.start, r.end));
    excluded
}

pub(crate) fn next_char_boundary(text: &str, idx: usize) -> usize {
    let mut next = idx.saturating_add(1);
    while next < text.len() && !text.is_char_boundary(next) {
        next = next.saturating_add(1);
    }
    next.min(text.len())
}
