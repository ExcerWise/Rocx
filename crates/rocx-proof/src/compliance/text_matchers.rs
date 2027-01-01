use std::ops::Range;

use regex::Regex;
use unicode_segmentation::UnicodeSegmentation;

use crate::compliance::evaluator::{
    RuleEvalCtx, adapt_replacement_case, find_next_literal, has_word_boundaries,
    next_char_boundary, push_compliance_span,
};
use crate::compliance::schema::{
    CharReplacement, ComplianceRuleDef, DelimiterPair, TerminologyEntry,
};
use crate::limits::{MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH, MAX_SUGGESTIONS_PER_WORD};
use crate::rules::{ProofSpan, is_word_token};

pub(crate) fn eval_terminology<F>(
    rctx: &mut RuleEvalCtx<'_>,
    entries: &[TerminologyEntry],
    exact_casing: &[String],
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    for entry in entries {
        if rctx.rule_matches >= MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH {
            return;
        }
        eval_terminology_entry(rctx, entry, run_matches_pack, out);
    }
    if !exact_casing.is_empty() && rctx.rule_matches < MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH {
        eval_exact_casing_list(rctx, exact_casing, run_matches_pack, out);
    }
}

fn eval_terminology_entry<F>(
    rctx: &mut RuleEvalCtx<'_>,
    entry: &TerminologyEntry,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    for pattern in &entry.patterns {
        let mut search_from = 0usize;
        while search_from < text.len() && rctx.can_emit(out) {
            let Some((start, end)) =
                find_next_literal(text, search_from, pattern, entry.case_sensitive)
            else {
                break;
            };
            if entry.whole_word && !has_word_boundaries(text, start, end) {
                search_from = next_char_boundary(text, start);
                continue;
            }
            let matched = &text[start..end];
            let suggestions = build_terminology_suggestions(matched, entry);
            if entry.replacements.len() == 1 && suggestions.first().is_some_and(|s| s == matched) {
                search_from = end.max(next_char_boundary(text, start));
                continue;
            }
            let message =
                format_entry_message(rctx.rule, entry.message.as_deref(), matched, &suggestions);
            if !push_compliance_span(
                rctx,
                start..end,
                message,
                suggestions,
                None,
                run_matches_pack,
                out,
            ) {
                return;
            }
            search_from = end.max(next_char_boundary(text, start));
        }
    }
}

fn build_terminology_suggestions(matched: &str, entry: &TerminologyEntry) -> Vec<String> {
    entry
        .replacements
        .iter()
        .filter(|r| !r.is_empty())
        .take(MAX_SUGGESTIONS_PER_WORD)
        .map(|rep| {
            if entry.case_sensitive {
                rep.clone()
            } else {
                adapt_replacement_case(matched, rep)
            }
        })
        .collect()
}

fn format_entry_message(
    rule: &ComplianceRuleDef,
    override_msg: Option<&str>,
    matched: &str,
    suggestions: &[String],
) -> String {
    let first_sug = suggestions.first().map_or("", String::as_str);
    if let Some(tpl) = override_msg.or(rule.message.as_deref()) {
        return tpl
            .replace("{match}", matched)
            .replace("{suggestion}", first_sug);
    }
    if first_sug.is_empty() {
        format!("{}: \"{matched}\"", rule.title)
    } else {
        format!("{}: \"{matched}\" -> \"{first_sug}\"", rule.title)
    }
}

pub(crate) fn eval_exact_casing_list<F>(
    rctx: &mut RuleEvalCtx<'_>,
    exact_casing: &[String],
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    for canonical in exact_casing {
        let mut search_from = 0usize;
        while search_from < text.len() && rctx.can_emit(out) {
            let Some((start, end)) = find_next_literal(text, search_from, canonical, false) else {
                break;
            };
            if !has_word_boundaries(text, start, end) {
                search_from = next_char_boundary(text, start);
                continue;
            }
            let matched = &text[start..end];
            if matched != canonical.as_str() {
                let msg = format!("{}: \"{matched}\" -> \"{canonical}\"", rctx.rule.title);
                if !push_compliance_span(
                    rctx,
                    start..end,
                    msg,
                    vec![canonical.clone()],
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return;
                }
            }
            search_from = end.max(next_char_boundary(text, start));
        }
    }
}

pub(crate) fn eval_pattern<F>(
    rctx: &mut RuleEvalCtx<'_>,
    compiled: Option<&Regex>,
    replacements: &[String],
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let Some(regex) = compiled else {
        return;
    };
    let text = &rctx.ctx.flattened.text;
    let mut offset = 0usize;
    while offset < text.len() && rctx.can_emit(out) {
        let Some(caps) = regex.captures_at(text, offset) else {
            break;
        };
        let Some(full) = caps.get(0) else {
            break;
        };
        let start = full.start();
        let end = full.end();
        if start == end {
            offset = next_char_boundary(text, start);
            continue;
        }
        let matched = full.as_str();
        let mut suggestions = Vec::new();
        for tpl in replacements.iter().take(MAX_SUGGESTIONS_PER_WORD) {
            let mut expanded = String::new();
            caps.expand(tpl, &mut expanded);
            if !expanded.is_empty() && expanded != matched {
                suggestions.push(expanded);
            }
        }
        if !replacements.is_empty() && suggestions.is_empty() {
            offset = end.max(next_char_boundary(text, start));
            continue;
        }
        let msg = format_entry_message(rctx.rule, None, matched, &suggestions);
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
        offset = end.max(next_char_boundary(text, start));
    }
}

pub(crate) fn eval_paired_delimiter<F>(
    rctx: &mut RuleEvalCtx<'_>,
    pairs: &[DelimiterPair],
    require_matched: bool,
    forbid_space_after_open: bool,
    forbid_space_before_close: bool,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    for pair in pairs {
        if !rctx.can_emit(out) {
            break;
        }
        eval_single_delimiter_pair(
            rctx,
            pair,
            require_matched,
            forbid_space_after_open,
            forbid_space_before_close,
            run_matches_pack,
            out,
        );
    }
}

fn eval_single_delimiter_pair<F>(
    rctx: &mut RuleEvalCtx<'_>,
    pair: &DelimiterPair,
    require_matched: bool,
    forbid_space_after_open: bool,
    forbid_space_before_close: bool,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    let mut stack: Vec<Range<usize>> = Vec::new();
    let mut idx = 0usize;
    while idx < text.len() && rctx.can_emit(out) {
        let rest = &text[idx..];
        if rest.starts_with(pair.open.as_str()) {
            let end = idx + pair.open.len();
            if require_matched {
                stack.push(idx..end);
            }
            if forbid_space_after_open && let Some(ws_len) = leading_hws_len(&text[end..]) {
                let msg = format!("Remove space after \"{}\"", pair.open);
                if !push_compliance_span(
                    rctx,
                    idx..(end + ws_len),
                    msg,
                    vec![pair.open.clone()],
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return;
                }
            }
            idx = end;
        } else if rest.starts_with(pair.close.as_str()) {
            let end = idx + pair.close.len();
            if require_matched && stack.pop().is_none() {
                let msg = format!("Unmatched closing \"{}\"", pair.close);
                if !push_compliance_span(
                    rctx,
                    idx..end,
                    msg,
                    Vec::new(),
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return;
                }
            }
            if forbid_space_before_close && let Some(ws_start) = trailing_hws_start(&text[..idx]) {
                let msg = format!("Remove space before \"{}\"", pair.close);
                if !push_compliance_span(
                    rctx,
                    ws_start..end,
                    msg,
                    vec![pair.close.clone()],
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return;
                }
            }
            idx = end;
        } else {
            idx = next_char_boundary(text, idx);
        }
    }

    if require_matched {
        for unclosed in stack {
            let msg = format!("Unclosed \"{}\"", pair.open);
            if !push_compliance_span(rctx, unclosed, msg, Vec::new(), None, run_matches_pack, out) {
                break;
            }
        }
    }
}

fn leading_hws_len(slice: &str) -> Option<usize> {
    let mut len = 0usize;
    for ch in slice.chars() {
        if matches!(ch, ' ' | '\t' | '\u{00A0}' | '\u{202F}') {
            len = len.saturating_add(ch.len_utf8());
        } else {
            break;
        }
    }
    if len > 0 { Some(len) } else { None }
}

fn trailing_hws_start(prefix: &str) -> Option<usize> {
    let mut start = prefix.len();
    for (idx, ch) in prefix.char_indices().rev() {
        if matches!(ch, ' ' | '\t' | '\u{00A0}' | '\u{202F}') {
            start = idx;
        } else {
            break;
        }
    }
    if start < prefix.len() {
        Some(start)
    } else {
        None
    }
}

pub(crate) struct WhitespaceOptions<'a> {
    pub(crate) forbid_multiple_spaces: bool,
    pub(crate) forbid_trailing_spaces: bool,
    pub(crate) forbid_tabs: bool,
    pub(crate) forbid_chars: &'a [char],
    pub(crate) replace_chars: &'a [CharReplacement],
}

pub(crate) fn eval_whitespace<F>(
    rctx: &mut RuleEvalCtx<'_>,
    opts: &WhitespaceOptions<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    if opts.forbid_multiple_spaces && !eval_multiple_spaces(rctx, text, run_matches_pack, out) {
        return;
    }
    if opts.forbid_trailing_spaces
        && let Some(ws_start) = trailing_hws_start(text)
        && !push_compliance_span(
            rctx,
            ws_start..text.len(),
            "Remove trailing whitespace".to_owned(),
            vec![String::new()],
            None,
            run_matches_pack,
            out,
        )
    {
        return;
    }
    if opts.forbid_tabs || !opts.forbid_chars.is_empty() || !opts.replace_chars.is_empty() {
        eval_whitespace_chars(rctx, opts, run_matches_pack, out);
    }
}

fn eval_multiple_spaces<F>(
    rctx: &mut RuleEvalCtx<'_>,
    text: &str,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && rctx.can_emit(out) {
        if bytes.get(idx) == Some(&b' ') {
            let start = idx;
            while bytes.get(idx) == Some(&b' ') {
                idx = idx.saturating_add(1);
            }
            if idx.saturating_sub(start) >= 2
                && !push_compliance_span(
                    rctx,
                    start..idx,
                    "Multiple consecutive spaces".to_owned(),
                    vec![" ".to_owned()],
                    None,
                    run_matches_pack,
                    out,
                )
            {
                return false;
            }
        } else {
            idx = next_char_boundary(text, idx);
        }
    }
    true
}

fn eval_whitespace_chars<F>(
    rctx: &mut RuleEvalCtx<'_>,
    opts: &WhitespaceOptions<'_>,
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
        let end = idx + ch.len_utf8();
        if opts.forbid_tabs && ch == '\t' {
            if !push_compliance_span(
                rctx,
                idx..end,
                "Avoid tab character".to_owned(),
                vec![" ".to_owned()],
                None,
                run_matches_pack,
                out,
            ) {
                break;
            }
            continue;
        }
        if opts.forbid_chars.contains(&ch) {
            let msg = format!("Forbidden character U+{:04X}", ch as u32);
            if !push_compliance_span(
                rctx,
                idx..end,
                msg,
                vec![String::new()],
                None,
                run_matches_pack,
                out,
            ) {
                break;
            }
            continue;
        }
        if let Some(entry) = opts.replace_chars.iter().find(|r| r.from == ch)
            && !push_compliance_span(
                rctx,
                idx..end,
                entry.message.clone(),
                vec![entry.to.clone()],
                None,
                run_matches_pack,
                out,
            )
        {
            break;
        }
    }
}

pub(crate) struct MetricsBounds {
    pub(crate) max_sentence_words: Option<u32>,
    pub(crate) max_paragraph_words: Option<u32>,
    pub(crate) max_paragraph_sentences: Option<u32>,
    pub(crate) max_consecutive_all_caps_words: Option<u32>,
    pub(crate) max_exclamation_marks: Option<u32>,
}

pub(crate) fn eval_paragraph_metrics<F>(
    rctx: &mut RuleEvalCtx<'_>,
    bounds: &MetricsBounds,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    let text = &rctx.ctx.flattened.text;
    let sentences = split_sentence_ranges(text);

    if let Some(max_sw) = bounds.max_sentence_words {
        for range in &sentences {
            if !rctx.can_emit(out) {
                return;
            }
            let count = count_words(&text[range.clone()]);
            if count > max_sw as usize {
                let msg = format!("Sentence has {count} words (max {max_sw})");
                if !push_compliance_span(
                    rctx,
                    range.clone(),
                    msg,
                    Vec::new(),
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return;
                }
            }
        }
    }

    if let Some(max_pw) = bounds.max_paragraph_words {
        let count = count_words(text);
        if count > max_pw as usize && !text.is_empty() {
            let msg = format!("Paragraph has {count} words (max {max_pw})");
            if !push_compliance_span(
                rctx,
                0..text.len(),
                msg,
                Vec::new(),
                None,
                run_matches_pack,
                out,
            ) {
                return;
            }
        }
    }

    if let Some(max_ps) = bounds.max_paragraph_sentences
        && sentences.len() > max_ps as usize
    {
        let msg = format!("Paragraph has {} sentences (max {max_ps})", sentences.len());
        if !push_compliance_span(
            rctx,
            0..text.len(),
            msg,
            Vec::new(),
            None,
            run_matches_pack,
            out,
        ) {
            return;
        }
    }

    if let Some(max_caps) = bounds.max_consecutive_all_caps_words
        && !eval_all_caps_runs(rctx, text, max_caps as usize, run_matches_pack, out)
    {
        return;
    }

    if let Some(max_excl) = bounds.max_exclamation_marks {
        let count = text.chars().filter(|&c| c == '!').count();
        if count > max_excl as usize
            && let Some(pos) = text.find('!')
        {
            let msg = format!("Paragraph has {count} exclamation marks (max {max_excl})");
            let _ = push_compliance_span(
                rctx,
                pos..(pos + 1),
                msg,
                Vec::new(),
                None,
                run_matches_pack,
                out,
            );
        }
    }
}

fn eval_all_caps_runs<F>(
    rctx: &mut RuleEvalCtx<'_>,
    text: &str,
    max_caps: usize,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) -> bool
where
    F: FnMut(usize) -> bool,
{
    let mut run_start = 0usize;
    let mut run_end = 0usize;
    let mut run_len = 0usize;

    for (start, word) in text.split_word_bound_indices() {
        if !is_word_token(word) {
            continue;
        }
        if is_all_caps_word(word) {
            if run_len == 0 {
                run_start = start;
            }
            run_end = start + word.len();
            run_len = run_len.saturating_add(1);
        } else {
            if run_len >= max_caps && max_caps > 0 {
                let msg = format!("Avoid {run_len} consecutive ALL-CAPS words");
                if !push_compliance_span(
                    rctx,
                    run_start..run_end,
                    msg,
                    Vec::new(),
                    None,
                    run_matches_pack,
                    out,
                ) {
                    return false;
                }
            }
            run_len = 0;
        }
    }
    if run_len >= max_caps && max_caps > 0 {
        let msg = format!("Avoid {run_len} consecutive ALL-CAPS words");
        return push_compliance_span(
            rctx,
            run_start..run_end,
            msg,
            Vec::new(),
            None,
            run_matches_pack,
            out,
        );
    }
    true
}

fn is_all_caps_word(word: &str) -> bool {
    let mut alpha_count = 0usize;
    for ch in word.chars() {
        if ch.is_alphabetic() {
            if !ch.is_uppercase() {
                return false;
            }
            alpha_count = alpha_count.saturating_add(1);
        }
    }
    alpha_count >= 2
}

fn count_words(text: &str) -> usize {
    text.unicode_words().count()
}

fn split_sentence_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if matches!(ch, '.' | '!' | '?' | '।' | '。' | '！' | '？') {
            let end = idx + ch.len_utf8();
            let slice = text[start..end].trim();
            if !slice.is_empty() {
                let lead = text[start..end].len() - text[start..end].trim_start().len();
                let trail = text[start..end].len() - text[start..end].trim_end().len();
                out.push((start + lead)..(end - trail));
            }
            start = end;
        }
    }
    if start < text.len() && !text[start..].trim().is_empty() {
        let lead = text[start..].len() - text[start..].trim_start().len();
        let trail = text[start..].len() - text[start..].trim_end().len();
        out.push((start + lead)..(text.len() - trail));
    }
    out
}
