use super::{
    AppliedOpSummary, Arc, DropCapMode, DropCapSpec, NodeId, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, RunLanguageSpec,
    SetParagraphPropsInput, SetRunLanguageInput, SetRunTypographyInput, SiblingPara,
    StoreRejection, TreeDocOp, WmlBuilder, XmlNamespace, ancestor_sdt_lock,
    apply_clear_paragraph_mark_typography, apply_insert_ruby, apply_remove_ruby,
    apply_set_document_language, apply_set_drop_cap, apply_set_emphasis_mark, apply_set_list_level,
    apply_set_list_numbering, apply_set_paragraph_borders, apply_set_paragraph_mark_properties,
    apply_set_paragraph_properties, apply_set_paragraph_tab_stops, apply_set_run_language,
    apply_set_run_properties, apply_set_run_typography, apply_update_ruby, clone_subtree_fresh_ids,
    find_ppr, find_rpr, has_revision_ancestor, is_rpr, is_transparent_inline_wrapper,
    ppr_has_revision_markup, project_final_paragraph_text, sort_property_children,
    subtree_has_locked_sdt, subtree_has_revision_markup, upsert_wml_attr,
};

pub(crate) fn apply_formatting_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::SetRunProperties {
            paragraph_id,
            start,
            end,
            properties,
        } => apply_set_run_properties(
            pkg,
            index,
            target_part,
            (*paragraph_id, *start, *end, properties),
            alloc,
        ),
        TreeDocOp::SetRunLanguage {
            paragraph_id,
            start,
            end,
            lang,
            east_asia,
            bidi,
            no_proof,
        } => apply_set_run_language(
            pkg,
            index,
            target_part,
            &SetRunLanguageInput {
                paragraph_id: *paragraph_id,
                start: *start,
                end: *end,
                lang: lang.as_ref(),
                east_asia: east_asia.as_ref(),
                bidi: bidi.as_ref(),
                no_proof: *no_proof,
            },
            alloc,
        ),
        TreeDocOp::SetDocumentLanguage {
            lang,
            east_asia,
            bidi,
            no_proof,
        } => apply_set_document_language(
            pkg,
            index,
            target_part,
            RunLanguageSpec {
                lang: lang.as_ref().map(|o| o.as_deref()),
                east_asia: east_asia.as_ref().map(|o| o.as_deref()),
                bidi: bidi.as_ref().map(|o| o.as_deref()),
                no_proof: *no_proof,
            },
            alloc,
        ),
        TreeDocOp::SetRunTypography {
            paragraph_id,
            start,
            end,
            opentype,
            variations,
            char_scale_pct,
            kerning_min_half_pt,
        } => apply_set_run_typography(
            pkg,
            index,
            target_part,
            &SetRunTypographyInput {
                paragraph_id: *paragraph_id,
                start: *start,
                end: *end,
                opentype: *opentype,
                variations: variations.as_deref(),
                char_scale_pct: *char_scale_pct,
                kerning_min_half_pt: *kerning_min_half_pt,
            },
            alloc,
        ),
        TreeDocOp::SetEmphasisMark {
            paragraph_id,
            start,
            end,
            mark,
        } => apply_set_emphasis_mark(
            pkg,
            index,
            target_part,
            (*paragraph_id, *start, *end, *mark),
            alloc,
        ),
        TreeDocOp::InsertRuby {
            paragraph_id,
            start,
            end,
            spec,
        } => apply_insert_ruby(
            pkg,
            index,
            target_part,
            (*paragraph_id, *start, *end, spec),
            alloc,
        ),
        TreeDocOp::UpdateRuby {
            paragraph_id,
            ruby_node_id,
            spec,
        } => apply_update_ruby(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *ruby_node_id,
            spec,
            alloc,
        ),
        TreeDocOp::RemoveRuby {
            paragraph_id,
            ruby_node_id,
        } => apply_remove_ruby(pkg, index, target_part, *paragraph_id, *ruby_node_id, alloc),
        TreeDocOp::SetParagraphProperties {
            paragraph_id,
            properties,
            suppress_line_numbers,
            suppress_auto_hyphens,
        } => apply_set_paragraph_properties(
            pkg,
            index,
            target_part,
            &SetParagraphPropsInput {
                paragraph_id: *paragraph_id,
                properties,
                suppress_line_numbers: *suppress_line_numbers,
                suppress_auto_hyphens: *suppress_auto_hyphens,
            },
            alloc,
        ),
        TreeDocOp::SetParagraphMarkProperties {
            paragraph_id,
            properties,
        } => apply_set_paragraph_mark_properties(
            pkg,
            index,
            target_part,
            *paragraph_id,
            properties,
            alloc,
        ),
        TreeDocOp::ClearParagraphMarkTypography { paragraph_id } => {
            apply_clear_paragraph_mark_typography(pkg, index, target_part, *paragraph_id, alloc)
        }
        TreeDocOp::SetParagraphTabStops {
            paragraph_id,
            stops,
            in_force_positions_twips,
        } => apply_set_paragraph_tab_stops(
            pkg,
            index,
            target_part,
            *paragraph_id,
            stops,
            in_force_positions_twips,
            alloc,
        ),
        TreeDocOp::SetParagraphBorders {
            paragraph_id,
            edges,
        } => apply_set_paragraph_borders(pkg, index, target_part, *paragraph_id, edges, alloc),
        TreeDocOp::SetDropCap { paragraph_id, spec } => {
            apply_set_drop_cap(pkg, index, target_part, *paragraph_id, spec, alloc)
        }
        TreeDocOp::SetListLevel {
            paragraph_id,
            level,
        } => apply_set_list_level(pkg, index, target_part, *paragraph_id, *level, alloc),
        TreeDocOp::SetListNumbering {
            paragraph_id,
            num_id,
            level,
            list_kind,
        } => apply_set_list_numbering(
            pkg,
            index,
            target_part,
            (
                *paragraph_id,
                num_id.as_deref(),
                level.unwrap_or(0),
                list_kind.unwrap_or_default(),
            ),
            alloc,
        ),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-formatting op in apply_formatting_op".to_owned(),
        )),
    }
}

/// Reads a `<w:framePr w:dropCap="..."/>` specification and run font override from `para`.
pub fn read_drop_cap_spec(para: &OoxmlElement) -> Option<DropCapSpec> {
    let (_, ppr) = find_ppr(para)?;
    let frame_pr = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("framePr"))?;
    let mode = match frame_pr.wml_attr("dropCap") {
        Some("drop") => DropCapMode::Dropped,
        Some("margin") => DropCapMode::InMargin,
        _ => return None,
    };
    let lines = frame_pr
        .wml_attr("lines")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(DropCapSpec::DEFAULT_LINES)
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let distance_twips = frame_pr
        .wml_attr("hSpace")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0)
        .clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
    let text = project_final_paragraph_text(para);
    let char_count = count_graphemes(&text)
        .max(usize::from(DropCapSpec::MIN_CHARS))
        .min(usize::from(DropCapSpec::MAX_CHARS)) as u8;
    let font_family = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(extract_run_font_family);
    Some(DropCapSpec {
        mode,
        lines,
        distance_twips,
        char_count,
        font_family,
    })
}

pub(super) fn extract_run_font_family(elem: &Arc<OoxmlElement>) -> Option<String> {
    if elem.is_wml("r") {
        let (_, rpr) = find_rpr(elem)?;
        let r_fonts = rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rFonts"))?;
        return r_fonts
            .wml_attr("ascii")
            .or_else(|| r_fonts.wml_attr("hAnsi"))
            .or_else(|| r_fonts.wml_attr("cs"))
            .filter(|s| !s.trim().is_empty())
            .map(ToOwned::to_owned);
    }
    if is_transparent_inline_wrapper(elem) {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(extract_run_font_family);
    }
    None
}

pub(super) fn is_grapheme_control(ch: char) -> bool {
    ch == '\r' || ch == '\n' || ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')
}

pub(super) fn is_grapheme_extend(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0981..=0x0983
            | 0x09BC
            | 0x09BE..=0x09C4
            | 0x09CD
            | 0x09D7
            | 0x09E2..=0x09E3
            | 0x0A01..=0x0A03
            | 0x0A3C
            | 0x0A3E..=0x0A4D
            | 0x0A70..=0x0A71
            | 0x0B82
            | 0x0BBE..=0x0BC2
            | 0x0BC6..=0x0BC8
            | 0x0BCA..=0x0BCD
            | 0x0BD7
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200C
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFF9E..=0xFF9F
            | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

pub(super) fn is_extended_pictographic(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x21AA
            | 0x2300..=0x23FF
            | 0x24C2
            | 0x25AA..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934..=0x2935
            | 0x2B00..=0x2BFF
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

pub(super) fn hangul_jamo_continues(prev: char, cur: char) -> bool {
    let p = prev as u32;
    let c = cur as u32;
    let is_l = |x: u32| matches!(x, 0x1100..=0x115F | 0xA960..=0xA97C);
    let is_v = |x: u32| matches!(x, 0x1160..=0x11A7 | 0xD7B0..=0xD7C6);
    let is_t = |x: u32| matches!(x, 0x11A8..=0x11FF | 0xD7CB..=0xD7FB);
    let is_lv = |x: u32| (0xAC00..=0xD7A3).contains(&x) && (x - 0xAC00).is_multiple_of(28);
    let is_lvt = |x: u32| (0xAC00..=0xD7A3).contains(&x) && !(x - 0xAC00).is_multiple_of(28);
    (is_l(p) && (is_l(c) || is_v(c) || is_lv(c) || is_lvt(c)))
        || ((is_lv(p) || is_v(p)) && (is_v(c) || is_t(c)))
        || ((is_lvt(p) || is_t(p)) && is_t(c))
}

pub(super) fn grapheme_bounds_utf16(text: &str) -> Vec<usize> {
    let mut bounds = vec![0usize];
    let mut prev_opt: Option<char> = None;
    let mut ri_odd = false;
    let mut ext_pic_chain = false;
    let mut ext_pic_zwj = false;
    let mut utf16_pos = 0usize;

    for ch in text.chars() {
        let is_ri = matches!(ch as u32, 0x1F1E6..=0x1F1FF);
        let is_zwj = ch == '\u{200D}';
        let is_ext = is_grapheme_extend(ch);
        let is_ep = is_extended_pictographic(ch);

        if let Some(prev) = prev_opt {
            let no_break = (prev == '\r' && ch == '\n')
                || (!is_grapheme_control(prev)
                    && !is_grapheme_control(ch)
                    && (is_ext
                        || is_zwj
                        || hangul_jamo_continues(prev, ch)
                        || (ext_pic_zwj && is_ep)
                        || (ri_odd && is_ri)));
            if !no_break {
                bounds.push(utf16_pos);
                ri_odd = false;
                ext_pic_chain = false;
                ext_pic_zwj = false;
            }
        }
        if is_ri {
            ri_odd = !ri_odd;
        } else {
            ri_odd = false;
        }
        if is_ep {
            ext_pic_chain = true;
            ext_pic_zwj = false;
        } else if is_zwj {
            ext_pic_zwj = ext_pic_chain;
        } else if !is_ext {
            ext_pic_chain = false;
            ext_pic_zwj = false;
        }
        prev_opt = Some(ch);
        utf16_pos += ch.len_utf16();
    }
    if utf16_pos > 0 {
        bounds.push(utf16_pos);
    }
    bounds
}

pub(super) fn count_graphemes(text: &str) -> usize {
    grapheme_bounds_utf16(text).len().saturating_sub(1)
}

pub(super) fn nth_grapheme_utf16_offset(text: &str, count: usize) -> usize {
    let bounds = grapheme_bounds_utf16(text);
    bounds
        .get(count)
        .copied()
        .unwrap_or_else(|| bounds.last().copied().unwrap_or(0))
}

pub(super) fn check_drop_cap_para_editable(
    part: &OoxmlPart,
    index: &PartIndex,
    para_id: NodeId,
    para: &OoxmlElement,
) -> Result<(), StoreRejection> {
    if has_revision_ancestor(part, index, para_id)
        || subtree_has_revision_markup(para)
        || ppr_has_revision_markup(para)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, para_id);
    if lock.content_locked || lock.wrapper_locked || lock.data_bound || subtree_has_locked_sdt(para)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(())
}

/// Returns `true` for non-content point/range/proof marker elements that may appear between sibling paragraphs.
#[must_use]
pub fn is_non_content_block_marker(elem: &OoxmlElement) -> bool {
    matches!(elem.kind, NodeKind::BookmarkStart | NodeKind::BookmarkEnd)
        || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "bookmarkStart"
                    | "bookmarkEnd"
                    | "commentRangeStart"
                    | "commentRangeEnd"
                    | "moveFromRangeStart"
                    | "moveFromRangeEnd"
                    | "moveToRangeStart"
                    | "moveToRangeEnd"
                    | "proofErr"
                    | "permStart"
                    | "permEnd"
                    | "customXmlInsRangeStart"
                    | "customXmlInsRangeEnd"
                    | "customXmlDelRangeStart"
                    | "customXmlDelRangeEnd"
                    | "customXmlMoveFromRangeStart"
                    | "customXmlMoveFromRangeEnd"
                    | "customXmlMoveToRangeStart"
                    | "customXmlMoveToRangeEnd"
            ))
}

pub(super) fn resolve_drop_cap_pair<'a>(
    children: &'a [OoxmlNode],
    target_idx: usize,
    target: &'a Arc<OoxmlElement>,
) -> (Option<SiblingPara<'a>>, Option<SiblingPara<'a>>) {
    if read_drop_cap_spec(target).is_some() {
        let next_body = children
            .iter()
            .enumerate()
            .skip(target_idx + 1)
            .filter_map(|(i, n)| n.as_element().map(|e| (i, e)))
            .find(|(_, e)| !is_non_content_block_marker(e))
            .filter(|(_, e)| {
                (e.kind == NodeKind::Paragraph || e.is_wml("p")) && read_drop_cap_spec(e).is_none()
            });
        return (Some((target_idx, target)), next_body);
    }
    let prev_frame = children[..target_idx]
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(i, n)| n.as_element().map(|e| (i, e)))
        .find(|(_, e)| !is_non_content_block_marker(e))
        .filter(|(_, e)| {
            (e.kind == NodeKind::Paragraph || e.is_wml("p")) && read_drop_cap_spec(e).is_some()
        });
    (prev_frame, Some((target_idx, target)))
}

pub(super) fn build_or_update_frame_pr(
    existing: Option<&Arc<OoxmlElement>>,
    spec: &DropCapSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let drop_cap_val = match spec.mode {
        DropCapMode::Dropped => "drop",
        DropCapMode::InMargin => "margin",
        DropCapMode::None => "none",
    };
    let lines_val = spec.lines.to_string();
    let hspace_val = spec.distance_twips.to_string();
    let mut attrs = existing.map(|e| e.attributes.to_vec()).unwrap_or_default();
    attrs = upsert_wml_attr(&attrs, "dropCap", drop_cap_val.to_owned(), builder);
    attrs = upsert_wml_attr(&attrs, "lines", lines_val, builder);
    attrs = upsert_wml_attr(&attrs, "hSpace", hspace_val, builder);
    attrs = upsert_wml_attr(&attrs, "wrap", "around".to_owned(), builder);
    attrs = upsert_wml_attr(&attrs, "vAnchor", "text".to_owned(), builder);
    attrs = upsert_wml_attr(&attrs, "hAnchor", "text".to_owned(), builder);
    if let Some(prev) = existing {
        prev.with_attributes(attrs)
    } else {
        builder.elem(
            alloc.alloc(),
            NodeKind::Generic,
            "framePr",
            attrs,
            Vec::new(),
        )
    }
}

pub(super) fn set_paragraph_frame_pr(
    para: &Arc<OoxmlElement>,
    spec: Option<&DropCapSpec>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut next_children = para.children.to_vec();
    match find_ppr(para) {
        Some((ppr_idx, ppr)) => {
            let existing_frame = ppr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("framePr"));
            let mut ppr_children: Vec<OoxmlNode> = ppr
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("framePr")))
                .cloned()
                .collect();
            if let Some(dc) = spec {
                let frame_pr = build_or_update_frame_pr(existing_frame, dc, builder, alloc);
                ppr_children.push(OoxmlNode::Element(frame_pr));
                ppr_children = sort_property_children("pPr", ppr_children);
            }
            if ppr_children.is_empty() {
                next_children.remove(ppr_idx);
            } else {
                next_children[ppr_idx] = OoxmlNode::Element(ppr.with_children(ppr_children));
            }
        }
        None => {
            if let Some(dc) = spec {
                let frame_pr = build_or_update_frame_pr(None, dc, builder, alloc);
                let ppr = builder.elem(
                    alloc.alloc(),
                    NodeKind::ParagraphProperties,
                    "pPr",
                    Vec::new(),
                    vec![OoxmlNode::Element(frame_pr)],
                );
                next_children.insert(0, OoxmlNode::Element(ppr));
            }
        }
    }
    para.with_children(next_children)
}

pub(super) fn build_frame_ppr_from_body(
    body_ppr: Option<&Arc<OoxmlElement>>,
    spec: &DropCapSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut ppr_children = Vec::new();
    if let Some(ppr) = body_ppr {
        for child in &ppr.children {
            if let Some(ce) = child.as_element()
                && (ce.is_wml("pStyle") || ce.is_wml("bidi") || is_rpr(ce))
            {
                ppr_children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    let frame_pr = build_or_update_frame_pr(None, spec, builder, alloc);
    ppr_children.push(OoxmlNode::Element(frame_pr));
    ppr_children = sort_property_children("pPr", ppr_children);
    builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        ppr_children,
    )
}

pub(super) fn apply_font_family_to_rpr_children(
    rpr: Option<&Arc<OoxmlElement>>,
    font_family: Option<&str>,
    strip_when_none: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    match (rpr, font_family) {
        (Some(existing), Some(fam)) => {
            let existing_rf = existing
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("rFonts"));
            let mut attrs = existing_rf
                .map(|e| e.attributes.to_vec())
                .unwrap_or_default();
            attrs = upsert_wml_attr(&attrs, "ascii", fam.to_owned(), builder);
            attrs = upsert_wml_attr(&attrs, "hAnsi", fam.to_owned(), builder);
            attrs = upsert_wml_attr(&attrs, "cs", fam.to_owned(), builder);
            let r_fonts = existing_rf
                .map(|e| e.with_attributes(attrs.clone()))
                .unwrap_or_else(|| {
                    builder.elem(
                        alloc.alloc(),
                        NodeKind::Generic,
                        "rFonts",
                        attrs,
                        Vec::new(),
                    )
                });
            let mut children: Vec<OoxmlNode> = existing
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rFonts")))
                .cloned()
                .collect();
            children.push(OoxmlNode::Element(r_fonts));
            let sorted = sort_property_children("rPr", children);
            Some(existing.with_children(sorted))
        }
        (None, Some(fam)) => {
            let r_fonts = builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "rFonts",
                vec![
                    builder.attr("ascii", fam),
                    builder.attr("hAnsi", fam),
                    builder.attr("cs", fam),
                ],
                Vec::new(),
            );
            Some(builder.elem(
                alloc.alloc(),
                NodeKind::RunProperties,
                "rPr",
                Vec::new(),
                vec![OoxmlNode::Element(r_fonts)],
            ))
        }
        (Some(existing), None) if strip_when_none => {
            let children: Vec<OoxmlNode> = existing
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rFonts")))
                .cloned()
                .collect();
            if children.is_empty() {
                None
            } else {
                Some(existing.with_children(children))
            }
        }
        (existing, None) => existing.cloned(),
    }
}

pub(super) fn apply_font_family_to_node(
    node: OoxmlNode,
    font_family: Option<&str>,
    strip_when_none: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let Some(elem) = node.as_element() else {
        return node;
    };
    if elem.is_wml("r") {
        let mut next_children = elem.children.to_vec();
        let rpr_hit = find_rpr(elem).map(|(i, r)| (i, Arc::clone(r)));
        match rpr_hit {
            Some((rpr_idx, rpr)) => {
                match apply_font_family_to_rpr_children(
                    Some(&rpr),
                    font_family,
                    strip_when_none,
                    builder,
                    alloc,
                ) {
                    Some(updated) => next_children[rpr_idx] = OoxmlNode::Element(updated),
                    None => {
                        next_children.remove(rpr_idx);
                    }
                }
            }
            None => {
                if let Some(updated) = apply_font_family_to_rpr_children(
                    None,
                    font_family,
                    strip_when_none,
                    builder,
                    alloc,
                ) {
                    next_children.insert(0, OoxmlNode::Element(updated));
                }
            }
        }
        return OoxmlNode::Element(elem.with_children(next_children));
    }
    if is_transparent_inline_wrapper(elem) {
        let next_children = elem
            .children
            .iter()
            .cloned()
            .map(|c| apply_font_family_to_node(c, font_family, strip_when_none, builder, alloc))
            .collect();
        return OoxmlNode::Element(elem.with_children(next_children));
    }
    node
}

pub(super) fn apply_font_family_to_nodes(
    nodes: Vec<OoxmlNode>,
    font_family: Option<&str>,
    strip_when_none: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    nodes
        .into_iter()
        .map(|n| apply_font_family_to_node(n, font_family, strip_when_none, builder, alloc))
        .collect()
}
