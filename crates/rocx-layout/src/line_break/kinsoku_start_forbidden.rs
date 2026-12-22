use super::{
    BreakOpportunity, CjkLocale, CompatibilityRule, ConsumedLineStep, LayoutError, LineAtom,
    LineBuildCtx, ResolvedParagraphStyle, ResolvedRunStyle, Script, SplitTextOutcome, TextAtom,
    TrimmedWidthAcc, UnicodeScript, VerticalLayoutMode, cjk_boundary_gap, effective_run_font_size,
    initial_line0_cursor_offset, is_ea_opening_punct, is_ea_overflow_punct, is_east_asian_script,
    is_mid_hangul_word_break, linebreaks, measure_text_advance, note_ref_run_style,
    note_separator_rule_width, resolve_note_ref_label,
};

pub(super) fn is_cjk_kinsoku_candidate_char(ch: char) -> bool {
    is_east_asian_script(ch.script())
        || is_ea_overflow_punct(ch)
        || is_ea_opening_punct(ch)
        || matches!(
            ch,
            'ー' | 'ｰ'
                | 'ゝ'
                | 'ゞ'
                | 'ヽ'
                | 'ヾ'
                | '々'
                | '〻'
                | '￥'
                | '＄'
                | '₩'
                | '￦'
                | '〒'
                | '＃'
        )
}

pub(crate) fn is_overflow_punct_enabled(ctx: &LineBuildCtx<'_>) -> bool {
    let word97 = ctx
        .compat
        .applies(CompatibilityRule::UseWord97LineBreakRules);
    ctx.para_style.overflow_punct()
        && !ctx
            .compat
            .applies(CompatibilityRule::DoNotWrapTextWithPunct)
        && !word97
}

pub(super) fn is_asian_break_rules_active(ctx: &LineBuildCtx<'_>) -> bool {
    let word97 = ctx
        .compat
        .applies(CompatibilityRule::UseWord97LineBreakRules);
    ctx.compat.applies(CompatibilityRule::UseAsianBreakRules)
        || (ctx.para_style.kinsoku() && !word97)
}

pub(crate) fn resolve_run_cjk_locale<'a>(
    style: &'a ResolvedRunStyle,
    para_style: &'a ResolvedParagraphStyle,
    doc_ea_lang: Option<&'a str>,
    ch_hint: Option<char>,
) -> (CjkLocale, Option<&'a str>) {
    let raw_tag = style
        .lang_east_asia()
        .or_else(|| {
            style
                .lang
                .as_deref()
                .filter(|t| CjkLocale::from_lang_tag(t).is_some())
        })
        .or_else(|| para_style.default_run_style.lang_east_asia())
        .or_else(|| {
            para_style
                .default_run_style
                .lang
                .as_deref()
                .filter(|t| CjkLocale::from_lang_tag(t).is_some())
        })
        .or(doc_ea_lang);
    if let Some(tag) = raw_tag
        && let Some(loc) = CjkLocale::from_lang_tag(tag)
    {
        return (loc, Some(tag));
    }
    let fallback = match ch_hint.map(|ch| ch.script()) {
        Some(Script::Hiragana | Script::Katakana) => CjkLocale::JaJp,
        Some(Script::Hangul) => CjkLocale::KoKr,
        _ => CjkLocale::Generic,
    };
    (fallback, raw_tag)
}

pub(super) fn is_default_kinsoku_start_forbidden(ch: char, locale: CjkLocale) -> bool {
    if matches!(
        ch,
        '。' | '、'
            | '，'
            | '．'
            | '」'
            | '』'
            | '）'
            | '】'
            | '〉'
            | '》'
            | '〕'
            | '｝'
            | '］'
            | '！'
            | '？'
            | '：'
            | '；'
            | '・'
            | '’'
            | '”'
            | '…'
            | '‥'
            | '〜'
            | '～'
            | '％'
            | '‰'
            | '°'
            | '′'
            | '″'
            | '℃'
    ) {
        return true;
    }
    match locale {
        CjkLocale::JaJp | CjkLocale::Generic => matches!(
            ch,
            'ー' | 'ｰ'
                | '･'
                | 'ゝ'
                | 'ゞ'
                | 'ヽ'
                | 'ヾ'
                | '々'
                | '〻'
                | 'ぁ'
                | 'ぃ'
                | 'ぅ'
                | 'ぇ'
                | 'ぉ'
                | 'っ'
                | 'ゃ'
                | 'ゅ'
                | 'ょ'
                | 'ゎ'
                | 'ゕ'
                | 'ゖ'
                | 'ァ'
                | 'ィ'
                | 'ゥ'
                | 'ェ'
                | 'ォ'
                | 'ッ'
                | 'ャ'
                | 'ュ'
                | 'ョ'
                | 'ヮ'
                | 'ヵ'
                | 'ヶ'
                | '〙'
                | '〗'
                | '»'
                | '›'
                | '｠'
                | '‐'
        ),
        CjkLocale::ZhCn => matches!(ch, '·' | '—'),
        CjkLocale::ZhTw => matches!(
            ch,
            '·' | '—'
                | '︶'
                | '︸'
                | '︹'
                | '︺'
                | '︿'
                | '﹀'
                | '︽'
                | '︾'
                | '﹁'
                | '﹂'
                | '﹃'
                | '﹄'
        ),
        CjkLocale::KoKr => matches!(ch, '·'),
    }
}

pub(super) fn is_default_kinsoku_end_forbidden(ch: char, locale: CjkLocale) -> bool {
    if matches!(
        ch,
        '「' | '『' | '（' | '【' | '〈' | '《' | '〔' | '｛' | '［' | '‘' | '“'
    ) {
        return true;
    }
    match locale {
        CjkLocale::JaJp | CjkLocale::Generic => {
            matches!(
                ch,
                '〘' | '〖' | '«' | '‹' | '｟' | '〝' | '￥' | '＄' | '£' | '€' | '〒' | '＃'
            )
        }
        CjkLocale::ZhCn => matches!(ch, '￥' | '＄' | '£' | '€' | '№'),
        CjkLocale::ZhTw => matches!(
            ch,
            '︵' | '︷' | '︹' | '︿' | '︽' | '﹁' | '﹃' | '￥' | '＄' | '£' | '€'
        ),
        CjkLocale::KoKr => matches!(ch, '₩' | '￦' | '￥' | '＄' | '£' | '€'),
    }
}

pub(crate) fn is_kinsoku_break_forbidden(
    ctx: &LineBuildCtx<'_>,
    prev_ch: char,
    prev_style: &ResolvedRunStyle,
    next_ch: char,
    next_style: &ResolvedRunStyle,
) -> bool {
    if !is_asian_break_rules_active(ctx) {
        return false;
    }
    let (end_loc, end_tag) = resolve_run_cjk_locale(
        prev_style,
        ctx.para_style,
        ctx.default_ea_lang,
        Some(prev_ch),
    );
    let end_forbid = if let Some(custom) = ctx
        .kinsoku_settings
        .end_forbidden_override(end_loc, end_tag)
    {
        custom.contains(prev_ch)
    } else {
        is_default_kinsoku_end_forbidden(prev_ch, end_loc)
    };
    if end_forbid {
        return true;
    }
    let (start_loc, start_tag) = resolve_run_cjk_locale(
        next_style,
        ctx.para_style,
        ctx.default_ea_lang,
        Some(next_ch),
    );
    if let Some(custom) = ctx
        .kinsoku_settings
        .start_forbidden_override(start_loc, start_tag)
    {
        custom.contains(next_ch)
    } else {
        is_default_kinsoku_start_forbidden(next_ch, start_loc)
    }
}

pub(crate) fn collect_text_break_candidates<'a>(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style_at_byte: impl Fn(usize) -> &'a ResolvedRunStyle,
) -> Vec<usize> {
    let word97 = ctx
        .compat
        .applies(CompatibilityRule::UseWord97LineBreakRules);
    let word_wrap = ctx.para_style.word_wrap() && !word97;
    let asian_rules = is_asian_break_rules_active(ctx);
    let mut out = Vec::new();
    for (byte_idx, kind) in linebreaks(text) {
        if byte_idx == 0 || byte_idx >= text.len() {
            continue;
        }
        if kind == BreakOpportunity::Mandatory && text[..byte_idx].ends_with('\n') {
            continue;
        }
        if word_wrap && is_mid_hangul_word_break(text, byte_idx) {
            continue;
        }
        let Some(prev_ch) = text[..byte_idx].chars().next_back() else {
            continue;
        };
        let Some(next_ch) = text[byte_idx..].chars().next() else {
            continue;
        };
        let prev_style = style_at_byte(byte_idx.saturating_sub(1));
        let next_style = style_at_byte(byte_idx);
        if is_kinsoku_break_forbidden(ctx, prev_ch, prev_style, next_ch, next_style) {
            continue;
        }
        out.push(byte_idx);
    }
    let has_override = !ctx.kinsoku_settings.no_line_breaks_before.is_empty()
        || !ctx.kinsoku_settings.no_line_breaks_after.is_empty();
    if !asian_rules || has_override {
        for (byte_idx, next_ch) in text.char_indices().skip(1) {
            let Some(prev_ch) = text[..byte_idx].chars().next_back() else {
                continue;
            };
            if !(is_cjk_kinsoku_candidate_char(prev_ch) && is_cjk_kinsoku_candidate_char(next_ch)) {
                continue;
            }
            if word_wrap && is_mid_hangul_word_break(text, byte_idx) {
                continue;
            }
            let prev_style = style_at_byte(byte_idx.saturating_sub(1));
            let next_style = style_at_byte(byte_idx);
            if !is_kinsoku_break_forbidden(ctx, prev_ch, prev_style, next_ch, next_style)
                && let Err(pos) = out.binary_search(&byte_idx)
            {
                out.insert(pos, byte_idx);
            }
        }
    }
    out
}

pub(super) fn next_immediate_text_atom(atoms: &[LineAtom]) -> Option<&TextAtom> {
    next_immediate_text_atom_with_idx(atoms).map(|(_, t)| t)
}

fn next_immediate_text_atom_with_idx(atoms: &[LineAtom]) -> Option<(usize, &TextAtom)> {
    for (idx, atom) in atoms.iter().enumerate() {
        match atom {
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => continue,
            LineAtom::Text(nt) if nt.text.is_empty() => continue,
            LineAtom::Text(nt) => return Some((idx, nt)),
            _ => return None,
        }
    }
    None
}

pub(super) fn resolve_line_top_punct_bonus(
    ctx: &LineBuildCtx<'_>,
    line_idx: usize,
    cur: &[LineAtom],
    txt: &TextAtom,
) -> Result<f64, LayoutError> {
    let has_marker_prefix = line_idx == 0
        && ctx
            .marker
            .is_some_and(|m| !m.marker_text.is_empty() || m.pic_bullet.is_some());
    if has_marker_prefix
        || cur.iter().any(atom_has_visible_width)
        || !ctx.para_style.top_line_punct()
        || ctx.para_style.bidi()
        || ctx.vertical_mode != VerticalLayoutMode::Horizontal
    {
        return Ok(0.0);
    }
    if let Some(first_ch) = txt.text.chars().next()
        && is_ea_opening_punct(first_ch)
    {
        let mut buf = [0u8; 4];
        let adv = measure_text_advance(ctx, first_ch.encode_utf8(&mut buf), &txt.style)?;
        return Ok((adv * 0.5).max(0.0));
    }
    Ok(0.0)
}

pub(super) fn atom_has_visible_width(atom: &LineAtom) -> bool {
    match atom {
        LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => false,
        LineAtom::Text(t) => !t.text.is_empty(),
        _ => true,
    }
}

pub(super) fn atom_fits_with_overflow_punct(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    cur_used_w: f64,
    fit_w: f64,
    avail: f64,
) -> Result<bool, LayoutError> {
    if !is_overflow_punct_enabled(ctx) {
        return Ok(false);
    }
    let trimmed = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) {
        txt.text.as_str()
    } else {
        txt.text.trim_end_matches(' ')
    };
    let Some(last_ch) = trimmed.chars().next_back() else {
        return Ok(false);
    };
    if !is_ea_overflow_punct(last_ch) {
        return Ok(false);
    }
    let prefix = &trimmed[..trimmed.len() - last_ch.len_utf8()];
    let prefix_w = measure_text_advance(ctx, prefix, &txt.style)?;
    let punct_w = (fit_w - prefix_w).max(0.0);
    let max_hang = f64::from(effective_run_font_size(&txt.style)) * 1.05;
    Ok(cur_used_w + prefix_w <= avail + 1e-6 && punct_w <= max_hang + 1e-6)
}

pub(super) fn apply_split_outcome(
    work: &mut [LineAtom],
    atom_idx: &mut usize,
    mut cur: Vec<LineAtom>,
    split: SplitTextOutcome,
) -> Result<ConsumedLineStep, LayoutError> {
    let ended_with_hyphen = split.synthetic_hyphen.is_some();
    if let Some(head) = split.head {
        cur.push(LineAtom::Text(head));
    }
    if let Some(syn_hyphen) = split.synthetic_hyphen {
        cur.push(LineAtom::Text(syn_hyphen));
    }
    let replaced_atom = if let Some(tail) = split.tail
        && !tail.text.is_empty()
    {
        let orig = std::mem::replace(&mut work[*atom_idx], LineAtom::Text(tail));
        Some((*atom_idx, orig))
    } else {
        *atom_idx += 1;
        None
    };
    Ok(ConsumedLineStep {
        atoms: cur,
        ended_manual: false,
        ended_page: false,
        ended_with_hyphen,
        had_emergency_break: split.had_emergency_break,
        replaced_atom,
    })
}

fn continues_latin_token(left: char, right: char) -> bool {
    if left.is_whitespace() || right.is_whitespace() {
        return false;
    }
    (left.is_ascii_uppercase() && right.is_ascii_uppercase())
        || matches!(right, ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '’' | '—')
        || matches!(left, '(' | '[' | '‘' | '—')
}

#[cfg(test)]
#[test]
fn styling_changes_do_not_split_words_or_attached_punctuation() {
    for pair in [('A', 'P'), ('n', ','), ('(', 'T'), ('e', '—')] {
        assert!(continues_latin_token(pair.0, pair.1));
    }
    assert!(!continues_latin_token(' ', 'A'));
    assert!(!continues_latin_token('A', ' '));
    assert!(!continues_latin_token('-', 'x'));
}

fn is_cross_atom_break_forbidden(
    ctx: &LineBuildCtx<'_>,
    prev_text: &str,
    prev_style: &ResolvedRunStyle,
    next_text: &str,
    next_style: &ResolvedRunStyle,
) -> bool {
    let Some(last_ch) = prev_text.chars().next_back() else {
        return false;
    };
    let Some(next_ch) = next_text.chars().next() else {
        return false;
    };
    if continues_latin_token(last_ch, next_ch) {
        return true;
    }
    if is_asian_break_rules_active(ctx)
        && is_kinsoku_break_forbidden(ctx, last_ch, prev_style, next_ch, next_style)
    {
        return true;
    }
    if last_ch.is_whitespace() || next_ch.is_whitespace() {
        return false;
    }
    if !is_asian_break_rules_active(ctx)
        && is_cjk_kinsoku_candidate_char(last_ch)
        && is_cjk_kinsoku_candidate_char(next_ch)
        && !is_kinsoku_break_forbidden(ctx, last_ch, prev_style, next_ch, next_style)
    {
        return false;
    }
    let left_start = prev_text
        .char_indices()
        .rev()
        .nth(3)
        .map_or(0, |(idx, _)| idx);
    let left = &prev_text[left_start..];
    let right_end = next_text
        .char_indices()
        .nth(4)
        .map_or(next_text.len(), |(idx, _)| idx);
    let right = &next_text[..right_end];
    let boundary = left.len();
    let mut joined = String::with_capacity(boundary + right.len());
    joined.push_str(left);
    joined.push_str(right);
    if !linebreaks(&joined).any(|(b, _)| b == boundary) {
        return true;
    }
    let word97 = ctx
        .compat
        .applies(CompatibilityRule::UseWord97LineBreakRules);
    ctx.para_style.word_wrap() && !word97 && is_mid_hangul_word_break(&joined, boundary)
}

pub(super) fn peek_cross_atom_kinsoku_split(
    ctx: &LineBuildCtx<'_>,
    work: &[LineAtom],
    atom_idx: usize,
    txt: &TextAtom,
    (used_before, fit_w, avail): (f64, f64, f64),
    cur_has_visible: bool,
    prev_text_end: Option<&(char, ResolvedRunStyle)>,
) -> Result<Option<SplitTextOutcome>, LayoutError> {
    if txt.text.is_empty() {
        return Ok(None);
    }
    let wrap_trail = ctx.compat.applies(CompatibilityRule::WrapTrailSpaces);
    let mut chain_w = 0.0;
    let mut prev_t: &TextAtom = txt;
    let mut scan_idx = atom_idx + 1;
    let mut glued_steps = 0usize;
    let mut fits_glued = true;

    while glued_steps < 8 {
        let Some((rel_next, next_txt)) = next_immediate_text_atom_with_idx(&work[scan_idx..])
        else {
            break;
        };
        if !is_cross_atom_break_forbidden(
            ctx,
            &prev_t.text,
            &prev_t.style,
            &next_txt.text,
            &next_txt.style,
        ) {
            break;
        }
        let Some(last_ch) = prev_t.text.chars().next_back() else {
            break;
        };
        let Some(next_ch) = next_txt.text.chars().next() else {
            break;
        };
        let gap = cjk_boundary_gap(
            last_ch,
            &prev_t.style,
            next_ch,
            &next_txt.style,
            ctx.para_style,
            ctx.compat,
            ctx.char_grid.grid_type,
        );
        let next_cands = collect_text_break_candidates(ctx, &next_txt.text, |_| &next_txt.style);
        let next_first_end = next_cands.first().copied().unwrap_or(next_txt.text.len());
        let next_first_raw = &next_txt.text[..next_first_end];
        let next_first_slice = if wrap_trail {
            next_first_raw
        } else {
            next_first_raw.trim_end_matches(' ')
        };
        let next_first_w = measure_text_advance(ctx, next_first_slice, &next_txt.style)?;
        let candidate_used = used_before + fit_w + chain_w + gap;
        let next_fits = candidate_used + next_first_w <= avail + 1e-6
            || (next_first_end == next_txt.text.len()
                && atom_fits_with_overflow_punct(
                    ctx,
                    next_txt,
                    candidate_used,
                    next_first_w,
                    avail,
                )?);
        if !next_fits {
            fits_glued = false;
            break;
        }
        if !next_cands.is_empty() {
            break;
        }
        let next_full_w = measure_text_advance(ctx, &next_txt.text, &next_txt.style)?;
        chain_w += gap + next_full_w;
        prev_t = next_txt;
        scan_idx += rel_next + 1;
        glued_steps += 1;
    }

    if fits_glued {
        return Ok(None);
    }

    let cur_cands = collect_text_break_candidates(ctx, &txt.text, |_| &txt.style);
    if let Some(split_at) = cur_cands.last().copied() {
        let head_str = &txt.text[..split_at];
        let tail_str = &txt.text[split_at..];
        let head_u16 = head_str.encode_utf16().count() as u32;
        let tail_u16 = tail_str.encode_utf16().count() as u32;
        return Ok(Some(SplitTextOutcome {
            head: Some(TextAtom {
                node_id: txt.node_id,
                text: head_str.to_owned(),
                utf16_start: txt.utf16_start,
                utf16_len: head_u16.min(txt.utf16_len),
                style: txt.style.clone(),
                hyperlink: txt.hyperlink.clone(),
                kind: txt.kind,
                revision_decoration: txt.revision_decoration,
            }),
            synthetic_hyphen: None,
            tail: Some(TextAtom {
                node_id: txt.node_id,
                text: tail_str.to_owned(),
                utf16_start: txt.utf16_start.saturating_add(head_u16),
                utf16_len: tail_u16,
                style: txt.style.clone(),
                hyperlink: txt.hyperlink.clone(),
                kind: txt.kind,
                revision_decoration: txt.revision_decoration,
            }),
            had_emergency_break: false,
        }));
    }

    if cur_has_visible {
        let can_break_before = match prev_text_end {
            None => true,
            Some((pc, ps)) => {
                let mut buf = [0u8; 4];
                !is_cross_atom_break_forbidden(
                    ctx,
                    pc.encode_utf8(&mut buf),
                    ps,
                    &txt.text,
                    &txt.style,
                )
            }
        };
        if can_break_before {
            return Ok(Some(SplitTextOutcome {
                head: None,
                synthetic_hyphen: None,
                tail: Some(txt.clone()),
                had_emergency_break: false,
            }));
        }
    }

    Ok(None)
}

pub(super) fn scan_linebreaks_for_split(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    remaining_w: f64,
) -> Result<(Option<usize>, Option<usize>), LayoutError> {
    let mut best_fit: Option<usize> = None;
    let mut whole_word = None;
    let mut overflow_end: Option<usize> = None;
    let wrap_trail = ctx.compat.applies(CompatibilityRule::WrapTrailSpaces);
    let allow_hang = is_overflow_punct_enabled(ctx);
    let max_hang_w = f64::from(effective_run_font_size(&txt.style)) * 1.05;

    for byte_idx in collect_text_break_candidates(ctx, &txt.text, |_| &txt.style) {
        let cand = if wrap_trail {
            &txt.text[..byte_idx]
        } else {
            txt.text[..byte_idx].trim_end_matches(' ')
        };
        let w = measure_text_advance(ctx, cand, &txt.style)?;
        let fits = if w <= remaining_w + 1e-6 {
            true
        } else if allow_hang
            && let Some(last_ch) = cand.chars().next_back()
            && is_ea_overflow_punct(last_ch)
        {
            let without_last = &cand[..cand.len() - last_ch.len_utf8()];
            let w_before = measure_text_advance(ctx, without_last, &txt.style)?;
            let punct_w = (w - w_before).max(0.0);
            w_before <= remaining_w + 1e-6 && punct_w <= max_hang_w + 1e-6
        } else {
            false
        };
        if fits {
            best_fit = Some(byte_idx);
            if txt.text[..byte_idx].ends_with(' ')
                && !cand
                    .trim_end()
                    .ends_with(['-', '/', '\u{2013}', '\u{2014}', '(', '[', '‘', '“'])
                && !txt.text[byte_idx..].starts_with([',', '.', ';', ':', ')', ']', '’', '”', '—'])
            {
                whole_word = best_fit;
            }
        } else {
            overflow_end = Some(byte_idx);
            break;
        }
    }
    if ctx.para_style.suppress_auto_hyphens()
        && let Some(end) = best_fit
        && should_prefer_whole_word_break(&txt.text, end)
    {
        // Prefer a whole word when a reflowed line would split a token or end
        // with an ambiguous separator. Retain the normal fallback when no space fits.
        best_fit = whole_word.or(best_fit);
    }
    Ok((best_fit, overflow_end))
}

pub(super) fn should_prefer_whole_word_break(text: &str, end: usize) -> bool {
    if text[..end]
        .trim_end()
        .ends_with(['-', '/', '\u{2013}', '\u{2014}', '(', '[', '‘', '“'])
    {
        return true;
    }
    if text[..end].ends_with(' ') {
        return text[end..].starts_with([',', '.', ';', ':', ')', ']', '’', '”', '—']);
    }
    if end >= text.len() {
        return false;
    }
    let (Some(prev), Some(next)) = (text[..end].chars().next_back(), text[end..].chars().next())
    else {
        return false;
    };
    !prev.is_whitespace() && !is_cjk_kinsoku_candidate_char(prev) && !is_cjk_kinsoku_candidate_char(next)
}

pub(super) fn measure_text_spaces_w(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    let count = text.bytes().filter(|&b| b == b' ').count();
    if count == 0 {
        return Ok(0.0);
    }
    Ok(measure_text_advance(ctx, " ", style)? * count as f64)
}

pub(super) fn find_last_non_trailing_space_text_idx(atoms: &[LineAtom]) -> Option<usize> {
    atoms.iter().rposition(
        |atom| matches!(atom, LineAtom::Text(t) if !t.text.trim_end_matches(' ').is_empty()),
    )
}

pub(super) fn accumulate_trimmed_atom_width(
    ctx: &LineBuildCtx<'_>,
    atom: &LineAtom,
    idx: usize,
    last_text_idx: Option<usize>,
    acc: &mut TrimmedWidthAcc,
) -> Result<(), LayoutError> {
    match atom {
        LineAtom::Tab(_) => acc.prev_text_end = None,
        LineAtom::Drawing(d) => {
            acc.w += d.width_pt;
            acc.prev_text_end = None;
        }
        LineAtom::AttachmentCard(c) => {
            acc.w += c.card.rect.width();
            acc.prev_text_end = None;
        }
        LineAtom::Math(m) => {
            acc.w += m.math.rect.width();
            acc.prev_text_end = None;
        }
        LineAtom::Ruby(rb) => {
            acc.w += rb.ruby.inline_width_pt;
            acc.prev_text_end = None;
        }
        LineAtom::OrnamentGroup(og) => {
            acc.w += og.width_pt;
            acc.prev_text_end = None;
        }
        LineAtom::NoteRef(nr) => {
            let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
            if !label.is_empty() {
                acc.w += measure_text_advance(ctx, &label, &note_ref_run_style(nr))?;
            }
            acc.prev_text_end = None;
        }
        LineAtom::NoteSeparator(ns) => {
            acc.w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
            acc.prev_text_end = None;
        }
        LineAtom::Text(t) => accumulate_trimmed_text_atom(ctx, t, idx, last_text_idx, acc)?,
        LineAtom::Hidden(_)
        | LineAtom::SoftHyphen(_)
        | LineAtom::Break(_)
        | LineAtom::BidiControl(_) => {}
    }
    Ok(())
}

pub(super) fn accumulate_trimmed_text_atom(
    ctx: &LineBuildCtx<'_>,
    t: &TextAtom,
    idx: usize,
    last_text_idx: Option<usize>,
    acc: &mut TrimmedWidthAcc,
) -> Result<(), LayoutError> {
    let gap = acc
        .prev_text_end
        .as_ref()
        .and_then(|(pc, ps)| {
            t.text.chars().next().map(|fc| {
                cjk_boundary_gap(
                    *pc,
                    ps,
                    fc,
                    &t.style,
                    ctx.para_style,
                    ctx.compat,
                    ctx.char_grid.grid_type,
                )
            })
        })
        .unwrap_or(0.0);
    let tw = measure_text_advance(ctx, &t.text, &t.style)?;
    let sp_all = measure_text_spaces_w(ctx, &t.text, &t.style)?;
    acc.all_spaces_w += sp_all;
    if Some(idx) == last_text_idx {
        let trimmed = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) {
            t.text.as_str()
        } else {
            t.text.trim_end_matches(' ')
        };
        let tr_w = measure_text_advance(ctx, trimmed, &t.style)?;
        acc.trimmed_w = acc.w + gap + tr_w;
        acc.internal_spaces_w += measure_text_spaces_w(ctx, trimmed, &t.style)?;
    } else if last_text_idx.is_none_or(|li| idx < li) {
        acc.internal_spaces_w += sp_all;
        acc.trimmed_w = acc.w + gap + tw;
    }
    acc.w += gap + tw;
    if let Some(last_ch) = t.text.chars().last() {
        acc.prev_text_end = Some((last_ch, t.style.clone()));
    }
    Ok(())
}

pub(super) fn line_atoms_trimmed_and_spaces_w(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    line_idx: usize,
) -> Result<(f64, f64, f64), LayoutError> {
    let init_w = if line_idx == 0 {
        initial_line0_cursor_offset(ctx)?
    } else {
        0.0
    };
    let last_text_idx = find_last_non_trailing_space_text_idx(atoms);
    let mut acc = TrimmedWidthAcc {
        w: init_w,
        trimmed_w: init_w,
        ..TrimmedWidthAcc::default()
    };
    for (idx, atom) in atoms.iter().enumerate() {
        accumulate_trimmed_atom_width(ctx, atom, idx, last_text_idx, &mut acc)?;
    }
    Ok((acc.trimmed_w, acc.internal_spaces_w, acc.all_spaces_w))
}
