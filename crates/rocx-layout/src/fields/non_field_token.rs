use super::{
    Arc, BTreeMap, FieldEvalCtx, FldCharKind, InlineToken, NumberFormat, PositionedRunKind,
    ResolvedInlinePiece, ResolvedRunStyle, SimpleFieldInput, derive_initials_from_name,
    format_numeric_picture,
};

pub(super) fn evaluate_username_field(
    override_name: Option<&str>,
    cached_tokens: &[InlineToken],
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    if let Some(name) = override_name.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(name.to_owned());
    }
    if let Some(uid) = ctx.user_identity {
        return Some(uid.name.clone());
    }
    if let Some(author) = ctx
        .metadata
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(author.to_owned());
    }
    if tokens_plain_text(cached_tokens).is_empty() {
        Some("User".to_owned())
    } else {
        None
    }
}

pub(super) fn evaluate_userinitials_field(
    override_initials: Option<&str>,
    cached_tokens: &[InlineToken],
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    if let Some(init) = override_initials.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(init.to_owned());
    }
    if let Some(uid) = ctx.user_identity {
        return Some(uid.initials.clone());
    }
    if let Some(author) = ctx
        .metadata
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(derive_initials_from_name(author));
    }
    if tokens_plain_text(cached_tokens).is_empty() {
        Some("U".to_owned())
    } else {
        None
    }
}

pub(super) fn evaluate_useraddress_field(
    override_address: Option<&str>,
    cached_tokens: &[InlineToken],
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    if let Some(addr) = override_address.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(addr.to_owned());
    }
    if let Some(addr) = ctx.user_address {
        return Some(addr.to_owned());
    }
    if tokens_plain_text(cached_tokens).is_empty() {
        Some(String::new())
    } else {
        None
    }
}

pub(super) fn format_outline_level_value(level: usize, val: u32) -> String {
    match level {
        1 => format!("{}.", NumberFormat::UpperRoman.format_value(val)),
        2 => format!("{}.", NumberFormat::UpperLetter.format_value(val)),
        3 | 7 => format!("{}.", NumberFormat::Decimal.format_value(val)),
        4 | 8 => format!("{}.", NumberFormat::LowerLetter.format_value(val)),
        5 => format!("({})", NumberFormat::Decimal.format_value(val)),
        6 => format!("({})", NumberFormat::LowerLetter.format_value(val)),
        _ => format!("{}.", NumberFormat::LowerRoman.format_value(val)),
    }
}

pub(super) fn evaluate_listnum_field(
    name: &str,
    explicit_level: Option<u8>,
    start_at: Option<u32>,
    ctx: &mut FieldEvalCtx<'_>,
) -> String {
    let level = explicit_level
        .or(ctx.current_outline_level)
        .unwrap_or(1)
        .clamp(1, 9) as usize;
    let key = name.trim().to_ascii_lowercase();
    let counters = ctx
        .runtime
        .listnum_counters
        .entry(key.clone())
        .or_insert([0; 9]);
    if let Some(start) = start_at {
        counters[level - 1] = start;
    } else {
        counters[level - 1] = counters[level - 1].saturating_add(1);
    }
    for slot in &mut counters[level..] {
        *slot = 0;
    }
    if key == "legaldefault" {
        for slot in &mut counters[..level - 1] {
            if *slot == 0 {
                *slot = 1;
            }
        }
        let joined: Vec<String> = counters[..level].iter().map(u32::to_string).collect();
        return format!("{}.", joined.join("."));
    }
    let val = counters[level - 1].max(1);
    if key == "outlinedefault" {
        return format_outline_level_value(level, val);
    }
    match level {
        1 => format!("{})", NumberFormat::Decimal.format_value(val)),
        2 => format!("{})", NumberFormat::LowerLetter.format_value(val)),
        3 => format!("{})", NumberFormat::LowerRoman.format_value(val)),
        4 => format!("({})", NumberFormat::Decimal.format_value(val)),
        5 => format!("({})", NumberFormat::LowerLetter.format_value(val)),
        6 => format!("({})", NumberFormat::LowerRoman.format_value(val)),
        7 => format!("{}.", NumberFormat::Decimal.format_value(val)),
        8 => format!("{}.", NumberFormat::LowerLetter.format_value(val)),
        _ => format!("{}.", NumberFormat::LowerRoman.format_value(val)),
    }
}

pub(super) fn evaluate_autonumlgl_field(
    no_trailing_period: bool,
    ctx: &mut FieldEvalCtx<'_>,
) -> String {
    let level = ctx.current_outline_level.unwrap_or(1).clamp(1, 9) as usize;
    ctx.runtime.autonum_counters[level - 1] =
        ctx.runtime.autonum_counters[level - 1].saturating_add(1);
    for slot in &mut ctx.runtime.autonum_counters[level..] {
        *slot = 0;
    }
    for slot in &mut ctx.runtime.autonum_counters[..level - 1] {
        if *slot == 0 {
            *slot = 1;
        }
    }
    let joined: Vec<String> = ctx.runtime.autonum_counters[..level]
        .iter()
        .map(u32::to_string)
        .collect();
    if no_trailing_period {
        joined.join(".")
    } else {
        format!("{}.", joined.join("."))
    }
}

pub(super) fn evaluate_autonumout_field(ctx: &mut FieldEvalCtx<'_>) -> String {
    let level = ctx.current_outline_level.unwrap_or(1).clamp(1, 9) as usize;
    ctx.runtime.autonum_counters[level - 1] =
        ctx.runtime.autonum_counters[level - 1].saturating_add(1);
    for slot in &mut ctx.runtime.autonum_counters[level..] {
        *slot = 0;
    }
    let val = ctx.runtime.autonum_counters[level - 1];
    format_outline_level_value(level, val)
}

pub(crate) fn format_number_or_picture(
    value: u32,
    format: NumberFormat,
    picture: Option<&str>,
) -> String {
    if let Some(pic) = picture
        && let Some(formatted) = format_numeric_picture(f64::from(value), pic)
    {
        return formatted;
    }
    if format == NumberFormat::Decimal {
        return value.to_string();
    }
    format.format_value(value)
}

pub(super) fn lookup_override<'a>(
    overrides: &'a BTreeMap<String, String>,
    instr: &str,
) -> Option<&'a str> {
    let trimmed = instr.trim();
    if let Some(v) = overrides.get(trimmed) {
        return Some(v.as_str());
    }
    overrides
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(trimmed))
        .map(|(_, v)| v.as_str())
}

pub(super) fn push_multiline_field_result(
    input: &SimpleFieldInput<'_>,
    style: ResolvedRunStyle,
    hyperlink: Option<Arc<str>>,
    kind: PositionedRunKind,
    text: &str,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if !text.contains('\n') {
        out.push(ResolvedInlinePiece::Text {
            node_id: input.node_id,
            text: text.to_owned(),
            utf16_start: input.utf16_start,
            utf16_len: input.cached_utf16_len,
            style,
            hyperlink,
            kind,
            no_proof: true,
            revision_decoration: input.revision_decoration,
        });
        return;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push(ResolvedInlinePiece::Break {
                node_id: input.node_id,
                kind: crate::walker::InlineBreakKind::Line,
                utf16_start: input.utf16_start,
                utf16_len: 0,
                style: style.clone(),
                revision_decoration: input.revision_decoration,
            });
        }
        if !line.is_empty() {
            out.push(ResolvedInlinePiece::Text {
                node_id: input.node_id,
                text: (*line).to_owned(),
                utf16_start: input.utf16_start,
                utf16_len: if idx == 0 { input.cached_utf16_len } else { 0 },
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                kind,
                no_proof: true,
                revision_decoration: input.revision_decoration,
            });
        }
    }
}

pub(super) fn push_field_result_text_with_style(
    input: &SimpleFieldInput<'_>,
    style: ResolvedRunStyle,
    text: String,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if text.is_empty() {
        emit_zero_width_hidden(input, out);
        return;
    }
    out.push(ResolvedInlinePiece::Text {
        node_id: input.node_id,
        text,
        utf16_start: input.utf16_start,
        utf16_len: input.cached_utf16_len,
        style,
        hyperlink: input.hyperlink.cloned(),
        kind: PositionedRunKind::FieldResult,
        no_proof: true,
        revision_decoration: input.revision_decoration,
    });
}

pub(super) fn push_field_result_text(
    input: &SimpleFieldInput<'_>,
    text: String,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    push_field_result_text_with_style(input, input.style.clone(), text, out);
}

pub(super) fn emit_zero_width_hidden(
    input: &SimpleFieldInput<'_>,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if input.cached_utf16_len > 0 || input.utf16_start > 0 {
        out.push(ResolvedInlinePiece::Hidden {
            node_id: input.node_id,
            utf16_start: input.utf16_start,
            utf16_len: input.cached_utf16_len,
            style: input.style.clone(),
        });
    }
}

pub(super) fn emit_cached_tokens(tokens: &[InlineToken], out: &mut Vec<ResolvedInlinePiece>) {
    for tok in tokens {
        push_non_field_token(tok, out);
    }
}

pub(super) fn push_non_field_token(tok: &InlineToken, out: &mut Vec<ResolvedInlinePiece>) {
    match tok {
        InlineToken::Text {
            node_id,
            text,
            utf16_start,
            utf16_len,
            style,
            hyperlink,
            vanish,
            revision_decoration,
            ..
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Text {
                    node_id: *node_id,
                    text: text.clone(),
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    kind: PositionedRunKind::Text,
                    no_proof: style.no_proof(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Tab {
            node_id,
            utf16_start,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Tab {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    positional: None,
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::PositionalTab {
            node_id,
            utf16_start,
            spec,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Tab {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    positional: Some(*spec),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Break {
            node_id,
            kind,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Break {
                    node_id: *node_id,
                    kind: *kind,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::SoftHyphen {
            node_id,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::SoftHyphen {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Drawing {
            node_id,
            element,
            is_anchored,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Drawing {
                    node_id: *node_id,
                    element: Arc::clone(element),
                    is_anchored: *is_anchored,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::EmbeddedObject {
            node_id,
            element,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::AttachmentCard {
                    node_id: *node_id,
                    element: Arc::clone(element),
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Ruby {
            node_id,
            data,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Ruby {
                    node_id: *node_id,
                    data: Arc::clone(data),
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Math {
            node_id,
            element,
            is_display,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 0,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::Math {
                    node_id: *node_id,
                    element: Arc::clone(element),
                    is_display: *is_display,
                    utf16_start: *utf16_start,
                    utf16_len: 0,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::NoteReference {
            node_id,
            note_id,
            is_footnote,
            custom_mark_follows,
            is_note_ref_marker,
            utf16_start,
            utf16_len,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::NoteReference {
                    node_id: *node_id,
                    note_id: *note_id,
                    is_footnote: *is_footnote,
                    custom_mark_follows: *custom_mark_follows,
                    is_note_ref_marker: *is_note_ref_marker,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                    hyperlink: hyperlink.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::NoteSeparator {
            node_id,
            is_continuation,
            utf16_start,
            style,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                out.push(ResolvedInlinePiece::NoteSeparator {
                    node_id: *node_id,
                    is_continuation: *is_continuation,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::Symbol {
            node_id,
            glyph_char,
            font_family,
            utf16_start,
            style,
            hyperlink,
            vanish,
            revision_decoration,
        } => {
            if *vanish {
                out.push(ResolvedInlinePiece::Hidden {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: style.clone(),
                });
            } else {
                let mut sym_style = style.clone();
                if let Some(fam) = font_family {
                    sym_style.font_family = Some(Arc::clone(fam));
                }
                out.push(ResolvedInlinePiece::Text {
                    node_id: *node_id,
                    text: glyph_char.to_string(),
                    utf16_start: *utf16_start,
                    utf16_len: 1,
                    style: sym_style,
                    hyperlink: hyperlink.clone(),
                    kind: PositionedRunKind::Text,
                    no_proof: true,
                    revision_decoration: *revision_decoration,
                });
            }
        }
        InlineToken::BidiControl {
            node_id,
            utf16_offset,
            dir,
            style,
        } => {
            out.push(ResolvedInlinePiece::BidiControl {
                node_id: *node_id,
                utf16_start: *utf16_offset,
                utf16_len: 0,
                dir: *dir,
                style: style.clone(),
            });
        }
        _ => {}
    }
}

pub(super) fn skip_balanced_field(tokens: &[InlineToken], idx: &mut usize) {
    let mut depth = 1usize;
    while *idx < tokens.len() && depth > 0 {
        if let InlineToken::FldChar { kind, .. } = &tokens[*idx] {
            match kind {
                FldCharKind::Begin => depth += 1,
                FldCharKind::End => depth -= 1,
                FldCharKind::Separate => {}
            }
        }
        *idx += 1;
    }
}

pub(super) fn append_resolved_text(pieces: &[ResolvedInlinePiece], out: &mut String) {
    for p in pieces {
        if let ResolvedInlinePiece::Text { text, .. } = p {
            out.push_str(text);
        }
    }
}

pub(super) fn tokens_plain_text(tokens: &[InlineToken]) -> String {
    let mut out = String::new();
    for tok in tokens {
        if let InlineToken::Text {
            text,
            vanish: false,
            ..
        } = tok
        {
            out.push_str(text);
        }
    }
    out
}
