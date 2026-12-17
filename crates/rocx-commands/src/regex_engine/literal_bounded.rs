use super::{
    AssertKind, Ast, CommandError, FindMatchMode, MAX_FIND_PATTERN_BYTES, MAX_REGEX_STEPS_PER_SCAN,
    MAX_REGEX_TOTAL_STEPS, NfaProgram, NfaState, PikeCtx, PikeScratch, RegexSpanMatch, Thread,
};

/// Expands `$0`/`$&`, `$1`–`$9`, `\1`–`\9`, and `$$`/`\\` escapes in `template`.
#[must_use]
pub fn expand_replacement_template(
    template: &str,
    mode: FindMatchMode,
    haystack: &str,
    hit: &RegexSpanMatch,
) -> String {
    if mode == FindMatchMode::Literal {
        return template.to_owned();
    }
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '$' => expand_dollar_escape(&mut chars, haystack, hit, &mut out),
            '\\' => expand_backslash_escape(&mut chars, haystack, hit, &mut out),
            other => out.push(other),
        }
    }
    out
}

pub(super) fn expand_dollar_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    haystack: &str,
    hit: &RegexSpanMatch,
    out: &mut String,
) {
    match chars.peek().copied() {
        Some('$') => {
            chars.next();
            out.push('$');
        }
        Some('&' | '0') => {
            chars.next();
            push_span_slice(haystack, hit.group(0), out);
        }
        Some(d @ '1'..='9') => {
            chars.next();
            let idx = (d as usize) - ('0' as usize);
            push_span_slice(haystack, hit.group(idx), out);
        }
        _ => out.push('$'),
    }
}

pub(super) fn expand_backslash_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    haystack: &str,
    hit: &RegexSpanMatch,
    out: &mut String,
) {
    match chars.peek().copied() {
        Some('\\') => {
            chars.next();
            out.push('\\');
        }
        Some(d @ '1'..='9') => {
            chars.next();
            let idx = (d as usize) - ('0' as usize);
            push_span_slice(haystack, hit.group(idx), out);
        }
        _ => out.push('\\'),
    }
}

pub(super) fn push_span_slice(haystack: &str, span: Option<(usize, usize)>, out: &mut String) {
    if let Some((start, end)) = span
        && let Some(slice) = haystack.get(start..end)
    {
        out.push_str(slice);
    }
}

pub(super) fn validate_pattern_bounds(pattern: &str) -> Result<(), CommandError> {
    if pattern.is_empty() {
        return Err(CommandError::BadRequest(
            "search pattern cannot be empty".to_owned(),
        ));
    }
    if pattern.len() > MAX_FIND_PATTERN_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "search pattern length {} exceeds {MAX_FIND_PATTERN_BYTES} bytes",
            pattern.len()
        )));
    }
    Ok(())
}

pub(super) fn total_step_budget_error() -> CommandError {
    CommandError::BadRequest(format!(
        "regex search exceeded total step budget ({MAX_REGEX_TOTAL_STEPS})"
    ))
}

pub(super) fn scan_step_budget_error() -> CommandError {
    CommandError::BadRequest(format!(
        "regex scan exceeded per-scan step budget ({MAX_REGEX_STEPS_PER_SCAN})"
    ))
}

pub(super) fn bump_step(
    scan_steps: &mut usize,
    total_steps: &mut usize,
) -> Result<(), CommandError> {
    *scan_steps = scan_steps.saturating_add(1);
    *total_steps = total_steps.saturating_add(1);
    if *scan_steps > MAX_REGEX_STEPS_PER_SCAN {
        return Err(scan_step_budget_error());
    }
    if *total_steps > MAX_REGEX_TOTAL_STEPS {
        return Err(total_step_budget_error());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Unicode scalar folding, predicates, and boundary helpers
// ---------------------------------------------------------------------------

pub(super) fn single_lower(c: char) -> Option<char> {
    let mut it = c.to_lowercase();
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

pub(super) fn single_upper(c: char) -> Option<char> {
    let mut it = c.to_uppercase();
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

pub(super) fn chars_match(expected: char, actual: char, match_case: bool) -> bool {
    if expected == actual {
        return true;
    }
    if match_case {
        return false;
    }
    if let (Some(a), Some(b)) = (single_lower(expected), single_lower(actual))
        && a == b
    {
        return true;
    }
    if let (Some(a), Some(b)) = (single_upper(expected), single_upper(actual))
        && a == b
    {
        return true;
    }
    false
}

pub(super) fn range_matches(lo: char, hi: char, ch: char, match_case: bool) -> bool {
    if ch >= lo && ch <= hi {
        return true;
    }
    if match_case {
        return false;
    }
    if let Some(lc) = single_lower(ch)
        && lc >= lo
        && lc <= hi
    {
        return true;
    }
    if let Some(uc) = single_upper(ch)
        && uc >= lo
        && uc <= hi
    {
        return true;
    }
    false
}

pub(super) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(super) fn prev_char_at(haystack: &str, pos: usize) -> Option<char> {
    haystack.get(..pos)?.chars().next_back()
}

pub(super) fn next_char_at(haystack: &str, pos: usize) -> Option<char> {
    haystack.get(pos..)?.chars().next()
}

pub(super) fn next_scalar_pos(haystack: &str, pos: usize) -> usize {
    next_char_at(haystack, pos).map_or(haystack.len(), |c| pos + c.len_utf8())
}

pub(super) fn eval_assertion(kind: AssertKind, haystack: &str, pos: usize) -> bool {
    match kind {
        AssertKind::StartOfText => pos == 0,
        AssertKind::EndOfText => pos == haystack.len(),
        AssertKind::WordBoundary => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            prev_w != next_w
        }
        AssertKind::NonWordBoundary => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            prev_w == next_w
        }
        AssertKind::WordStart => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            !prev_w && next_w
        }
        AssertKind::WordEnd => {
            let prev_w = prev_char_at(haystack, pos).is_some_and(is_word_char);
            let next_w = next_char_at(haystack, pos).is_some_and(is_word_char);
            prev_w && !next_w
        }
    }
}

pub(super) fn compact_concat(mut seq: Vec<Ast>) -> Ast {
    match seq.len() {
        0 => Ast::Empty,
        1 => seq.remove(0),
        _ => Ast::Concat(seq),
    }
}

pub(super) fn find_nfa_bounded(
    nfa: &NfaProgram,
    match_case: bool,
    haystack: &str,
    max_matches: usize,
    total_steps: &mut usize,
) -> Result<(Vec<RegexSpanMatch>, bool), CommandError> {
    let mut scratch = PikeScratch::new(nfa.states.len());
    let mut matches = Vec::new();
    let mut cursor = 0usize;

    loop {
        let Some(hit) =
            find_next_nfa_at(nfa, match_case, haystack, cursor, &mut scratch, total_steps)?
        else {
            return Ok((matches, false));
        };
        if matches.len() >= max_matches {
            return Ok((matches, true));
        }
        let is_empty = hit.start == hit.end;
        let match_end = hit.end;
        matches.push(hit);
        if is_empty {
            if match_end >= haystack.len() {
                return Ok((matches, false));
            }
            cursor = next_scalar_pos(haystack, match_end);
        } else {
            cursor = match_end;
        }
    }
}

pub(super) fn find_next_nfa_at(
    nfa: &NfaProgram,
    match_case: bool,
    haystack: &str,
    search_start: usize,
    scratch: &mut PikeScratch,
    total_steps: &mut usize,
) -> Result<Option<RegexSpanMatch>, CommandError> {
    scratch.clist.clear();
    scratch
        .clist
        .push(Thread::new(nfa.start_state, search_start));
    let mut ctx = PikeCtx {
        nfa,
        match_case,
        haystack,
        best_match: None,
        total_steps,
    };

    if let Some(tail) = haystack.get(search_start..) {
        for (rel_pos, ch) in tail.char_indices() {
            let pos = search_start + rel_pos;
            step_pike_position(&mut ctx, pos, Some(ch), scratch)?;
            if scratch.clist.is_empty() {
                return Ok(ctx.best_match);
            }
        }
    }
    step_pike_position(&mut ctx, haystack.len(), None, scratch)?;
    Ok(ctx.best_match)
}

pub(super) fn step_pike_position(
    ctx: &mut PikeCtx<'_>,
    pos: usize,
    current_char: Option<char>,
    scratch: &mut PikeScratch,
) -> Result<(), CommandError> {
    expand_epsilon(ctx.nfa, ctx.haystack, pos, scratch, ctx.total_steps)?;
    scratch.nlist.clear();
    for thread in &scratch.ready {
        bump_step(&mut scratch.scan_steps, ctx.total_steps)?;
        match &ctx.nfa.states[thread.state] {
            NfaState::Match => {
                ctx.best_match = Some(thread.to_match(pos, ctx.nfa.group_count));
                break;
            }
            NfaState::Char { pred, out }
                if current_char.is_some_and(|ch| pred.matches(ch, ctx.match_case)) =>
            {
                let mut next = *thread;
                next.state = *out;
                scratch.nlist.push(next);
            }
            NfaState::SkipAny { out } if current_char.is_some() => {
                let mut next = *thread;
                next.state = *out;
                scratch.nlist.push(next);
            }
            _ => {}
        }
    }
    scratch.clist.clear();
    std::mem::swap(&mut scratch.clist, &mut scratch.nlist);
    Ok(())
}

pub(super) fn expand_epsilon(
    nfa: &NfaProgram,
    haystack: &str,
    pos: usize,
    scratch: &mut PikeScratch,
    total_steps: &mut usize,
) -> Result<(), CommandError> {
    let stamp = scratch.next_stamp();
    scratch.ready.clear();
    for i in 0..scratch.clist.len() {
        let thread = scratch.clist[i];
        scratch.stack.push(thread);
        while let Some(cur) = scratch.stack.pop() {
            bump_step(&mut scratch.scan_steps, total_steps)?;
            if scratch.visited_stamp[cur.state] == stamp {
                continue;
            }
            scratch.visited_stamp[cur.state] = stamp;
            dispatch_epsilon_state(nfa, haystack, pos, cur, scratch);
        }
    }
    Ok(())
}

pub(super) fn dispatch_epsilon_state(
    nfa: &NfaProgram,
    haystack: &str,
    pos: usize,
    mut cur: Thread,
    scratch: &mut PikeScratch,
) {
    match nfa.states[cur.state] {
        NfaState::Match | NfaState::Char { .. } | NfaState::SkipAny { .. } => {
            scratch.ready.push(cur);
        }
        NfaState::StartMatch { out } => {
            cur.match_start = pos;
            cur.cap_start_mask = 0;
            cur.cap_end_mask = 0;
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::Jump { out } => {
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::Split { primary, secondary } => {
            let mut low = cur;
            low.state = secondary;
            cur.state = primary;
            scratch.stack.push(low);
            scratch.stack.push(cur);
        }
        NfaState::SaveStart { group, out } => {
            cur.cap_starts[group] = pos;
            cur.cap_start_mask |= 1u16 << group;
            cur.cap_end_mask &= !(1u16 << group);
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::SaveEnd { group, out } => {
            if (cur.cap_start_mask & (1u16 << group)) != 0 {
                cur.cap_ends[group] = pos;
                cur.cap_end_mask |= 1u16 << group;
            }
            cur.state = out;
            scratch.stack.push(cur);
        }
        NfaState::Assert { kind, out } => {
            if eval_assertion(kind, haystack, pos) {
                cur.state = out;
                scratch.stack.push(cur);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Literal Fast Path (Bounded)
// ---------------------------------------------------------------------------

pub(super) fn find_literal_bounded(
    raw: &str,
    pattern_chars: &[char],
    match_case: bool,
    haystack: &str,
    max_matches: usize,
    total_steps: &mut usize,
) -> Result<(Vec<RegexSpanMatch>, bool), CommandError> {
    let mut scan_steps = 0usize;
    let mut matches = Vec::new();
    let mut cursor = 0usize;
    if match_case {
        while let Some(rel) = haystack.get(cursor..).and_then(|s| s.find(raw)) {
            bump_step(&mut scan_steps, total_steps)?;
            let start = cursor + rel;
            let end = start + raw.len();
            if matches.len() >= max_matches {
                return Ok((matches, true));
            }
            matches.push(RegexSpanMatch {
                start,
                end,
                captures: Vec::new(),
            });
            cursor = end;
        }
        return Ok((matches, false));
    }
    while cursor < haystack.len() {
        bump_step(&mut scan_steps, total_steps)?;
        if let Some(end) = literal_match_ci_at(
            haystack,
            cursor,
            pattern_chars,
            &mut scan_steps,
            total_steps,
        )? {
            if matches.len() >= max_matches {
                return Ok((matches, true));
            }
            matches.push(RegexSpanMatch {
                start: cursor,
                end,
                captures: Vec::new(),
            });
            cursor = end;
        } else {
            cursor = next_scalar_pos(haystack, cursor);
        }
    }
    Ok((matches, false))
}

pub(super) fn literal_match_ci_at(
    haystack: &str,
    start: usize,
    pattern_chars: &[char],
    scan_steps: &mut usize,
    total_steps: &mut usize,
) -> Result<Option<usize>, CommandError> {
    let mut pos = start;
    for &expected in pattern_chars {
        bump_step(scan_steps, total_steps)?;
        let Some(actual) = next_char_at(haystack, pos) else {
            return Ok(None);
        };
        if !chars_match(expected, actual, false) {
            return Ok(None);
        }
        pos += actual.len_utf8();
    }
    Ok(Some(pos))
}
