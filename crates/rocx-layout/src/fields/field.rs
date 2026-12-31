use super::{
    Arc, BTreeMap, BookmarkPageLocation, CitationStyle, CollectedXeField, FieldEvalCtx, FieldKind,
    FieldPreserveFormat, FieldSettlementState, GeneralFieldSwitches, MAX_FIELD_EXPANSION_DEPTH,
    MAX_PARAGRAPH_REF_OUTPUT_BYTES, NumberFormat, PositionedRunKind, RefEvalState,
    ResolvedInlinePiece, ResolvedRunStyle, SimpleFieldInput, apply_general_switches_to_text,
    assemble_address_block, assemble_greeting_line, emit_cached_tokens, emit_zero_width_hidden,
    eq_nodes_to_omml_element, evaluate_dynamic_field, first_positional_arg, format_inline_citation,
    format_merge_field_with_affixes, format_number_or_picture, format_numeric_picture,
    is_valid_compare_op, lookup_override, parse_field_instruction, parse_general_switches,
    push_field_result_text, push_field_result_text_with_style, push_multiline_field_result,
    push_non_field_token, resolve_merge_field_in_record, tokenize_field_args, tokens_plain_text,
};

pub(super) fn effective_field_style(
    input: &SimpleFieldInput<'_>,
    switches: &GeneralFieldSwitches,
) -> ResolvedRunStyle {
    if switches.preserve_format == Some(FieldPreserveFormat::CharFormat)
        && let Some(instr_style) = input.first_instr_style
    {
        return instr_style.clone();
    }
    input.style.clone()
}

pub(super) fn resolve_simple_field(
    input: SimpleFieldInput<'_>,
    depth: usize,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
    out: &mut Vec<ResolvedInlinePiece>,
) {
    if depth >= MAX_FIELD_EXPANSION_DEPTH {
        emit_cached_tokens(input.cached_tokens, out);
        return;
    }
    if let Some(override_val) = lookup_override(ctx.field_overrides, input.instr) {
        push_field_result_text(&input, override_val.to_owned(), out);
        return;
    }

    let switches = tokenize_field_args(input.instr.trim())
        .map(|toks| parse_general_switches(toks.get(1..).unwrap_or(&[])))
        .unwrap_or_default();
    let eff_style = effective_field_style(&input, &switches);
    let kind = parse_field_instruction(input.instr);
    match kind {
        FieldKind::Tc {
            text,
            level,
            identifier,
        } => {
            ctx.extra_tc_entries.push((text, level, identifier));
            emit_zero_width_hidden(&input, out);
        }
        FieldKind::Xe {
            text,
            main_entry,
            sub_entry,
            sub_sub_entry,
            cross_ref_text,
            range_bookmark,
            bold_page,
            italic_page,
            entry_type,
        } => {
            ctx.extra_xe_entries.push(CollectedXeField {
                text,
                main_entry,
                sub_entry,
                sub_sub_entry,
                cross_ref_text,
                range_bookmark,
                bold_page,
                italic_page,
                entry_type,
            });
            emit_zero_width_hidden(&input, out);
        }
        FieldKind::Ta(ta) => {
            ctx.runtime.extra_ta_entries.push(ta);
            emit_zero_width_hidden(&input, out);
        }
        FieldKind::Symbol {
            glyph,
            font_family,
            font_size_pt,
        } => {
            let mut sym_style = eff_style;
            if let Some(fam) = font_family {
                sym_style.font_family = Some(Arc::from(fam.as_str()));
            }
            if let Some(pt) = font_size_pt {
                sym_style.font_size_pt = pt;
            }
            let text = apply_general_switches_to_text(glyph.to_string(), &switches, false);
            push_field_result_text_with_style(&input, sym_style, text, out);
        }
        FieldKind::Eq { nodes } => {
            let omath_el = eq_nodes_to_omml_element(&nodes, input.node_id);
            out.push(ResolvedInlinePiece::Math {
                node_id: input.node_id,
                element: omath_el,
                is_display: false,
                utf16_start: input.utf16_start,
                utf16_len: input.cached_utf16_len,
                style: eff_style,
                revision_decoration: input.revision_decoration,
            });
        }
        FieldKind::DisplayBarcode(spec) => {
            out.push(ResolvedInlinePiece::Barcode {
                node_id: input.node_id,
                spec,
                utf16_start: input.utf16_start,
                utf16_len: input.cached_utf16_len,
                style: eff_style,
                hyperlink: input.hyperlink.cloned(),
                revision_decoration: input.revision_decoration,
            });
        }
        FieldKind::Hyperlink { target } => {
            let link = target.or_else(|| input.hyperlink.cloned());
            for tok in input.cached_tokens {
                let mut tmp = Vec::new();
                push_non_field_token(tok, &mut tmp);
                for mut p in tmp {
                    if let ResolvedInlinePiece::Text { hyperlink, .. } = &mut p
                        && hyperlink.is_none()
                    {
                        *hyperlink = link.clone();
                    }
                    out.push(p);
                }
            }
        }
        FieldKind::Toc(_) | FieldKind::Toa(_) | FieldKind::Index(_) | FieldKind::Bibliography => {
            // Standalone TOC/TOA/INDEX/BIBLIOGRAPHY regions keep cached non-chrome runs during inline resolution.
            emit_cached_tokens(input.cached_tokens, out);
        }
        FieldKind::Inert => {
            emit_cached_tokens(input.cached_tokens, out);
        }
        other => {
            if let Some(evaluated) =
                evaluate_dynamic_field(&other, &switches, &input, ctx, ref_state)
            {
                let is_self_stat = matches!(
                    other,
                    FieldKind::NumWords { .. } | FieldKind::NumChars { .. }
                );
                let apply_num_date = !matches!(
                    other,
                    FieldKind::Page { .. }
                        | FieldKind::NumPages { .. }
                        | FieldKind::SectionPages { .. }
                        | FieldKind::Section { .. }
                        | FieldKind::Date { .. }
                        | FieldKind::CreateDate { .. }
                        | FieldKind::SaveDate { .. }
                        | FieldKind::PrintDate { .. }
                        | FieldKind::Time { .. }
                        | FieldKind::Seq { .. }
                        | FieldKind::PageRef { .. }
                        | FieldKind::NumWords { .. }
                        | FieldKind::NumChars { .. }
                        | FieldKind::EditTime { .. }
                        | FieldKind::RevNum { .. }
                        | FieldKind::FileSize { .. }
                        | FieldKind::Formula { .. }
                        | FieldKind::MergeRec { .. }
                        | FieldKind::MergeSeq { .. }
                );
                let formatted = if matches!(other, FieldKind::MergeField(_)) {
                    evaluated
                } else {
                    apply_general_switches_to_text(evaluated, &switches, apply_num_date)
                };
                if is_self_stat && !formatted.is_empty() {
                    ctx.runtime.self_stat_words = ctx
                        .runtime
                        .self_stat_words
                        .saturating_add(formatted.split_whitespace().count() as u64);
                    ctx.runtime.self_stat_chars = ctx.runtime.self_stat_chars.saturating_add(
                        formatted.chars().filter(|c| !c.is_whitespace()).count() as u64,
                    );
                }
                if !formatted.is_empty() {
                    let kind = if matches!(other, FieldKind::FormCheckBox | FieldKind::FormDropDown)
                    {
                        PositionedRunKind::SdtControl
                    } else {
                        PositionedRunKind::FieldResult
                    };
                    let hyperlink = resolved_field_hyperlink(&other, input.hyperlink);
                    push_multiline_field_result(
                        &input, eff_style, hyperlink, kind, &formatted, out,
                    );
                } else {
                    emit_zero_width_hidden(&input, out);
                }
            } else {
                emit_cached_tokens(input.cached_tokens, out);
            }
        }
    }
}

pub(super) fn resolved_field_hyperlink(
    kind: &FieldKind,
    fallback: Option<&Arc<str>>,
) -> Option<Arc<str>> {
    match kind {
        FieldKind::Ref {
            bookmark,
            hyperlink: true,
            ..
        }
        | FieldKind::PageRef {
            bookmark,
            hyperlink: true,
            ..
        }
        | FieldKind::NoteRef {
            bookmark,
            hyperlink: true,
            ..
        } => fallback
            .cloned()
            .or_else(|| Some(Arc::from(format!("#{bookmark}")))),
        _ => fallback.cloned(),
    }
}

pub(super) fn extract_seq_raw_label(instr: &str, fallback: &str) -> String {
    let trimmed = instr.trim();
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let _kw = split.next();
    let rest = split.next().unwrap_or("");
    tokenize_field_args(rest)
        .and_then(|args| first_positional_arg("SEQ", &args))
        .unwrap_or_else(|| fallback.to_owned())
}

pub(super) fn resolve_relative_position(
    bm: &BookmarkPageLocation,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    if let (Some(target_ord), Some(curr_id)) = (
        ctx.settlement.paragraph_order.get(&bm.paragraph_id),
        ctx.current_paragraph_id,
    ) && let Some(curr_ord) = ctx.settlement.paragraph_order.get(&curr_id)
    {
        if target_ord < curr_ord {
            return Some("above".to_owned());
        }
        if target_ord > curr_ord {
            return Some("below".to_owned());
        }
    }
    if bm.page_index < ctx.page_info.page_index {
        Some("above".to_owned())
    } else if bm.page_index > ctx.page_info.page_index {
        Some("below".to_owned())
    } else {
        None
    }
}

pub(super) fn lookup_set_or_bookmark_text(name: &str, ctx: &FieldEvalCtx<'_>) -> Option<String> {
    if let Some(v) = ctx.runtime.set_variables.get(name) {
        return Some(v.clone());
    }
    if let Some((_, v)) = ctx
        .runtime
        .set_variables
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
    {
        return Some(v.clone());
    }
    if let Some(v) = ctx.settlement.set_variables.get(name) {
        return Some(v.clone());
    }
    ctx.settlement
        .set_variables
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

pub(super) fn evaluate_ref_field(
    bookmark: &str,
    relative_position: bool,
    ctx: &FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Option<String> {
    if ctx.settlement.blocked_ref_bookmarks.contains(bookmark)
        || ref_state.owned_bookmarks.contains(bookmark)
    {
        return None;
    }
    if !relative_position && let Some(set_val) = lookup_set_or_bookmark_text(bookmark, ctx) {
        if !ref_state.visited_refs.insert(bookmark.to_owned()) {
            return None;
        }
        if ref_state.ref_output_bytes.saturating_add(set_val.len()) > MAX_PARAGRAPH_REF_OUTPUT_BYTES
        {
            return None;
        }
        ref_state.ref_output_bytes = ref_state.ref_output_bytes.saturating_add(set_val.len());
        return Some(set_val);
    }
    let bm = ctx.settlement.bookmarks.get(bookmark)?;
    if relative_position {
        return resolve_relative_position(bm, ctx);
    }
    if !ref_state.visited_refs.insert(bookmark.to_owned()) {
        return None;
    }
    if ref_state.ref_output_bytes.saturating_add(bm.text.len()) > MAX_PARAGRAPH_REF_OUTPUT_BYTES {
        return None;
    }
    ref_state.ref_output_bytes = ref_state.ref_output_bytes.saturating_add(bm.text.len());
    Some(bm.text.clone())
}

pub(super) fn evaluate_pageref_field(
    bookmark: &str,
    format: Option<NumberFormat>,
    relative_position: bool,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let bm = ctx.settlement.bookmarks.get(bookmark)?;
    if relative_position {
        return resolve_relative_position(bm, ctx);
    }
    let target_info = ctx.settlement.paragraph_pages.get(&bm.paragraph_id);
    let page_num = target_info.map_or_else(
        || {
            bm.display_page_number
                .trim()
                .parse::<u32>()
                .unwrap_or((bm.page_index + 1) as u32)
        },
        |info| info.display_page_number,
    );
    Some(if let Some(fmt) = format {
        let base = fmt.format_value(page_num);
        if let Some(prefix) = target_info.and_then(|i| i.chapter_prefix.as_deref()) {
            format!("{prefix}{base}")
        } else {
            base
        }
    } else {
        bm.display_page_number.clone()
    })
}

pub(super) fn evaluate_noteref_field(
    bookmark: &str,
    relative_position: bool,
    input: &SimpleFieldInput<'_>,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let bm = ctx.settlement.bookmarks.get(bookmark)?;
    if relative_position {
        return resolve_relative_position(bm, ctx);
    }
    let cached = tokens_plain_text(input.cached_tokens);
    if !cached.is_empty() {
        Some(cached)
    } else {
        None
    }
}

pub(super) fn evaluate_mail_merge_field(
    kind: &FieldKind,
    switches: &GeneralFieldSwitches,
    ctx: &mut FieldEvalCtx<'_>,
) -> Option<String> {
    let preview = ctx.mail_merge_preview?;
    let active_rec = preview.records.get(ctx.runtime.mail_merge_record_offset);
    match kind {
        FieldKind::MergeField(args) => {
            let raw = active_rec
                .and_then(|rec| {
                    resolve_merge_field_in_record(
                        rec,
                        &preview.field_map,
                        &args.field_name,
                        args.mapped,
                    )
                })
                .unwrap_or_default();
            let formatted_val = apply_general_switches_to_text(raw, switches, true);
            Some(format_merge_field_with_affixes(
                &formatted_val,
                args.before.as_deref(),
                args.after.as_deref(),
                args.vertical_formatting,
            ))
        }
        FieldKind::Next => {
            ctx.runtime.mail_merge_record_offset =
                ctx.runtime.mail_merge_record_offset.saturating_add(1);
            Some(String::new())
        }
        FieldKind::NextIf { expr1, op, expr2 } => {
            if eval_compare_condition(expr1, op, expr2).unwrap_or(false) {
                ctx.runtime.mail_merge_record_offset =
                    ctx.runtime.mail_merge_record_offset.saturating_add(1);
            }
            Some(String::new())
        }
        FieldKind::SkipIf { expr1, op, expr2 } => {
            if eval_compare_condition(expr1, op, expr2).unwrap_or(false) {
                ctx.runtime.mail_merge_skipped = true;
            }
            Some(String::new())
        }
        FieldKind::MergeRec { format, picture } => {
            let rec_num = preview.record_number.saturating_add(
                u32::try_from(ctx.runtime.mail_merge_record_offset).unwrap_or(u32::MAX),
            );
            Some(format_number_or_picture(
                rec_num,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::MergeSeq { format, picture } => Some(format_number_or_picture(
            preview.merge_seq.max(1),
            (*format).unwrap_or(NumberFormat::Decimal),
            picture.as_deref(),
        )),
        FieldKind::AddressBlock(args) => {
            let empty = BTreeMap::new();
            let rec = active_rec.unwrap_or(&empty);
            Some(assemble_address_block(rec, &preview.field_map, args))
        }
        FieldKind::GreetingLine(args) => {
            let empty = BTreeMap::new();
            let rec = active_rec.unwrap_or(&empty);
            Some(assemble_greeting_line(rec, &preview.field_map, args))
        }
        _ => None,
    }
}

pub(super) fn evaluate_citation_field(
    tag: &str,
    pages: Option<&str>,
    suppress_author: bool,
    suppress_year: bool,
    suppress_title: bool,
    ctx: &mut FieldEvalCtx<'_>,
) -> Option<String> {
    if !tag.is_empty()
        && !ctx
            .extra_citation_tags
            .iter()
            .any(|existing| existing == tag)
    {
        ctx.extra_citation_tags.push(tag.to_owned());
    }
    let bib = ctx.bibliography?;
    let source = bib.sources.get(tag)?;
    let ieee_index = if bib.selected_style == CitationStyle::Ieee {
        if ctx.is_pass_two {
            let pos = ctx
                .settlement
                .cited_tags
                .iter()
                .filter(|cited| bib.sources.contains_key(cited.as_str()))
                .position(|cited| cited == tag);
            Some(pos.map_or(1, |idx| idx + 1))
        } else {
            Some(1)
        }
    } else {
        None
    };
    Some(format_inline_citation(
        source,
        bib.selected_style,
        ieee_index,
        pages,
        suppress_author,
        suppress_year,
        suppress_title,
    ))
}

pub(super) fn resolve_styleref(
    style_name: &str,
    last_on_page: bool,
    number_only: bool,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let raw_key = style_name.trim().to_ascii_lowercase();
    let lookup_key = if matches!(
        raw_key.as_str(),
        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
    ) {
        format!("heading {raw_key}")
    } else {
        raw_key.clone()
    };
    let canonical = ctx
        .style_aliases
        .get(&lookup_key)
        .or_else(|| ctx.style_aliases.get(&format!("heading{raw_key}")))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| lookup_key.clone());
    let occ_map = if number_only {
        &ctx.settlement.style_number_occurrences
    } else {
        &ctx.settlement.style_occurrences
    };
    let entries = occ_map
        .get(&canonical)
        .or_else(|| occ_map.get(&lookup_key))
        .or_else(|| occ_map.get(&raw_key))?;
    let page = ctx.page_info.page_index;
    let on_page: Vec<&str> = entries
        .iter()
        .filter(|(p, _)| *p == page)
        .map(|(_, t)| t.as_str())
        .collect();
    if !on_page.is_empty() {
        return Some(
            if last_on_page {
                on_page.last()
            } else {
                on_page.first()
            }
            .copied()
            .unwrap_or_default()
            .to_owned(),
        );
    }
    entries
        .iter()
        .rev()
        .find(|(p, _)| *p <= page)
        .map(|(_, t)| t.clone())
}

pub(crate) fn resolve_chapter_prefix(
    chap_style: Option<u8>,
    chap_sep: crate::section::ChapterSep,
    page_index: usize,
    settlement: &FieldSettlementState,
    style_aliases: &BTreeMap<String, String>,
) -> Option<String> {
    let lvl = chap_style.filter(|&l| (1..=9).contains(&l))?;
    let name_key = format!("heading {lvl}");
    let id_key = format!("heading{lvl}");
    let canonical = style_aliases
        .get(&name_key)
        .or_else(|| style_aliases.get(&id_key))
        .map(|s| s.to_ascii_lowercase());
    let entries = canonical
        .as_deref()
        .and_then(|c| settlement.style_number_occurrences.get(c))
        .or_else(|| settlement.style_number_occurrences.get(&name_key))
        .or_else(|| settlement.style_number_occurrences.get(&id_key))
        .or_else(|| settlement.heading_number_occurrences.get(&lvl))?;
    let active = entries
        .iter()
        .find(|(p, _)| *p == page_index)
        .or_else(|| entries.iter().rev().find(|(p, _)| *p < page_index))
        .map(|(_, num)| num.trim())
        .filter(|s| !s.is_empty())?;
    Some(format!("{active}{}", chap_sep.as_str()))
}

pub(crate) fn format_page_number_with_chapter(
    display_page_number: u32,
    spec: &crate::section::SectionSpec,
    page_index: usize,
    settlement: &FieldSettlementState,
    style_aliases: &BTreeMap<String, String>,
) -> (String, Option<String>) {
    let base = format_number_or_picture(display_page_number, spec.pg_num_fmt, None);
    let prefix = resolve_chapter_prefix(
        spec.pg_num_chap_style,
        spec.pg_num_chap_sep,
        page_index,
        settlement,
        style_aliases,
    );
    let formatted = if let Some(ref p) = prefix {
        format!("{p}{base}")
    } else {
        base
    };
    (formatted, prefix)
}

pub(super) fn wildcard_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut match_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            match_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub(super) fn eval_compare_condition(expr1: &str, op: &str, expr2: &str) -> Option<bool> {
    if !is_valid_compare_op(op) {
        return None;
    }
    if let (Ok(a), Ok(b)) = (
        <f64 as lexical_parse_float::FromLexical>::from_lexical(expr1.trim().as_bytes()),
        <f64 as lexical_parse_float::FromLexical>::from_lexical(expr2.trim().as_bytes()),
    ) && a.is_finite()
        && b.is_finite()
    {
        let eq = (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1e-12);
        return Some(match op {
            "=" | "==" => eq,
            "<>" | "!=" => !eq,
            "<" => a < b && !eq,
            "<=" => a < b || eq,
            ">" => a > b && !eq,
            ">=" => a > b || eq,
            _ => return None,
        });
    }
    let has_wild = expr2.contains(['*', '?']);
    Some(match op {
        "=" | "==" => {
            if has_wild {
                wildcard_match(expr1, expr2)
            } else {
                expr1 == expr2
            }
        }
        "<>" | "!=" => {
            if has_wild {
                !wildcard_match(expr1, expr2)
            } else {
                expr1 != expr2
            }
        }
        "<" => expr1 < expr2,
        "<=" => expr1 <= expr2,
        ">" => expr1 > expr2,
        ">=" => expr1 >= expr2,
        _ => return None,
    })
}

pub(super) fn evaluate_filesize_field(
    kilobytes: bool,
    megabytes: bool,
    format: Option<NumberFormat>,
    picture: Option<&str>,
    ctx: &FieldEvalCtx<'_>,
) -> Option<String> {
    let raw_bytes = ctx
        .metadata
        .custom_properties
        .get("filesize")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .or(ctx.package_byte_size)?;
    let divisor = if megabytes {
        1_048_576.0
    } else if kilobytes {
        1_024.0
    } else {
        1.0
    };
    let scaled = raw_bytes as f64 / divisor;
    if let Some(pic) = picture
        && let Some(formatted) = format_numeric_picture(scaled, pic)
    {
        return Some(formatted);
    }
    if format.is_none() || format == Some(NumberFormat::Decimal) {
        let rounded_u64 = scaled.round().clamp(0.0, 1e15) as u64;
        return Some(rounded_u64.to_string());
    }
    let rounded = scaled.round().clamp(0.0, f64::from(u32::MAX)) as u32;
    Some(format_number_or_picture(
        rounded,
        format.unwrap_or(NumberFormat::Decimal),
        None,
    ))
}

pub(super) fn derive_initials_from_name(name: &str) -> String {
    let mut out = String::new();
    for word in name.split_whitespace().take(3) {
        if let Some(ch) = word.chars().next() {
            for uc in ch.to_uppercase() {
                out.push(uc);
            }
        }
    }
    if out.is_empty() { "U".to_owned() } else { out }
}
