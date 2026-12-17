use super::{
    Arc, ComplexFieldInit, FieldEvalCtx, FieldPreserveFormat, GeneralFieldSwitches, IfPart,
    IfToken, InlineToken, InstrSegment, LazyCondKind, LazyMailMergeInstr,
    MAX_FIELD_EXPANSION_DEPTH, MAX_FIELD_INSTR_LEN, MAX_FIELD_TOKENS, RefEvalState,
    ResolvedInlinePiece, ResolvedRunStyle, RevisionDecoration, SimpleFieldInput,
    append_resolved_text, apply_general_switches_to_text, effective_field_style,
    emit_cached_tokens, emit_zero_width_hidden, eval_compare_condition, is_valid_compare_op,
    parse_general_switches, push_field_result_text_with_style, push_piece_as_token_range,
    resolve_complex_field, resolve_simple_field, split_embedded_compare_op, takes_switch_value,
};

pub(super) fn truncate_utf8_bytes_local(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(super) fn eval_single_instr_segment(
    tokens: &[InlineToken],
    seg: &InstrSegment,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Vec<ResolvedInlinePiece> {
    let mut nested_out = Vec::new();
    match seg {
        InstrSegment::Text(_) => {}
        InstrSegment::Complex {
            begin_id,
            begin_utf16,
            legacy_form,
            begin_style,
            slice_start,
            slice_end,
        } => {
            if depth + 1 < MAX_FIELD_EXPANSION_DEPTH {
                let mut sub_idx = 0usize;
                resolve_complex_field(
                    &tokens[*slice_start..*slice_end],
                    &mut sub_idx,
                    ComplexFieldInit {
                        begin_node_id: *begin_id,
                        begin_utf16_offset: *begin_utf16,
                        legacy_form: legacy_form.as_ref(),
                        begin_style,
                        depth: depth + 1,
                    },
                    ctx,
                    ref_state,
                    &mut nested_out,
                );
            }
        }
        InstrSegment::Simple(tok_idx) => {
            if depth + 1 < MAX_FIELD_EXPANSION_DEPTH
                && let Some(InlineToken::FldSimple {
                    node_id,
                    instr,
                    cached_tokens,
                    utf16_start,
                    cached_utf16_len,
                    style,
                    hyperlink,
                    revision_decoration,
                }) = tokens.get(*tok_idx)
            {
                resolve_simple_field(
                    SimpleFieldInput {
                        node_id: *node_id,
                        instr,
                        cached_tokens,
                        utf16_start: *utf16_start,
                        cached_utf16_len: *cached_utf16_len,
                        style,
                        first_instr_style: None,
                        hyperlink: hyperlink.as_ref(),
                        legacy_form: None,
                        revision_decoration: *revision_decoration,
                    },
                    depth + 1,
                    ctx,
                    ref_state,
                    &mut nested_out,
                );
            }
        }
    }
    nested_out
}

pub(super) fn evaluate_instr_segments(
    tokens: &[InlineToken],
    segments: &[InstrSegment],
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> String {
    let mut out = String::new();
    for seg in segments {
        match seg {
            InstrSegment::Text(t) => out.push_str(t),
            _ => {
                let pieces = eval_single_instr_segment(tokens, seg, depth, ctx, ref_state);
                append_resolved_text(&pieces, &mut out);
            }
        }
        if out.len() >= MAX_FIELD_INSTR_LEN {
            out.truncate(truncate_utf8_bytes_local(&out, MAX_FIELD_INSTR_LEN).len());
            break;
        }
    }
    out
}

pub(super) fn detect_lazy_cond_segments(segments: &[InstrSegment]) -> Option<LazyCondKind> {
    let has_sub = segments.iter().any(|s| !matches!(s, InstrSegment::Text(_)));
    if !has_sub {
        return None;
    }
    let mut head = String::new();
    for seg in segments {
        match seg {
            InstrSegment::Text(t) => {
                head.push_str(t);
                if head.trim_start().len() >= 8 {
                    break;
                }
            }
            _ => break,
        }
    }
    let kw = head
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    match kw.as_str() {
        "IF" => Some(LazyCondKind::If),
        "NEXTIF" => Some(LazyCondKind::NextIf),
        "SKIPIF" => Some(LazyCondKind::SkipIf),
        _ => None,
    }
}

pub(super) fn resolve_lazy_mail_merge_cond(
    instr: LazyMailMergeInstr<'_>,
    tokens: &[InlineToken],
    input: &SimpleFieldInput<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if ctx.mail_merge_preview.is_none() || depth >= MAX_FIELD_EXPANSION_DEPTH {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    if let Some(if_tokens) = tokenize_if_segments(instr.segments) {
        let (pos, _) = split_if_switches_and_positional(if_tokens);
        if pos.len() >= 2
            && let Some((cond, _)) = resolve_if_condition(tokens, &pos, depth, ctx, ref_state)
            && cond
        {
            match instr.kind {
                LazyCondKind::NextIf => {
                    ctx.runtime.mail_merge_record_offset =
                        ctx.runtime.mail_merge_record_offset.saturating_add(1);
                }
                LazyCondKind::SkipIf => {
                    ctx.runtime.mail_merge_skipped = true;
                }
                LazyCondKind::If => {}
            }
        }
    }
    emit_zero_width_hidden(input, out);
}

pub(super) fn push_if_lit<'a>(parts: &mut Vec<IfPart<'a>>, buf: &mut String) {
    if !buf.is_empty() {
        parts.push(IfPart::Lit(std::mem::take(buf)));
    }
}

pub(super) fn tokenize_if_segments<'a>(segments: &'a [InstrSegment]) -> Option<Vec<IfToken<'a>>> {
    let mut out: Vec<IfToken<'a>> = Vec::new();
    let mut in_quotes = false;
    let mut cur_parts: Vec<IfPart<'a>> = Vec::new();
    let mut buf = String::new();

    for seg in segments {
        if out.len() >= MAX_FIELD_TOKENS {
            break;
        }
        match seg {
            InstrSegment::Text(t) => {
                let mut chars = t.chars().peekable();
                while let Some(ch) = chars.next() {
                    if in_quotes {
                        if ch == '"' {
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: true,
                            });
                            in_quotes = false;
                        } else if ch == '\\'
                            && let Some(&next) = chars.peek()
                            && matches!(next, '"' | '\\')
                        {
                            chars.next();
                            buf.push(next);
                        } else {
                            buf.push(ch);
                        }
                        continue;
                    }
                    if ch.is_whitespace() {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                    } else if ch == '"'
                        && ((buf.is_empty() && cur_parts.is_empty()) || ends_with_compare_op(&buf))
                    {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                        in_quotes = true;
                    } else if ch == '\\' {
                        if !buf.is_empty() || !cur_parts.is_empty() {
                            push_if_lit(&mut cur_parts, &mut buf);
                            out.push(IfToken {
                                parts: std::mem::take(&mut cur_parts),
                                was_quoted: false,
                            });
                        }
                        buf.push('\\');
                        if let Some(next) = chars.next() {
                            buf.push(next);
                        }
                        push_if_lit(&mut cur_parts, &mut buf);
                        out.push(IfToken {
                            parts: std::mem::take(&mut cur_parts),
                            was_quoted: false,
                        });
                    } else {
                        buf.push(ch);
                    }
                }
            }
            sub => {
                push_if_lit(&mut cur_parts, &mut buf);
                cur_parts.push(IfPart::Seg(sub));
            }
        }
    }
    if in_quotes {
        return None;
    }
    if !buf.is_empty() || !cur_parts.is_empty() {
        push_if_lit(&mut cur_parts, &mut buf);
        out.push(IfToken {
            parts: cur_parts,
            was_quoted: false,
        });
    }
    Some(out)
}

pub(super) fn eval_if_token_text(
    tokens: &[InlineToken],
    tok: &IfToken<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> String {
    let mut s = String::new();
    for part in &tok.parts {
        match part {
            IfPart::Lit(t) => s.push_str(t),
            IfPart::Seg(seg) => {
                let pieces = eval_single_instr_segment(tokens, seg, depth, ctx, ref_state);
                append_resolved_text(&pieces, &mut s);
            }
        }
    }
    s
}

pub(super) fn split_if_switches_and_positional<'a>(
    if_tokens: Vec<IfToken<'a>>,
) -> (Vec<IfToken<'a>>, GeneralFieldSwitches) {
    let mut pos = Vec::new();
    let mut sw_args = Vec::new();
    let mut i = 1usize; // skip "IF"
    while i < if_tokens.len() {
        let tok = &if_tokens[i];
        if !tok.was_quoted
            && tok.parts.len() == 1
            && let IfPart::Lit(ref s) = tok.parts[0]
            && s.starts_with('\\')
        {
            sw_args.push(s.clone());
            if takes_switch_value("IF", s)
                && let Some(next) = if_tokens.get(i + 1)
                && next.parts.len() == 1
                && let IfPart::Lit(ref ns) = next.parts[0]
            {
                sw_args.push(ns.clone());
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        pos.push(IfToken {
            parts: if_tokens[i]
                .parts
                .iter()
                .map(|p| match p {
                    IfPart::Lit(s) => IfPart::Lit(s.clone()),
                    IfPart::Seg(seg) => IfPart::Seg(seg),
                })
                .collect(),
            was_quoted: tok.was_quoted,
        });
        i += 1;
    }
    let switches = parse_general_switches(&sw_args);
    (pos, switches)
}

pub(super) fn ends_with_compare_op(buf: &str) -> bool {
    buf.ends_with("==")
        || buf.ends_with("<>")
        || buf.ends_with("!=")
        || buf.ends_with("<=")
        || buf.ends_with(">=")
        || buf.ends_with('=')
        || buf.ends_with('<')
        || buf.ends_with('>')
}

pub(super) fn resolve_if_condition(
    tokens: &[InlineToken],
    pos: &[IfToken<'_>],
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Option<(bool, usize)> {
    let expr1 = eval_if_token_text(tokens, &pos[0], depth, ctx, ref_state);
    if !pos[0].was_quoted
        && let Some((lhs, emb_op, rhs)) = split_embedded_compare_op(&expr1)
    {
        if !rhs.is_empty() {
            return eval_compare_condition(&lhs, &emb_op, &rhs).map(|c| (c, 1));
        }
        let op_or_rhs = eval_if_token_text(tokens, pos.get(1)?, depth, ctx, ref_state);
        return eval_compare_condition(&lhs, &emb_op, &op_or_rhs).map(|c| (c, 2));
    }
    let op_tok = eval_if_token_text(tokens, pos.get(1)?, depth, ctx, ref_state);
    let op_trim = op_tok.trim();
    if is_valid_compare_op(op_trim) {
        let expr2 = eval_if_token_text(tokens, pos.get(2)?, depth, ctx, ref_state);
        return eval_compare_condition(&expr1, op_trim, &expr2).map(|c| (c, 3));
    }
    if !pos[1].was_quoted
        && let Some((lhs2, emb_op2, rhs2)) = split_embedded_compare_op(&op_tok)
        && lhs2.is_empty()
        && !rhs2.is_empty()
    {
        return eval_compare_condition(&expr1, &emb_op2, &rhs2).map(|c| (c, 2));
    }
    None
}

pub(super) fn apply_charformat_to_pieces(
    pieces: &mut [ResolvedInlinePiece],
    style: &ResolvedRunStyle,
) {
    for p in pieces {
        match p {
            ResolvedInlinePiece::Text { style: s, .. }
            | ResolvedInlinePiece::Hidden { style: s, .. }
            | ResolvedInlinePiece::Tab { style: s, .. }
            | ResolvedInlinePiece::Break { style: s, .. }
            | ResolvedInlinePiece::SoftHyphen { style: s, .. }
            | ResolvedInlinePiece::Drawing { style: s, .. }
            | ResolvedInlinePiece::Math { style: s, .. }
            | ResolvedInlinePiece::AttachmentCard { style: s, .. }
            | ResolvedInlinePiece::Ruby { style: s, .. }
            | ResolvedInlinePiece::NoteReference { style: s, .. }
            | ResolvedInlinePiece::NoteSeparator { style: s, .. }
            | ResolvedInlinePiece::BidiControl { style: s, .. }
            | ResolvedInlinePiece::Barcode { style: s, .. } => *s = style.clone(),
        }
    }
}

pub(super) fn resolve_lazy_if_complex(
    tokens: &[InlineToken],
    segments: &[InstrSegment],
    input: &SimpleFieldInput<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if depth >= MAX_FIELD_EXPANSION_DEPTH {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    let Some(if_tokens) = tokenize_if_segments(segments) else {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    };
    let (pos, switches) = split_if_switches_and_positional(if_tokens);
    if pos.len() < 2 {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    let Some((cond, branch_start)) = resolve_if_condition(tokens, &pos, depth, ctx, ref_state)
    else {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    };

    let chosen_opt = if cond {
        pos.get(branch_start)
    } else {
        pos.get(branch_start + 1)
    };
    let Some(chosen) = chosen_opt else {
        emit_zero_width_hidden(input, out);
        return;
    };

    let has_text_switches = switches.number_format.is_some()
        || switches.picture_num.is_some()
        || switches.picture_date.is_some()
        || switches.case_transform.is_some();

    if !has_text_switches
        && chosen.parts.len() == 1
        && let IfPart::Seg(seg) = chosen.parts[0]
    {
        if depth + 1 >= MAX_FIELD_EXPANSION_DEPTH {
            emit_cached_tokens(input.cached_tokens, out);
            return;
        }
        let mut pieces = eval_single_instr_segment(tokens, seg, depth, ctx, ref_state);
        if switches.preserve_format == Some(FieldPreserveFormat::CharFormat) {
            let eff_style = effective_field_style(input, &switches);
            apply_charformat_to_pieces(&mut pieces, &eff_style);
        }
        if pieces.is_empty() {
            emit_zero_width_hidden(input, out);
        } else {
            out.extend(pieces);
        }
        return;
    }

    let raw_text = eval_if_token_text(tokens, chosen, depth, ctx, ref_state);
    let final_text = apply_general_switches_to_text(raw_text, &switches, true);
    let eff_style = effective_field_style(input, &switches);
    push_field_result_text_with_style(input, eff_style, final_text, out);
}

pub(super) fn first_token_revision_decoration(
    tokens: &[InlineToken],
) -> Option<RevisionDecoration> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text {
            revision_decoration,
            ..
        }
        | InlineToken::Tab {
            revision_decoration,
            ..
        }
        | InlineToken::PositionalTab {
            revision_decoration,
            ..
        }
        | InlineToken::Break {
            revision_decoration,
            ..
        }
        | InlineToken::SoftHyphen {
            revision_decoration,
            ..
        }
        | InlineToken::Drawing {
            revision_decoration,
            ..
        }
        | InlineToken::EmbeddedObject {
            revision_decoration,
            ..
        }
        | InlineToken::Ruby {
            revision_decoration,
            ..
        }
        | InlineToken::Math {
            revision_decoration,
            ..
        }
        | InlineToken::NoteReference {
            revision_decoration,
            ..
        }
        | InlineToken::NoteSeparator {
            revision_decoration,
            ..
        }
        | InlineToken::Symbol {
            revision_decoration,
            ..
        }
        | InlineToken::FldSimple {
            revision_decoration,
            ..
        } => *revision_decoration,
        _ => None,
    })
}

pub(super) fn push_resolved_pieces_to_cached_tokens(
    pieces: &[ResolvedInlinePiece],
    start: &mut Option<u32>,
    end: &mut Option<u32>,
    out_tokens: &mut Vec<InlineToken>,
) {
    for piece in pieces {
        push_piece_as_token_range(piece, start, end);
        match piece {
            ResolvedInlinePiece::Text {
                node_id,
                text,
                utf16_start,
                utf16_len,
                style,
                hyperlink,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Text {
                node_id: *node_id,
                text: text.clone(),
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                vanish: false,
                bidi_dir: None,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Hidden {
                node_id,
                utf16_start,
                utf16_len,
                style,
            } => out_tokens.push(InlineToken::Text {
                node_id: *node_id,
                text: String::new(),
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: None,
                vanish: true,
                bidi_dir: None,
                revision_decoration: None,
            }),
            ResolvedInlinePiece::Tab {
                node_id,
                utf16_start,
                style,
                hyperlink,
                positional,
                revision_decoration,
                ..
            } => {
                if let Some(spec) = positional {
                    out_tokens.push(InlineToken::PositionalTab {
                        node_id: *node_id,
                        utf16_start: *utf16_start,
                        spec: *spec,
                        style: style.clone(),
                        hyperlink: hyperlink.clone(),
                        vanish: false,
                        revision_decoration: *revision_decoration,
                    });
                } else {
                    out_tokens.push(InlineToken::Tab {
                        node_id: *node_id,
                        utf16_start: *utf16_start,
                        style: style.clone(),
                        hyperlink: hyperlink.clone(),
                        vanish: false,
                        revision_decoration: *revision_decoration,
                    });
                }
            }
            ResolvedInlinePiece::Break {
                node_id,
                kind,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Break {
                node_id: *node_id,
                kind: *kind,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::SoftHyphen {
                node_id,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::SoftHyphen {
                node_id: *node_id,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Drawing {
                node_id,
                element,
                is_anchored,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Drawing {
                node_id: *node_id,
                element: Arc::clone(element),
                is_anchored: *is_anchored,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Math {
                node_id,
                element,
                is_display,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Math {
                node_id: *node_id,
                element: Arc::clone(element),
                is_display: *is_display,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::AttachmentCard {
                node_id,
                element,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::EmbeddedObject {
                node_id: *node_id,
                element: Arc::clone(element),
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::Ruby {
                node_id,
                data,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::Ruby {
                node_id: *node_id,
                data: Arc::clone(data),
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::NoteReference {
                node_id,
                note_id,
                is_footnote,
                custom_mark_follows,
                is_note_ref_marker,
                utf16_start,
                utf16_len,
                style,
                hyperlink,
                revision_decoration,
            } => out_tokens.push(InlineToken::NoteReference {
                node_id: *node_id,
                note_id: *note_id,
                is_footnote: *is_footnote,
                custom_mark_follows: *custom_mark_follows,
                is_note_ref_marker: *is_note_ref_marker,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::NoteSeparator {
                node_id,
                is_continuation,
                utf16_start,
                style,
                revision_decoration,
                ..
            } => out_tokens.push(InlineToken::NoteSeparator {
                node_id: *node_id,
                is_continuation: *is_continuation,
                utf16_start: *utf16_start,
                style: style.clone(),
                vanish: false,
                revision_decoration: *revision_decoration,
            }),
            ResolvedInlinePiece::BidiControl {
                node_id,
                utf16_start,
                dir,
                style,
                ..
            } => out_tokens.push(InlineToken::BidiControl {
                node_id: *node_id,
                utf16_offset: *utf16_start,
                dir: *dir,
                style: style.clone(),
            }),
            ResolvedInlinePiece::Barcode { .. } => {}
        }
    }
}
