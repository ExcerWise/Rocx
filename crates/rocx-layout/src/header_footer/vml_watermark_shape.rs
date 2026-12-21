use super::{
    AnchorPlacement, Arc, BTreeMap, BlockBox, CachedHfEntry, ExtractedPictureWatermark,
    ExtractedTextWatermark, ExtractedWatermark, FlowBuildContext, FlowReadEnv, FrameAnchorEntry,
    FrameVAnchor, HfCacheAccess, HfEvalRef, HfFloatingTableEntry, HfFragmentResult,
    HfFramePageGeom, HfProofSink, LayoutError, LayoutOptions, NodeId, NoteMarkContext,
    OoxmlElement, OoxmlNode, OoxmlPackage, ParsedHfAnchor, ParsedHfPart, PartId, Rect, RgbColor,
    StoryBlock, StoryFragmentOpts, TargetMode, ThemeCatalog, WmAlign, WmRectSpec, WmRel,
    XmlNamespace, drawing_is_anchored, layout_story_blocks_unbounded_with_frames,
    parse_anchored_drawing, shift_blocks_xy, shift_drawing_box,
};

pub(super) fn find_hf_anchor_origin(
    blocks: &[BlockBox],
    target_para_id: NodeId,
    enclosing_cell: Option<Rect>,
) -> Option<(Rect, Option<Rect>)> {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if p.paragraph_id == target_para_id {
                    return Some((p.content_rect, enclosing_cell));
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(found) =
                            find_hf_anchor_origin(&cell.blocks, target_para_id, Some(cell.rect))
                        {
                            return Some(found);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

pub(super) fn collect_hf_table_anchored_drawings(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    tbl: &OoxmlElement,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
    out: &mut Vec<ParsedHfAnchor>,
) {
    let mut stack = vec![tbl];
    let mut visited = 0_usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 16_384 {
            break;
        }
        if el.is_wml("p") {
            collect_hf_anchored_drawings(pkg, part_id, el, el.id, true, theme, options, out);
            continue;
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
}

fn hf_drawing_needs_rich_layout(el: &OoxmlElement) -> bool {
    let mut stack = vec![el];
    let mut visited = 0usize;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            break;
        }
        if matches!(
            node.local_name.as_ref(),
            "txbx" | "txBody" | "textbox" | "chart" | "relIds" | "wgp" | "wpc" | "wsp"
        ) {
            return true;
        }
        for child in &node.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_hf_anchored_drawings(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para: &OoxmlElement,
    para_id: NodeId,
    in_table_cell: bool,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
    out: &mut Vec<ParsedHfAnchor>,
) {
    let mut stack = vec![para];
    let mut visited = 0_usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            break;
        }
        if el.local_name.as_ref() == "AlternateContent" {
            let chosen = el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.local_name.as_ref() == "Choice")
                .or_else(|| {
                    el.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .find(|c| c.local_name.as_ref() == "Fallback")
                });
            if let Some(branch) = chosen {
                stack.push(branch);
            }
            continue;
        }
        if el.is_wml("drawing") && drawing_is_anchored(el) {
            if let Some(parsed) = parse_anchored_drawing(
                el,
                part_id,
                Some(pkg),
                theme,
                crate::drawing::DrawingResolveOptions {
                    preprobed_media: options.preprobed_media,
                    strict_sandbox_media: options.strict_sandbox_media,
                    ..crate::drawing::DrawingResolveOptions::default()
                },
            ) {
                let drawing_el = hf_drawing_needs_rich_layout(el).then(|| Arc::new(el.clone()));
                out.push(ParsedHfAnchor {
                    para_id,
                    in_table_cell,
                    drawing_el,
                    parsed,
                });
            }
            continue;
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
}

pub(super) fn shift_hf_floating_tables(entries: &mut [HfFloatingTableEntry], slot_y0: f64) {
    if slot_y0 == 0.0 {
        return;
    }
    for entry in entries {
        if entry.v_anchor_is_text {
            shift_blocks_xy(std::slice::from_mut(&mut entry.block), 0.0, slot_y0);
        }
    }
}

pub(super) fn merge_hf_box_rect(
    inline_rect: Option<Rect>,
    floats: &[HfFloatingTableEntry],
) -> Rect {
    inline_rect
        .or_else(|| floats.first().map(|e| e.block.rect()))
        .unwrap_or(Rect::ZERO)
}

pub(super) fn push_shifted_hf_frame_anchors(
    entries: Vec<FrameAnchorEntry>,
    slot_y0: f64,
    out: &mut Vec<AnchorPlacement>,
) {
    for mut entry in entries {
        if entry.v_anchor == FrameVAnchor::Text && slot_y0 != 0.0 {
            entry.placement.rect = Rect::new(
                entry.placement.rect.x0,
                entry.placement.rect.y0 + slot_y0,
                entry.placement.rect.x1,
                entry.placement.rect.y1 + slot_y0,
            );
            if let Some(drawing) = entry.placement.drawing.as_mut() {
                shift_drawing_box(Arc::make_mut(drawing), 0.0, slot_y0);
            }
        }
        out.push(entry.placement);
    }
}

pub(super) fn layout_hf_part(
    part: &ParsedHfPart,
    cache: &mut HfCacheAccess<'_>,
    content_width: f64,
    frame_geom: HfFramePageGeom,
    eval: HfEvalRef<'_>,
    read: FlowReadEnv<'_>,
    proof_out: Option<&mut HfProofSink<'_>>,
) -> Result<HfFragmentResult, LayoutError> {
    if part.flow_blocks.is_empty() {
        return Ok((Vec::new(), 0.0, Vec::new(), Vec::new(), Vec::new()));
    }
    let width_key = (content_width * 1_000.0).round().max(1.0) as u64;
    let cache_key = (part.part_id.clone(), width_key);
    let allow_cache = !part.has_dynamic_fields
        && !part_has_frame_pr(&part.flow_blocks)
        && !part_has_floating_table(&part.flow_blocks);
    if allow_cache && let Some(cached) = cache.get_cached(&cache_key) {
        if let Some(sink) = proof_out
            && sink.emitted_static.insert(cache_key)
        {
            sink.chunks.extend(cached.proof_chunks.iter().cloned());
        }
        return Ok((
            cached.blocks.clone(),
            cached.height_pt,
            cached.frame_anchors.clone(),
            Vec::new(),
            cached.comment_spans.clone(),
        ));
    }

    let mut local_proof = Vec::new();
    let collect_comments = read.collect_comments_active();
    let mut local_comments = BTreeMap::new();
    let mut flow_ctx = FlowBuildContext {
        read,
        proof_chunks: &mut local_proof,
        comment_spans: collect_comments.then_some(&mut local_comments),
    };
    let out = layout_story_blocks_unbounded_with_frames(
        &part.flow_blocks,
        StoryFragmentOpts {
            part_id: &part.part_id,
            col_width: content_width,
            page_info: eval.page_info,
            settlement: eval.settlement,
            is_pass_two: eval.is_pass_two,
            note_ctx: NoteMarkContext::default(),
            vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
            font_scale: 1.0,
            ln_spc_reduction: 0.0,
        },
        &mut flow_ctx,
        frame_geom,
    )?;
    let comment_spans: Vec<_> = local_comments.into_iter().collect();

    if let Some(sink) = proof_out
        && (!allow_cache || sink.emitted_static.insert(cache_key.clone()))
    {
        sink.chunks.extend(local_proof.iter().cloned());
    }

    if allow_cache && out.frame_anchors.is_empty() && out.float_tables.is_empty() {
        cache.insert_cached(
            cache_key,
            CachedHfEntry {
                blocks: out.blocks.clone(),
                height_pt: out.height_pt,
                frame_anchors: out.frame_anchors.clone(),
                proof_chunks: local_proof,
                comment_spans: comment_spans.clone(),
            },
        );
    }
    Ok((
        out.blocks,
        out.height_pt,
        out.frame_anchors,
        out.float_tables,
        comment_spans,
    ))
}

pub(super) fn part_has_floating_table(blocks: &[StoryBlock]) -> bool {
    blocks.iter().any(|b| match b {
        StoryBlock::Table(t) => t.element.children.iter().any(|c| {
            c.as_element()
                .filter(|e| e.is_wml("tblPr"))
                .is_some_and(|pr| {
                    pr.children
                        .iter()
                        .any(|pc| pc.as_element().is_some_and(|e| e.is_wml("tblpPr")))
                })
        }),
        _ => false,
    })
}

pub(super) fn part_has_frame_pr(blocks: &[StoryBlock]) -> bool {
    blocks.iter().any(|b| match b {
        StoryBlock::Paragraph(p) => elem_has_frame_pr(p.element.as_ref()),
        _ => false,
    })
}

pub(super) fn elem_has_frame_pr(el: &OoxmlElement) -> bool {
    el.children.iter().any(|child| {
        let Some(p_pr) = child.as_element().filter(|e| e.is_wml("pPr")) else {
            return false;
        };
        p_pr.children
            .iter()
            .any(|p_child| p_child.as_element().is_some_and(|e| e.is_wml("framePr")))
    })
}

pub(super) fn blocks_have_fields(blocks: &[StoryBlock]) -> bool {
    blocks.iter().any(|b| match b {
        StoryBlock::Paragraph(p) => elem_has_fields(p.element.as_ref()),
        StoryBlock::Table(t) => elem_has_fields(t.element.as_ref()),
        StoryBlock::SubDocument { .. } => false,
    })
}

pub(super) fn elem_has_fields(el: &OoxmlElement) -> bool {
    if matches!(
        el.local_name.as_ref(),
        "fldSimple" | "fldChar" | "instrText"
    ) && el.namespace == XmlNamespace::Wml
    {
        return true;
    }
    for child in &el.children {
        if let OoxmlNode::Element(ce) = child
            && elem_has_fields(ce)
        {
            return true;
        }
    }
    false
}

/// Scans a header/footer paragraph for VML watermarks; returns `true` when the paragraph holds ONLY watermarks.
pub(super) fn extract_watermarks_from_para(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para_el: &OoxmlElement,
    out: &mut Vec<ExtractedWatermark>,
) -> bool {
    let mut found_wm = false;
    let mut has_other_content = false;
    scan_para_for_wm(
        pkg,
        part_id,
        para_el,
        out,
        &mut found_wm,
        &mut has_other_content,
    );
    found_wm && !has_other_content
}

pub(super) fn scan_para_for_wm(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    el: &OoxmlElement,
    out: &mut Vec<ExtractedWatermark>,
    found_wm: &mut bool,
    has_other_content: &mut bool,
) {
    for child in &el.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        if ce.namespace == XmlNamespace::Wml {
            match ce.local_name.as_ref() {
                "pPr" | "rPr" | "proofErr" | "bookmarkStart" | "bookmarkEnd" => continue,
                "r" | "ins" | "moveTo" | "hyperlink" | "sdt" | "sdtContent" => {
                    scan_para_for_wm(pkg, part_id, ce, out, found_wm, has_other_content);
                    continue;
                }
                "pict" => {
                    let before = out.len();
                    extract_pict_watermarks(pkg, part_id, ce, out);
                    if out.len() > before {
                        *found_wm = true;
                        if pict_has_non_watermark_shapes(ce) {
                            *has_other_content = true;
                        }
                    } else {
                        *has_other_content = true;
                    }
                    continue;
                }
                _ => {
                    *has_other_content = true;
                    continue;
                }
            }
        }
        *has_other_content = true;
    }
}

pub(super) fn pict_has_non_watermark_shapes(pict: &OoxmlElement) -> bool {
    for child in &pict.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        if ce.namespace == XmlNamespace::Vml
            && ce.local_name.as_ref() == "shape"
            && !is_watermark_shape(ce)
        {
            return true;
        }
    }
    false
}

pub(super) fn extract_pict_watermarks(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    pict: &OoxmlElement,
    out: &mut Vec<ExtractedWatermark>,
) {
    for child in &pict.children {
        let OoxmlNode::Element(shape) = child else {
            continue;
        };
        if shape.namespace == XmlNamespace::Vml
            && shape.local_name.as_ref() == "shape"
            && is_watermark_shape(shape)
        {
            if let Some(wm) = parse_vml_watermark_shape(pkg, part_id, shape) {
                out.push(wm);
            }
        } else if shape.namespace == XmlNamespace::Vml && shape.local_name.as_ref() == "group" {
            extract_pict_watermarks(pkg, part_id, shape, out);
        }
    }
}

pub(super) fn is_watermark_shape(shape: &OoxmlElement) -> bool {
    if let Some(id) = any_attr(shape, "id") {
        let lower = id.to_ascii_lowercase();
        if lower.contains("watermark") || lower.contains("powerpluswatermark") {
            return true;
        }
    }
    let style = any_attr(shape, "style").unwrap_or("");
    let props = parse_css_props(style);
    let is_abs_back = props.get("position").is_some_and(|p| p == "absolute")
        && props
            .get("z-index")
            .and_then(|z| z.parse::<i64>().ok())
            .is_some_and(|z| z < 0);
    let has_textpath = find_vml_child(shape, "textpath").is_some();
    let has_imagedata = find_vml_child(shape, "imagedata").is_some();
    has_textpath || (has_imagedata && is_abs_back)
}

pub(super) fn parse_vml_watermark_shape(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    shape: &OoxmlElement,
) -> Option<ExtractedWatermark> {
    let style_raw = any_attr(shape, "style").unwrap_or("");
    let props = parse_css_props(style_raw);
    let width_pt = props
        .get("width")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(468.0)
        .max(12.0);
    let height_pt = props
        .get("height")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(117.0)
        .max(12.0);
    let margin_left_pt = props
        .get("margin-left")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(0.0);
    let margin_top_pt = props
        .get("margin-top")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(0.0);
    let rotation_deg = props
        .get("rotation")
        .and_then(|v| v.trim_end_matches("deg").trim().parse::<f64>().ok())
        .map_or(0.0, normalize_degrees);

    let h_align = match props.get("mso-position-horizontal").map(String::as_str) {
        Some("center") => WmAlign::Center,
        Some("left") => WmAlign::Start,
        Some("right") => WmAlign::End,
        _ => WmAlign::Explicit,
    };
    let h_rel = match props
        .get("mso-position-horizontal-relative")
        .map(String::as_str)
    {
        Some("page") => WmRel::Page,
        _ => WmRel::Margin,
    };
    let v_align = match props.get("mso-position-vertical").map(String::as_str) {
        Some("center") => WmAlign::Center,
        Some("top") => WmAlign::Start,
        Some("bottom") => WmAlign::End,
        _ => WmAlign::Explicit,
    };
    let v_rel = match props
        .get("mso-position-vertical-relative")
        .map(String::as_str)
    {
        Some("page") => WmRel::Page,
        _ => WmRel::Margin,
    };

    let placement = WmRectSpec {
        width_pt,
        height_pt,
        margin_left_pt,
        margin_top_pt,
        h_align,
        h_rel,
        v_align,
        v_rel,
    };

    if let Some(tp) = find_vml_child(shape, "textpath") {
        let text = any_attr(tp, "string").unwrap_or("").to_owned();
        if text.is_empty() {
            return None;
        }
        let tp_style = any_attr(tp, "style").unwrap_or("");
        let tp_props = parse_css_props(tp_style);
        let font_family = tp_props
            .get("font-family")
            .map(|s| s.trim_matches(|c| c == '"' || c == '\'').trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Calibri".to_owned());
        let parsed_sz = tp_props
            .get("font-size")
            .and_then(|s| parse_css_length_pt(s));
        let font_size_pt = match parsed_sz {
            Some(sz) if sz > 2.0 => sz as f32,
            _ => {
                let chars = text.chars().count().max(1) as f64;
                ((height_pt * 0.72).min(width_pt / (chars * 0.55))).clamp(12.0, height_pt.max(12.0))
                    as f32
            }
        };
        let color = any_attr(shape, "fillcolor")
            .and_then(parse_vml_color)
            .unwrap_or_else(|| RgbColor::new(0xC0, 0xC0, 0xC0));
        let opacity = find_vml_child(shape, "fill")
            .and_then(|f| any_attr(f, "opacity"))
            .and_then(parse_opacity)
            .unwrap_or(0.5);
        return Some(ExtractedWatermark::Text(ExtractedTextWatermark {
            text: Arc::from(text),
            font_family: Arc::from(font_family),
            font_size_pt,
            color,
            opacity,
            rotation_deg,
            placement,
        }));
    }

    if let Some(img) = find_vml_child(shape, "imagedata") {
        let rid = any_rel_attr(img);
        let valid_embed = rid.and_then(|id| {
            let rel = pkg.relationships().find_by_id(Some(part_id), id)?;
            (rel.target_mode == TargetMode::Internal).then(|| Arc::from(id))
        });
        return Some(ExtractedWatermark::Picture(ExtractedPictureWatermark {
            node_id: shape.id,
            part_id: part_id.clone(),
            embed_rel_id: valid_embed,
            rotation_deg,
            placement,
        }));
    }

    None
}

pub(super) fn resolve_wm_rect(spec: &WmRectSpec, margin_rect: Rect, page_rect: Rect) -> Rect {
    let href = match spec.h_rel {
        WmRel::Margin => margin_rect,
        WmRel::Page => page_rect,
    };
    let vref = match spec.v_rel {
        WmRel::Margin => margin_rect,
        WmRel::Page => page_rect,
    };
    let x0 = match spec.h_align {
        WmAlign::Center => href.x0 + (href.width() - spec.width_pt) * 0.5,
        WmAlign::Start => href.x0,
        WmAlign::End => href.x1 - spec.width_pt,
        WmAlign::Explicit => href.x0 + spec.margin_left_pt,
    };
    let y0 = match spec.v_align {
        WmAlign::Center => vref.y0 + (vref.height() - spec.height_pt) * 0.5,
        WmAlign::Start => vref.y0,
        WmAlign::End => vref.y1 - spec.height_pt,
        WmAlign::Explicit => vref.y0 + spec.margin_top_pt,
    };
    Rect::new(x0, y0, x0 + spec.width_pt, y0 + spec.height_pt)
}

pub(super) fn find_vml_child<'a>(
    parent: &'a OoxmlElement,
    local: &str,
) -> Option<&'a OoxmlElement> {
    parent.children.iter().find_map(|c| {
        let OoxmlNode::Element(el) = c else {
            return None;
        };
        (el.namespace == XmlNamespace::Vml && el.local_name.as_ref() == local)
            .then_some(el.as_ref())
    })
}

pub(super) fn any_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(crate) fn any_rel_attr(el: &OoxmlElement) -> Option<&str> {
    el.attributes
        .iter()
        .find(|a| {
            (a.namespace == XmlNamespace::Rels
                || a.namespace == XmlNamespace::Vml
                || a.namespace == XmlNamespace::None
                || a.namespace.as_str() == rocx_store::OLE_OFFICE_NS)
                && (a.local_name.as_ref() == "id"
                    || a.local_name.as_ref() == "relid"
                    || a.local_name.as_ref() == "embed")
        })
        .map(|a| a.value.as_ref())
}

pub(crate) fn parse_css_props(style: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for decl in style.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if !key.is_empty() && !val.is_empty() {
                out.insert(key, val);
            }
        }
    }
    out
}

pub(crate) fn parse_css_length_pt(raw: &str) -> Option<f64> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(v) = s.strip_suffix("pt") {
        v.trim().parse::<f64>().ok().filter(|n| n.is_finite())
    } else if let Some(v) = s.strip_suffix("in") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 72.0)
    } else if let Some(v) = s.strip_suffix("cm") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 72.0 / 2.54)
    } else if let Some(v) = s.strip_suffix("mm") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 72.0 / 25.4)
    } else if let Some(v) = s.strip_suffix("px") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 0.75)
    } else {
        s.parse::<f64>().ok().filter(|n| n.is_finite())
    }
}

pub(super) fn normalize_degrees(deg: f64) -> f64 {
    if !deg.is_finite() {
        return 0.0;
    }
    ((deg % 360.0) + 360.0) % 360.0
}

pub(super) fn parse_opacity(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(pct) = s.strip_suffix('%') {
        pct.trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        s.parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
    }
}

pub(super) fn parse_vml_color(raw: &str) -> Option<RgbColor> {
    let trimmed = raw.split_whitespace().next()?;
    match trimmed.to_ascii_lowercase().as_str() {
        "silver" => Some(RgbColor::new(0xC0, 0xC0, 0xC0)),
        "gray" | "grey" => Some(RgbColor::new(0x80, 0x80, 0x80)),
        "black" => Some(RgbColor::new(0x00, 0x00, 0x00)),
        "white" => Some(RgbColor::new(0xFF, 0xFF, 0xFF)),
        "red" => Some(RgbColor::new(0xFF, 0x00, 0x00)),
        "blue" => Some(RgbColor::new(0x00, 0x00, 0xFF)),
        _ => RgbColor::from_hex(trimmed),
    }
}
