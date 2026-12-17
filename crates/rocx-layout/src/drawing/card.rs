use super::{
    Arc, AttachmentCardKind, CardTextRunSpec, CropRectFraction, DrawingBox, EMU_PER_PT,
    EmbeddedObjectKind, EmbeddedObjectSummary, FontFallbackSpec, GlyphPositionSlot,
    InlineAttachmentCard, LegacyTextEffects, MAX_DRAWING_EXTENT_PT, MAX_THEME_SEARCH_NODES,
    MediaProbeMap, NodeId, OLE_OFFICE_NS, OoxmlElement, OoxmlNode, OoxmlPackage, PartId,
    PositionedRun, PositionedRunExtras, PositionedRunKind, ROCX_EXT_NS, Rect,
    ResolvedInlineDrawing, RgbColor, Script, ShapeStrokeDash, ShapingOptions, TextMeasurer,
    UnderlineStyle, VerticalAlign, WspParaStyle, XmlNamespace, any_rel_attr, attr_opt_i64,
    attr_str, find_child_local, find_descendant_named, find_element_in_part, lookup_preprobed,
    parse_css_length_pt, parse_css_props, parse_twips_f64_opt, preprobed_natural_pt,
    probe_image_natural_size_pt, read_embedded_object_summary, resolve_rel_target,
};

pub(super) fn extract_wsp_txbx_runs(
    wsp: &OoxmlElement,
    content: &OoxmlElement,
    box_rect: Rect,
    part_id: &PartId,
    measurer: &dyn TextMeasurer,
) -> Vec<PositionedRun> {
    let body_pr = find_child_local(wsp, "bodyPr");
    let ins_l = attr_opt_i64(body_pr, "lIns").map_or(7.2, |v| (v.max(0) as f64) / EMU_PER_PT);
    let ins_r = attr_opt_i64(body_pr, "rIns").map_or(7.2, |v| (v.max(0) as f64) / EMU_PER_PT);
    let ins_t = attr_opt_i64(body_pr, "tIns").map_or(3.6, |v| (v.max(0) as f64) / EMU_PER_PT);
    let ins_b = attr_opt_i64(body_pr, "bIns").map_or(3.6, |v| (v.max(0) as f64) / EMU_PER_PT);
    let v_anchor = attr_str(body_pr.unwrap_or(wsp), "anchor").unwrap_or("t");
    let wrap_w = (box_rect.width() - ins_l - ins_r).max(12.0);
    let avail_h = (box_rect.height() - ins_t - ins_b).max(8.0);

    let mut paras = Vec::new();
    collect_wsp_paragraphs(content, 0, &mut paras);
    let mut laid_lines = Vec::new();
    for para in paras.into_iter().take(64) {
        let p = extract_wsp_para_text_and_style(para);
        if p.text.is_empty() {
            continue;
        }
        let line0_left = (p.indent_left_pt + p.first_line_pt).max(0.0);
        let cont_left = p.indent_left_pt.max(0.0);
        let right_ind = p.indent_right_pt.max(0.0);
        let line_wrap_w = (wrap_w - cont_left.max(line0_left) - right_ind).max(12.0);
        let lines = wrap_wsp_text_lines(
            measurer,
            &p.text,
            f64::from(p.font_size_pt),
            p.bold,
            line_wrap_w,
        );
        for (line_idx, line_str) in lines.into_iter().enumerate() {
            if let Some(shaped) = crate::smartart::shape_text_line(
                measurer,
                &line_str,
                f64::from(p.font_size_pt),
                p.bold,
            ) {
                let eff_left = if line_idx == 0 { line0_left } else { cont_left };
                laid_lines.push((
                    line_str,
                    shaped,
                    p.font_size_pt,
                    p.bold,
                    p.color,
                    p.align,
                    eff_left,
                    right_ind,
                ));
            }
        }
    }
    if laid_lines.is_empty() {
        return Vec::new();
    }

    let total_h: f64 = laid_lines
        .iter()
        .map(|(_, _, sz, _, _, _, _, _)| f64::from(*sz) * 1.2)
        .sum();
    let mut y = match v_anchor {
        "ctr" => box_rect.y0 + ins_t + ((avail_h - total_h) * 0.5).max(0.0),
        "b" => box_rect.y1 - ins_b - total_h.min(avail_h),
        _ => box_rect.y0 + ins_t,
    };
    let mut out = Vec::with_capacity(laid_lines.len());
    for (line_str, shaped, sz, bold, color, align, eff_left, right_ind) in laid_lines {
        let line_h = f64::from(sz) * 1.2;
        if y + f64::from(sz) * 0.5 > box_rect.y1 + 2.0 {
            break;
        }
        let baseline_y = y + f64::from(sz) * 0.85;
        let line_x0 = box_rect.x0 + ins_l + eff_left;
        let line_avail = (wrap_w - eff_left - right_ind).max(12.0);
        let x0 = match align {
            'c' => line_x0 + ((line_avail - shaped.width_pt) * 0.5).max(0.0),
            'r' => (box_rect.x1 - ins_r - right_ind - shaped.width_pt).max(line_x0),
            _ => line_x0,
        };
        out.push(build_card_positioned_run(
            &CardTextRunSpec {
                part_id,
                node_id: wsp.id,
                text: &line_str,
                x_pt: x0,
                baseline_y_pt: baseline_y,
                font_size_pt: sz,
                bold,
                color,
            },
            &shaped,
        ));
        y += line_h;
    }
    out
}

pub(super) fn collect_wsp_paragraphs<'a>(
    parent: &'a OoxmlElement,
    depth: usize,
    out: &mut Vec<&'a OoxmlElement>,
) {
    if depth > 16 || out.len() >= 128 {
        return;
    }
    for child in &parent.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("p") {
            out.push(el);
        } else if el.is_wml("sdt") || el.is_wml("sdtContent") {
            collect_wsp_paragraphs(el, depth + 1, out);
        }
    }
}

pub(super) fn extract_wsp_para_text_and_style(para: &OoxmlElement) -> WspParaStyle {
    let p_pr = find_child_local(para, "pPr");
    let align = p_pr
        .and_then(|p| find_child_local(p, "jc"))
        .and_then(|jc| attr_str(jc, "val"))
        .map_or('l', |v| match v {
            "center" => 'c',
            "right" | "end" => 'r',
            _ => 'l',
        });
    let ind_el = p_pr.and_then(|p| find_child_local(p, "ind"));
    let indent_left_pt = ind_el
        .and_then(|ind| {
            parse_twips_f64_opt(ind, "left").or_else(|| parse_twips_f64_opt(ind, "start"))
        })
        .unwrap_or(0.0);
    let indent_right_pt = ind_el
        .and_then(|ind| {
            parse_twips_f64_opt(ind, "right").or_else(|| parse_twips_f64_opt(ind, "end"))
        })
        .unwrap_or(0.0);
    let first_line_pt = ind_el
        .and_then(|ind| {
            parse_twips_f64_opt(ind, "firstLine")
                .or_else(|| parse_twips_f64_opt(ind, "hanging").map(|v| -v))
        })
        .unwrap_or(0.0);
    let mut size_pt = p_pr
        .and_then(|p| find_child_local(p, "rPr"))
        .and_then(|r| find_child_local(r, "sz"))
        .and_then(|s| attr_opt_i64(Some(s), "val"))
        .filter(|&v| v > 0)
        .map_or(11.0_f32, |v| (v as f32) * 0.5);
    let mut bold = false;
    let mut color = RgbColor::new(0, 0, 0);
    let mut text = String::new();
    let mut styled = false;

    for child in &para.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        let run_el = if el.is_wml("r") {
            Some(el.as_ref())
        } else {
            None
        };
        if let Some(r) = run_el {
            if !styled {
                styled = true;
                if let Some(rpr) = find_child_local(r, "rPr") {
                    if let Some(v) = find_child_local(rpr, "sz")
                        .and_then(|s| attr_opt_i64(Some(s), "val"))
                        .filter(|&v| v > 0)
                    {
                        size_pt = (v as f32) * 0.5;
                    }
                    bold = find_child_local(rpr, "b").is_some_and(|b| {
                        attr_str(b, "val") != Some("0") && attr_str(b, "val") != Some("false")
                    });
                    if let Some(hex) =
                        find_child_local(rpr, "color").and_then(|c| attr_str(c, "val"))
                        && let Some(rgb) = RgbColor::from_hex(hex)
                    {
                        color = rgb;
                    }
                }
            }
            for rc in &r.children {
                if let Some(re) = rc.as_element() {
                    if re.is_wml("t") {
                        for n in &re.children {
                            if let OoxmlNode::Text(t) = n {
                                text.push_str(&t.value);
                            }
                        }
                    } else if re.is_wml("tab") || re.is_wml("br") {
                        text.push(' ');
                    }
                }
            }
        }
    }
    WspParaStyle {
        text: text.trim().to_owned(),
        font_size_pt: size_pt.clamp(6.0, 72.0),
        bold,
        color,
        align,
        indent_left_pt,
        indent_right_pt,
        first_line_pt,
    }
}

pub(super) fn wrap_wsp_text_lines(
    measurer: &dyn TextMeasurer,
    text: &str,
    size_pt: f64,
    bold: bool,
    max_width_pt: f64,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let cand = if cur.is_empty() {
            word.to_owned()
        } else {
            format!("{cur} {word}")
        };
        let fits = crate::smartart::shape_text_line(measurer, &cand, size_pt, bold)
            .is_some_and(|s| s.width_pt <= max_width_pt);
        if fits || cur.is_empty() {
            cur = cand;
        } else {
            lines.push(cur);
            cur = word.to_owned();
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

pub(super) fn shape_card_text_line(
    measurer: &dyn TextMeasurer,
    text: &str,
    font_size_pt: f64,
    bold: bool,
) -> Option<rocx_fonts::ShapedRun> {
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        east_asia: None,
        cs: Some("Calibri"),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt,
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold,
        italic: false,
        small_caps: false,
        ..ShapingOptions::default()
    };
    measurer
        .shape_text(text, &spec, false, Script::Common, &opts)
        .ok()
}

pub(crate) fn build_card_positioned_run(
    spec: &CardTextRunSpec<'_>,
    shaped: &rocx_fonts::ShapedRun,
) -> PositionedRun {
    let mut pen_x = 0.0_f64;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: (spec.x_pt + pen_x + g.x_offset_pt) as f32,
            y_pt: (spec.baseline_y_pt + g.y_offset_pt) as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    let width_pt = if glyphs.is_empty() {
        shaped.width_pt
    } else {
        pen_x
    };
    let ascent_pt = shaped.ascent_pt.max(0.7 * f64::from(spec.font_size_pt));
    let descent_pt = shaped.descent_pt.max(0.18 * f64::from(spec.font_size_pt));
    PositionedRun {
        part_id: spec.part_id.clone(),
        paragraph_id: spec.node_id,
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt: spec.x_pt,
        baseline_y_pt: spec.baseline_y_pt,
        width_pt,
        ascent_pt,
        descent_pt,
        font_key: shaped.font_key,
        font_size_pt: spec.font_size_pt,
        synthesis: shaped.synthesis,
        color: spec.color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(
            None,
            (!spec.text.is_empty()).then(|| Arc::new(spec.text.to_owned())),
            None,
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    }
}

pub(super) fn shape_fitting_card_run(
    measurer: &dyn TextMeasurer,
    spec: CardTextRunSpec<'_>,
    max_width_pt: f64,
) -> Option<PositionedRun> {
    if spec.text.is_empty() || max_width_pt <= 4.0 {
        return None;
    }
    if let Some(full) =
        shape_card_text_line(measurer, spec.text, f64::from(spec.font_size_pt), spec.bold)
        && full.width_pt <= max_width_pt
    {
        return Some(build_card_positioned_run(&spec, &full));
    }
    let chars: Vec<char> = spec.text.chars().collect();
    let mut hi = chars.len();
    let mut lo = 1usize;
    let mut best: Option<rocx_fonts::ShapedRun> = None;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let cand: String = chars[..mid].iter().collect();
        let candidate = format!("{cand}...");
        if let Some(shaped) = shape_card_text_line(
            measurer,
            &candidate,
            f64::from(spec.font_size_pt),
            spec.bold,
        ) && shaped.width_pt <= max_width_pt
        {
            best = Some(shaped);
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    best.map(|s| build_card_positioned_run(&spec, &s))
}

pub(super) fn shape_card_runs_from_summary(
    summary: &EmbeddedObjectSummary,
    rect: Rect,
    measurer: Option<&dyn TextMeasurer>,
) -> Arc<[PositionedRun]> {
    let Some(m) = measurer else {
        return Arc::from([]);
    };
    let mut runs = Vec::with_capacity(3);
    let badge_color = RgbColor::new(0xFF, 0xFF, 0xFF);
    if summary.kind == EmbeddedObjectKind::OleObject {
        let badge_x = rect.x0 + 50.0;
        let row2_y = rect.y0 + 35.0;
        let mut badge_end_x = badge_x;
        if let Some(r) = shape_fitting_card_run(
            m,
            CardTextRunSpec {
                part_id: &summary.part_id,
                node_id: summary.node_id,
                text: &summary.kind_badge,
                x_pt: badge_x,
                baseline_y_pt: row2_y,
                font_size_pt: 7.5,
                bold: true,
                color: badge_color,
            },
            48.0,
        ) {
            badge_end_x = r.x_pt + r.width_pt;
            runs.push(r);
        }
        let label_x = rect.x0 + 46.0;
        if let Some(r) = shape_fitting_card_run(
            m,
            CardTextRunSpec {
                part_id: &summary.part_id,
                node_id: summary.node_id,
                text: &summary.label,
                x_pt: label_x,
                baseline_y_pt: rect.y0 + 19.0,
                font_size_pt: 9.5,
                bold: true,
                color: RgbColor::new(0x0F, 0x17, 0x2A),
            },
            (rect.x1 - label_x - 10.0).max(24.0),
        ) {
            runs.push(r);
        }
        let sub_x = badge_end_x + 12.0;
        if let Some(r) = shape_fitting_card_run(
            m,
            CardTextRunSpec {
                part_id: &summary.part_id,
                node_id: summary.node_id,
                text: &summary.size_label,
                x_pt: sub_x,
                baseline_y_pt: row2_y,
                font_size_pt: 7.8,
                bold: false,
                color: RgbColor::new(0x47, 0x55, 0x69),
            },
            (rect.x1 - sub_x - 10.0).max(16.0),
        ) {
            runs.push(r);
        }
        return Arc::from(runs);
    }

    let strip_h = 26.0_f64.min(rect.height() * 0.48).max(20.0);
    let base_y = rect.y1 - strip_h * 0.32;
    let badge_x = rect.x0 + 14.0;
    let mut badge_end_x = badge_x;
    if let Some(r) = shape_fitting_card_run(
        m,
        CardTextRunSpec {
            part_id: &summary.part_id,
            node_id: summary.node_id,
            text: &summary.kind_badge,
            x_pt: badge_x,
            baseline_y_pt: base_y,
            font_size_pt: 7.5,
            bold: true,
            color: badge_color,
        },
        46.0,
    ) {
        badge_end_x = r.x_pt + r.width_pt;
        runs.push(r);
    }
    let reserve_sub = if rect.width() >= 155.0 { 58.0 } else { 10.0 };
    let label_x = badge_end_x + 12.0;
    if let Some(r) = shape_fitting_card_run(
        m,
        CardTextRunSpec {
            part_id: &summary.part_id,
            node_id: summary.node_id,
            text: &summary.label,
            x_pt: label_x,
            baseline_y_pt: base_y,
            font_size_pt: 8.5,
            bold: true,
            color: RgbColor::new(0xF8, 0xFA, 0xFC),
        },
        (rect.x1 - label_x - reserve_sub).max(20.0),
    ) {
        runs.push(r);
    }
    if rect.width() >= 155.0
        && let Some(sub_shaped) = shape_card_text_line(m, &summary.size_label, 7.5, false)
    {
        let sub_x = (rect.x1 - 10.0 - sub_shaped.width_pt).max(label_x + 24.0);
        if sub_x + sub_shaped.width_pt <= rect.x1 - 6.0 {
            runs.push(build_card_positioned_run(
                &CardTextRunSpec {
                    part_id: &summary.part_id,
                    node_id: summary.node_id,
                    text: &summary.size_label,
                    x_pt: sub_x,
                    baseline_y_pt: base_y,
                    font_size_pt: 7.5,
                    bold: false,
                    color: RgbColor::new(0xCB, 0xD5, 0xE1),
                },
                &sub_shaped,
            ));
        }
    }
    Arc::from(runs)
}

pub(super) fn map_card_kind(kind: EmbeddedObjectKind) -> AttachmentCardKind {
    match kind {
        EmbeddedObjectKind::OleObject => AttachmentCardKind::OleObject,
        EmbeddedObjectKind::Audio => AttachmentCardKind::Audio,
        EmbeddedObjectKind::Video => AttachmentCardKind::Video,
        EmbeddedObjectKind::OnlineMedia => AttachmentCardKind::OnlineMedia,
    }
}

pub(super) fn find_embedded_rel_id(elem: &OoxmlElement) -> Option<Arc<str>> {
    let mut stack = vec![elem];
    while let Some(el) = stack.pop() {
        if ((el.namespace.as_str() == OLE_OFFICE_NS && el.local_name.as_ref() == "OLEObject")
            || (el.namespace == XmlNamespace::DrawingMl && el.local_name.as_ref() == "hlinkClick"))
            && let Some(rid) = el.attr(&XmlNamespace::Rels, "id")
        {
            return Some(Arc::from(rid));
        }
        if el.namespace == XmlNamespace::DrawingMl
            && matches!(el.local_name.as_ref(), "videoFile" | "audioFile")
            && let Some(rid) = el.attr(&XmlNamespace::Rels, "link")
        {
            return Some(Arc::from(rid));
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn card_from_summary(
    summary: EmbeddedObjectSummary,
    rel_id: Option<Arc<str>>,
    rect: Rect,
    measurer: Option<&dyn TextMeasurer>,
) -> Arc<InlineAttachmentCard> {
    let runs = shape_card_runs_from_summary(&summary, rect, measurer);
    Arc::new(InlineAttachmentCard {
        node_id: summary.node_id,
        part_id: summary.part_id,
        kind: map_card_kind(summary.kind),
        label: Arc::from(summary.label),
        kind_badge: Arc::from(summary.kind_badge),
        size_label: Arc::from(summary.size_label),
        rel_id,
        rect,
        runs,
    })
}

pub(super) fn resolve_drawing_attachment_card(
    pkg: Option<&OoxmlPackage>,
    part_id: &PartId,
    drawing_id: NodeId,
    rect: Rect,
    measurer: Option<&dyn TextMeasurer>,
) -> Option<Arc<InlineAttachmentCard>> {
    let package = pkg?;
    let part = package.part(part_id)?;
    let elem = find_element_in_part(part, drawing_id)?;
    let summary = read_embedded_object_summary(package, part_id, elem, None)?;
    let rel_id = find_embedded_rel_id(elem);
    Some(card_from_summary(summary, rel_id, rect, measurer))
}

pub(super) fn fallback_ole_summary(
    obj_el: &OoxmlElement,
    part_id: &PartId,
) -> EmbeddedObjectSummary {
    let rocx_att = obj_el.children.iter().find_map(|c| {
        c.as_element().filter(|e| {
            e.local_name.as_ref() == "attachment" && e.namespace.as_str() == ROCX_EXT_NS
        })
    });
    let ole_el = obj_el.children.iter().find_map(|c| {
        c.as_element().filter(|e| {
            e.local_name.as_ref() == "OLEObject" && e.namespace.as_str() == OLE_OFFICE_NS
        })
    });
    let filename = rocx_att
        .and_then(|e| e.attr(&XmlNamespace::None, "filename"))
        .map(str::to_owned);
    let prog_id = ole_el
        .and_then(|e| e.attr(&XmlNamespace::None, "ProgID"))
        .map(str::to_owned);
    let kind_badge = rocx_att
        .and_then(|e| e.attr(&XmlNamespace::None, "kindBadge"))
        .map_or_else(|| "OLE".to_owned(), str::to_owned);
    let size_bytes = rocx_att
        .and_then(|e| e.attr(&XmlNamespace::None, "sizeBytes"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let label = filename
        .clone()
        .or_else(|| prog_id.clone())
        .unwrap_or_else(|| "Embedded Object".to_owned());
    EmbeddedObjectSummary {
        node_id: obj_el.id,
        part_id: part_id.clone(),
        paragraph_id: None,
        kind: EmbeddedObjectKind::OleObject,
        label,
        filename,
        kind_badge,
        size_label: rocx_store::format_byte_size_label(size_bytes),
        size_bytes,
        prog_id,
        online_url: None,
        target_part: None,
        display_as_icon: true,
    }
}

/// Resolves an inline `<w:object>` preview image (`<v:shape><v:imagedata r:id="..."/></v:shape>`)
/// into a [`ResolvedInlineDrawing`] when a valid target image part exists in `pkg`.
pub(crate) fn resolve_inline_embedded_object_preview(
    obj_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    preprobed_media: Option<&MediaProbeMap>,
    strict_sandbox_media: bool,
) -> Option<ResolvedInlineDrawing> {
    let package = pkg?;
    let shape = find_vml_preview_shape(obj_el)?;
    let img_data = find_descendant_named(shape, "imagedata")?;
    let rel_id = any_rel_attr(img_data)?;
    let target = resolve_rel_target(package, part_id, rel_id)?;

    let probed_pt = if let Some(probed_map) = preprobed_media
        && let Some(info) = lookup_preprobed(probed_map, target)
    {
        Some(preprobed_natural_pt(info))
    } else if !strict_sandbox_media {
        package
            .raw_part(target)
            .and_then(|bytes| probe_image_natural_size_pt(bytes, None))
    } else {
        None
    };

    if probed_pt.is_none() && package.raw_part(target).is_none() {
        return None;
    }

    let css = shape
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "style")
        .map(|a| a.value.as_ref())
        .unwrap_or("");
    let props = parse_css_props(css);
    let css_w = props.get("width").and_then(|v| parse_css_length_pt(v));
    let css_h = props.get("height").and_then(|v| parse_css_length_pt(v));
    let orig_w = attr_opt_i64(Some(obj_el), "dxaOrig")
        .filter(|&v| v > 0)
        .map(|v| v as f64 / 20.0);
    let orig_h = attr_opt_i64(Some(obj_el), "dyaOrig")
        .filter(|&v| v > 0)
        .map(|v| v as f64 / 20.0);

    let (nat_w, nat_h) = probed_pt.unwrap_or((120.0, 48.0));
    let w_pt = css_w
        .or(orig_w)
        .unwrap_or(nat_w)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h_pt = css_h
        .or(orig_h)
        .unwrap_or(nat_h)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);

    let rect = Rect::new(0.0, 0.0, w_pt, h_pt);
    Some(ResolvedInlineDrawing {
        occupied_w_pt: w_pt,
        occupied_h_pt: h_pt,
        box_offset_x_pt: 0.0,
        box_offset_y_pt: 0.0,
        drawing: DrawingBox {
            node_id: obj_el.id,
            part_id: part_id.clone(),
            embed_rel_id: Some(Arc::from(rel_id)),
            rect,
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        },
    })
}

pub(super) fn find_vml_preview_shape(obj_el: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![obj_el];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > MAX_THEME_SEARCH_NODES {
            break;
        }
        let name = el.local_name.as_ref();
        if matches!(name, "shape" | "rect" | "oval" | "roundrect")
            && find_descendant_named(el, "imagedata").is_some()
        {
            return Some(el);
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}
