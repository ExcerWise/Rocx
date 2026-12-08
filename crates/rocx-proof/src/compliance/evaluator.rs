use std::collections::BTreeSet;
use std::ops::Range;

use rocx_contracts::{ComplianceConfig, NodeId};
use unicode_segmentation::UnicodeSegmentation;

use crate::compliance::schema::{
    ComplianceMatcher, ComplianceRuleDef, ComplianceRulePack, ScriptPunctuationReplacement,
};
use crate::grammar::{collect_excluded_ranges, is_excluded};
use crate::hunspell::is_hex_id;
use crate::limits::MAX_SPANS_PER_PARAGRAPH;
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
        count += 1;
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
    pub(crate) excluded: &'a [Range<usize>],
    pub(crate) pack_language: &'a str,
    pub(crate) config: &'a ComplianceConfig,
    pub(crate) ignored_occurrences: &'a BTreeSet<(NodeId, String, u64)>,
}

/// Evaluates `pack` over runs in `ctx.flattened` whose resolved language matches `pack.language`.
pub(crate) fn evaluate_pack_on_paragraph<'a, F>(
    ctx: &ComplianceEvalContext<'a>,
    pack: &ComplianceRulePack,
    mut run_matches_pack: F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    for rule in &pack.rules {
        if out.len() >= MAX_SPANS_PER_PARAGRAPH {
            break;
        }
        if !is_rule_enabled(rule, ctx.config) {
            continue;
        }
        evaluate_rule(ctx, rule, &mut run_matches_pack, out);
    }
}

fn is_rule_enabled(rule: &ComplianceRuleDef, config: &ComplianceConfig) -> bool {
    if !config.is_domain_enabled(rule.domain) {
        return false;
    }
    if config.disabled_rules.contains(&rule.id) {
        return false;
    }
    rule.enabled_by_default
}

fn evaluate_rule<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    match &rule.matcher {
        ComplianceMatcher::Literal {
            pattern,
            replacement,
            case_sensitive,
            whole_word,
        } => eval_literal(
            ctx,
            rule,
            pattern,
            replacement,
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
        } => eval_punctuation_spacing(
            ctx,
            rule,
            punctuation,
            require_before.as_deref(),
            *forbid_before,
            require_after.as_deref(),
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
            ctx,
            rule,
            open_double,
            close_double,
            open_single,
            close_single,
            apostrophe.as_deref(),
            inner_space.as_deref(),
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
            ctx,
            rule,
            double_hyphen_to.as_deref(),
            triple_hyphen_to.as_deref(),
            spaced_hyphen_to.as_deref(),
            numeric_range_hyphen_to.as_deref(),
            triple_dot_to.as_deref(),
            *multiplication_x,
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::NumberUnitSpace { units, separator } => {
            eval_number_unit_space(ctx, rule, units, separator, run_matches_pack, out)
        }
        ComplianceMatcher::Capitalization {
            forbidden_capitalized_words,
        } => eval_capitalization(
            ctx,
            rule,
            forbidden_capitalized_words,
            run_matches_pack,
            out,
        ),
        ComplianceMatcher::ScriptPunctuation { replacements } => {
            eval_script_punctuation(ctx, rule, replacements, run_matches_pack, out)
        }
    }
}

fn push_compliance_span<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    range: Range<usize>,
    message: String,
    suggestions: Vec<String>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    if out.len() >= MAX_SPANS_PER_PARAGRAPH || range.start >= range.end {
        return out.len() < MAX_SPANS_PER_PARAGRAPH;
    }
    if !run_matches_pack(range.start)
        || ctx.flattened.overlaps_no_proof(range.clone())
        || is_excluded(range.clone(), ctx.excluded)
    {
        return true;
    }
    let text = &ctx.flattened.text;
    let matched = &text[range.clone()];
    let before = &text[..range.start];
    let after = &text[range.end..];
    let occ_hash = compute_occurrence_hash(&rule.id, matched, before, after);
    if ctx
        .ignored_occurrences
        .contains(&(ctx.paragraph_id, rule.id.clone(), occ_hash))
    {
        return true;
    }

    out.push(ProofSpan {
        paragraph_id: ctx.paragraph_id,
        utf16_start: ctx.flattened.utf16_at_byte(range.start),
        utf16_end: ctx.flattened.utf16_at_byte(range.end),
        category: ProofCategory::Compliance,
        severity: ProofSeverity::Warning,
        code: rule.id.clone(),
        message,
        suggestions,
        compliance: Some(Box::new(ComplianceSpanMeta {
            domain: rule.domain,
            language: ctx.pack_language.to_owned(),
            rule_title: rule.title.clone(),
            source_ref: rule.source_ref.clone(),
            occurrence_hash: occ_hash,
            auto_fix_safe: rule.auto_fix_safe,
        })),
    });
    out.len() < MAX_SPANS_PER_PARAGRAPH
}

#[allow(clippy::too_many_arguments)]
fn eval_literal<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    pattern: &str,
    replacement: &str,
    case_sensitive: bool,
    whole_word: bool,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &ctx.flattened.text;
    let mut search_from = 0usize;
    while search_from < text.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
        let Some((start, end)) = find_next_literal(text, search_from, pattern, case_sensitive)
        else {
            break;
        };
        if whole_word && !has_word_boundaries(text, start, end) {
            search_from = next_char_boundary(text, start);
            continue;
        }
        let matched = &text[start..end];
        if matched == replacement {
            search_from = end;
            continue;
        }
        let adapted = if case_sensitive {
            replacement.to_owned()
        } else {
            adapt_replacement_case(matched, replacement)
        };
        if !push_compliance_span(
            ctx,
            rule,
            start..end,
            format!("{}: \"{}\" -> \"{}\"", rule.title, matched, adapted),
            vec![adapted],
            run_matches_pack,
            out,
        ) {
            break;
        }
        search_from = end.max(next_char_boundary(text, start));
    }
}

fn find_next_literal(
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
            if pat_idx >= pat_lower.len() || lower_ch != pat_lower[pat_idx] {
                return None;
            }
            pat_idx += 1;
        }
        consumed += ch.len_utf8();
        if pat_idx == pat_lower.len() {
            return Some(consumed);
        }
    }
    None
}

fn has_word_boundaries(text: &str, start: usize, end: usize) -> bool {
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

fn adapt_replacement_case(matched: &str, replacement: &str) -> String {
    let mut m_chars = matched.chars();
    let Some(first_m) = m_chars.next() else {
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

#[allow(clippy::too_many_arguments)]
fn eval_punctuation_spacing<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    punctuation: &[char],
    require_before: Option<&str>,
    forbid_before: bool,
    require_after: Option<&str>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &ctx.flattened.text;
    for (idx, ch) in text.char_indices() {
        if out.len() >= MAX_SPANS_PER_PARAGRAPH {
            break;
        }
        if !punctuation.contains(&ch) {
            continue;
        }
        let end = idx + ch.len_utf8();
        if ch == '.' && is_part_of_ellipsis_or_decimal(text, idx, end) {
            continue;
        }
        if ch == ':' && is_time_or_scheme_colon(text, idx, end) {
            continue;
        }
        if ch == ',' && is_numeric_comma(text, idx, end) {
            continue;
        }

        if let Some(req_before) = require_before {
            if let Some(prev_ch) = text[..idx].chars().next_back()
                && !prev_ch.is_whitespace()
                && !matches!(prev_ch, '(' | '[' | '{' | '«' | '“' | '"' | '\'')
            {
                let span_start = idx - prev_ch.len_utf8();
                let suggestion = format!("{prev_ch}{req_before}{ch}");
                if !push_compliance_span(
                    ctx,
                    rule,
                    span_start..end,
                    rule.description.clone(),
                    vec![suggestion],
                    run_matches_pack,
                    out,
                ) {
                    break;
                }
                continue;
            } else if let Some((ws_start, ws_slice)) = trailing_horizontal_ws(&text[..idx])
                && ws_slice != req_before
            {
                let suggestion = format!("{req_before}{ch}");
                if !push_compliance_span(
                    ctx,
                    rule,
                    ws_start..end,
                    rule.description.clone(),
                    vec![suggestion],
                    run_matches_pack,
                    out,
                ) {
                    break;
                }
                continue;
            }
        } else if forbid_before
            && let Some((ws_start, _)) = trailing_horizontal_ws(&text[..idx])
            && ws_start > 0
        {
            let suggestion = ch.to_string();
            if !push_compliance_span(
                ctx,
                rule,
                ws_start..end,
                format!("Remove extra space before \"{ch}\""),
                vec![suggestion],
                run_matches_pack,
                out,
            ) {
                break;
            }
            continue;
        }

        if let Some(req_after) = require_after
            && matches!(ch, ',' | ';')
            && let Some(next_ch) = text[end..].chars().next()
            && next_ch.is_alphabetic()
        {
            let suggestion = format!("{ch}{req_after}{next_ch}");
            if !push_compliance_span(
                ctx,
                rule,
                idx..end + next_ch.len_utf8(),
                format!("Insert space after \"{ch}\""),
                vec![suggestion],
                run_matches_pack,
                out,
            ) {
                break;
            }
        }
    }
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

#[allow(clippy::too_many_arguments)]
fn eval_straight_quotes<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    open_double: &str,
    close_double: &str,
    open_single: &str,
    close_single: &str,
    apostrophe: Option<&str>,
    inner_space: Option<&str>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &ctx.flattened.text;
    let mut double_open_active = false;
    for (idx, ch) in text.char_indices() {
        if out.len() >= MAX_SPANS_PER_PARAGRAPH {
            break;
        }
        let end = idx + ch.len_utf8();
        let prev = text[..idx].chars().next_back();
        let next = text[end..].chars().next();

        if ch == '"' {
            let is_opening = if !double_open_active {
                prev.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '—' | '–'))
                    && next.is_some_and(|c| !c.is_whitespace())
            } else {
                false
            };
            let suggestion = if is_opening {
                double_open_active = true;
                match inner_space {
                    Some(sp) if !next.is_some_and(char::is_whitespace) => {
                        format!("{open_double}{sp}")
                    }
                    _ => open_double.to_owned(),
                }
            } else {
                double_open_active = false;
                match inner_space {
                    Some(sp) if !prev.is_some_and(char::is_whitespace) => {
                        format!("{sp}{close_double}")
                    }
                    _ => close_double.to_owned(),
                }
            };
            if !push_compliance_span(
                ctx,
                rule,
                idx..end,
                rule.title.clone(),
                vec![suggestion],
                run_matches_pack,
                out,
            ) {
                break;
            }
        } else if ch == '\'' {
            let is_contraction_or_elision = prev.is_some_and(char::is_alphabetic)
                && next.is_some_and(char::is_alphabetic)
                || (prev.is_some_and(|c| c.eq_ignore_ascii_case(&'s'))
                    && next
                        .is_none_or(|c| c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':')));
            let suggestion = if is_contraction_or_elision {
                let Some(apos) = apostrophe else {
                    continue;
                };
                apos.to_owned()
            } else if prev
                .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '“' | '"'))
                && next.is_some_and(|c| !c.is_whitespace())
            {
                open_single.to_owned()
            } else {
                close_single.to_owned()
            };
            if !push_compliance_span(
                ctx,
                rule,
                idx..end,
                rule.title.clone(),
                vec![suggestion],
                run_matches_pack,
                out,
            ) {
                break;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_dash_and_symbol<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    double_hyphen_to: Option<&str>,
    triple_hyphen_to: Option<&str>,
    spaced_hyphen_to: Option<&str>,
    numeric_range_hyphen_to: Option<&str>,
    triple_dot_to: Option<&str>,
    multiplication_x: bool,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &ctx.flattened.text;
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
        if bytes[idx] == b'-' {
            let start = idx;
            while idx < bytes.len() && bytes[idx] == b'-' {
                idx += 1;
            }
            let count = idx - start;
            if count == 3
                && let Some(rep) = triple_hyphen_to
            {
                if !push_compliance_span(
                    ctx,
                    rule,
                    start..idx,
                    format!("Replace \"---\" with \"{rep}\""),
                    vec![rep.to_owned()],
                    run_matches_pack,
                    out,
                ) {
                    break;
                }
                continue;
            }
            if count == 2
                && let Some(rep) = double_hyphen_to
            {
                if !push_compliance_span(
                    ctx,
                    rule,
                    start..idx,
                    format!("Replace \"--\" with \"{rep}\""),
                    vec![rep.to_owned()],
                    run_matches_pack,
                    out,
                ) {
                    break;
                }
                continue;
            }
            if count == 1 {
                if let Some(rep) = spaced_hyphen_to
                    && start > 0
                    && idx < bytes.len()
                    && bytes[start - 1] == b' '
                    && bytes[idx] == b' '
                {
                    if !push_compliance_span(
                        ctx,
                        rule,
                        (start - 1)..(idx + 1),
                        format!("Use typographic dash \"{rep}\""),
                        vec![rep.to_owned()],
                        run_matches_pack,
                        out,
                    ) {
                        break;
                    }
                    continue;
                }
                if let Some(rep) = numeric_range_hyphen_to
                    && is_numeric_range_hyphen(bytes, start)
                    && !push_compliance_span(
                        ctx,
                        rule,
                        start..idx,
                        format!("Use en dash \"{rep}\" for numeric range"),
                        vec![rep.to_owned()],
                        run_matches_pack,
                        out,
                    )
                {
                    break;
                }
            }
        } else if bytes[idx] == b'.' {
            let start = idx;
            while idx < bytes.len() && bytes[idx] == b'.' {
                idx += 1;
            }
            if idx - start == 3
                && let Some(rep) = triple_dot_to
                && !push_compliance_span(
                    ctx,
                    rule,
                    start..idx,
                    format!("Replace \"...\" with \"{rep}\""),
                    vec![rep.to_owned()],
                    run_matches_pack,
                    out,
                )
            {
                break;
            }
        } else if multiplication_x
            && (bytes[idx] == b'x' || bytes[idx] == b'X')
            && idx >= 2
            && idx + 2 < bytes.len()
            && bytes[idx - 1] == b' '
            && bytes[idx + 1] == b' '
            && bytes[idx - 2].is_ascii_digit()
            && bytes[idx + 2].is_ascii_digit()
        {
            if !push_compliance_span(
                ctx,
                rule,
                idx..(idx + 1),
                "Use multiplication sign \"×\"".to_owned(),
                vec!["×".to_owned()],
                run_matches_pack,
                out,
            ) {
                break;
            }
            idx += 1;
        } else {
            idx = next_char_boundary(text, idx);
        }
    }
}

fn is_numeric_range_hyphen(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 || pos + 1 >= bytes.len() {
        return false;
    }
    if !bytes[pos - 1].is_ascii_digit() || !bytes[pos + 1].is_ascii_digit() {
        return false;
    }
    // Skip multi-segment ISO dates / phone numbers / ISBNs (digits-hyphen-digits-hyphen-digits).
    let mut left = pos - 1;
    while left > 0 && bytes[left - 1].is_ascii_digit() {
        left -= 1;
    }
    if left > 0 && bytes[left - 1] == b'-' {
        return false;
    }
    let mut right = pos + 1;
    while right < bytes.len() && bytes[right].is_ascii_digit() {
        right += 1;
    }
    !(right < bytes.len() && bytes[right] == b'-')
}

fn eval_number_unit_space<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    units: &[String],
    separator: &str,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &ctx.flattened.text;
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && out.len() < MAX_SPANS_PER_PARAGRAPH {
        if !bytes[idx].is_ascii_digit() {
            idx = next_char_boundary(text, idx);
            continue;
        }
        let digit_start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        let digit_end = idx;
        let gap_start = digit_end;
        let mut gap_end = gap_start;
        if text[gap_start..].starts_with(' ') {
            gap_end = gap_start + 1;
        } else if text[gap_start..].starts_with(separator) {
            continue;
        }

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
        let span_end = gap_end + unit.len();
        let digits = &text[digit_start..digit_end];
        let suggestion = format!("{digits}{separator}{unit}");
        if !push_compliance_span(
            ctx,
            rule,
            digit_start..span_end,
            rule.title.clone(),
            vec![suggestion],
            run_matches_pack,
            out,
        ) {
            break;
        }
        idx = span_end;
    }
}

fn eval_capitalization<F>(
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    forbidden_capitalized_words: &[String],
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &ctx.flattened.text;
    for (byte_start, word) in text.split_word_bound_indices() {
        if out.len() >= MAX_SPANS_PER_PARAGRAPH {
            break;
        }
        if !is_word_token(word) || !forbidden_capitalized_words.iter().any(|w| w == word) {
            continue;
        }
        if is_sentence_initial_position(&text[..byte_start]) {
            continue;
        }
        let byte_end = byte_start + word.len();
        let lower = word.to_lowercase();
        if !push_compliance_span(
            ctx,
            rule,
            byte_start..byte_end,
            format!("{}: \"{word}\" -> \"{lower}\"", rule.title),
            vec![lower],
            run_matches_pack,
            out,
        ) {
            break;
        }
    }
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
    ctx: &ComplianceEvalContext<'_>,
    rule: &ComplianceRuleDef,
    replacements: &[ScriptPunctuationReplacement],
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &ctx.flattened.text;
    for (idx, ch) in text.char_indices() {
        if out.len() >= MAX_SPANS_PER_PARAGRAPH {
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
        if !prev.is_some_and(is_non_latin_script_char)
            && !next.is_some_and(is_non_latin_script_char)
        {
            continue;
        }
        if !push_compliance_span(
            ctx,
            rule,
            idx..end,
            entry.message.clone(),
            vec![entry.replacement.clone()],
            run_matches_pack,
            out,
        ) {
            break;
        }
    }
}

fn is_non_latin_script_char(ch: char) -> bool {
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
            let end = start + token.len();
            excluded.push(start..end);
        }
    }
    excluded.sort_by_key(|r| (r.start, r.end));
    excluded
}

fn next_char_boundary(text: &str, idx: usize) -> usize {
    let mut next = idx + 1;
    while next < text.len() && !text.is_char_boundary(next) {
        next += 1;
    }
    next.min(text.len())
}
