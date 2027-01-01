use super::{
    Arc, AtomPushCtx, AttachmentCardAtom, BidiControlAtom, BreakAtom, CompatibilityProfile,
    CompatibilityRule, CropRectFraction, DEFAULT_FONT_FAMILY, DEFAULT_LINE_HEIGHT_FALLBACK,
    DrawingAtom, DrawingBox, HiddenAtom, InlineBreakKind, LayoutError, LineAtom, LineSpacing,
    LineSpacingRule, MAX_DRAWING_EXTENT_PT, MathAtom, NodeId, NoteRefAtom, NoteSeparatorAtom,
    OmmlLayoutContext, OoxmlElement, OoxmlNode, PartId, PositionedRunKind, PrewalkedParagraph,
    ProofChunkSpec, Rect, ResolvedInlineDrawing, ResolvedInlinePiece, ResolvedNoteMarks,
    ResolvedParagraphStyle, ResolvedRunStyle, RgbColor, ShapeStrokeDash, SoftHyphenAtom,
    StyleCatalogMeta, TabAtom, TextAtom, TextMeasurer, ThemeCatalog, VerticalAlign,
    drawing_is_anchored, effective_run_font_size, layout_omml_root, layout_ruby_atom,
    parse_anchored_drawing, resolve_inline_drawing, resolve_inline_embedded_object,
    resolve_inline_embedded_object_preview,
};

pub(super) fn piece_web_hidden_span(
    piece: &ResolvedInlinePiece,
) -> Option<(NodeId, u32, u32, ResolvedRunStyle)> {
    match piece {
        ResolvedInlinePiece::Text {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::Tab {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::Break {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::SoftHyphen {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::Math {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::AttachmentCard {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::Ruby {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::NoteReference {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::NoteSeparator {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        } if style.is_web_hidden() => Some((*node_id, *utf16_start, *utf16_len, style.clone())),
        ResolvedInlinePiece::Drawing {
            node_id,
            is_anchored: false,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::Barcode {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        } if style.is_web_hidden() => Some((*node_id, *utf16_start, *utf16_len, style.clone())),
        _ => None,
    }
}

pub(super) fn proof_chunk_from_piece(piece: &ResolvedInlinePiece) -> Option<ProofChunkSpec> {
    match piece {
        ResolvedInlinePiece::Text {
            text,
            utf16_start,
            utf16_len,
            style,
            kind,
            no_proof,
            ..
        } => Some(if *kind == PositionedRunKind::Text {
            ProofChunkSpec {
                text: text.clone(),
                lang: style.lang.as_deref().map(Arc::from),
                no_proof: *no_proof || style.no_proof(),
                format: Some(rocx_proof::OwnedRunFormat {
                    font_family: style.font_family.as_ref().map(Arc::clone),
                    font_size_pt: style.font_size_pt,
                    bold: style.is_bold(),
                    italic: style.is_italic(),
                    underline: style.underline != crate::cascade::UnderlineStyle::None,
                    all_caps: style.is_caps(),
                    small_caps: style.is_small_caps(),
                    superscript: style.vertical_align == crate::cascade::VerticalAlign::Superscript,
                    subscript: style.vertical_align == crate::cascade::VerticalAlign::Subscript,
                    color_rgb: style.color.map(|c| [c.r, c.g, c.b]),
                }),
                logical_utf16_start: *utf16_start,
                logical_utf16_len: *utf16_len,
            }
        } else {
            ProofChunkSpec {
                text: " ".to_owned(),
                lang: None,
                no_proof: true,
                format: None,
                logical_utf16_start: *utf16_start,
                logical_utf16_len: *utf16_len,
            }
        }),
        ResolvedInlinePiece::Tab {
            utf16_start,
            utf16_len,
            ..
        } => Some(ProofChunkSpec {
            text: " ".to_owned(),
            lang: None,
            no_proof: true,
            format: None,
            logical_utf16_start: *utf16_start,
            logical_utf16_len: *utf16_len,
        }),
        _ => None,
    }
}

pub(super) fn push_piece_as_atom(
    piece: &ResolvedInlinePiece,
    ctx: &mut AtomPushCtx<'_, '_>,
) -> Result<(), LayoutError> {
    if ctx.web_layout
        && let Some((node_id, utf16_start, utf16_len, style)) = piece_web_hidden_span(piece)
    {
        ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
            node_id,
            utf16_start,
            utf16_len,
            style,
        }));
        return Ok(());
    }
    if let Some(chunk) = proof_chunk_from_piece(piece) {
        ctx.proof_chunks.push(chunk);
    }
    match piece {
        ResolvedInlinePiece::Text {
            node_id,
            text,
            utf16_start,
            utf16_len,
            style,
            hyperlink,
            kind,
            revision_decoration,
            ..
        } => {
            ctx.visible_text.push_str(text);
            ctx.atoms.push(LineAtom::Text(TextAtom {
                node_id: *node_id,
                text: text.clone(),
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                kind: *kind,
                revision_decoration: *revision_decoration,
            }));
        }
        ResolvedInlinePiece::Hidden {
            node_id,
            utf16_start,
            utf16_len,
            style,
        } => {
            ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
            }));
        }
        ResolvedInlinePiece::Tab {
            node_id,
            utf16_start,
            utf16_len,
            style,
            positional,
            ..
        } => {
            ctx.visible_text.push('\t');
            ctx.atoms.push(LineAtom::Tab(TabAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                positional: *positional,
            }));
        }
        ResolvedInlinePiece::SoftHyphen {
            node_id,
            utf16_start,
            utf16_len,
            ..
        } => {
            ctx.atoms.push(LineAtom::SoftHyphen(SoftHyphenAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
            }));
        }
        ResolvedInlinePiece::Break {
            node_id,
            kind,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            ctx.atoms.push(LineAtom::Break(BreakAtom {
                node_id: *node_id,
                kind: *kind,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                font_size_pt: effective_run_font_size(style),
            }));
        }
        ResolvedInlinePiece::Drawing {
            node_id,
            element,
            is_anchored,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            let pkg_opt = ctx.read_env.map(|r| r.pkg);
            let default_theme = ThemeCatalog::default();
            let theme = ctx.read_env.map_or(&default_theme, |r| r.theme);
            let preprobed_media = ctx.read_env.and_then(|r| r.options.preprobed_media);
            let strict_sandbox_media = ctx.read_env.is_some_and(|r| r.options.strict_sandbox_media);
            let anchored = *is_anchored || drawing_is_anchored(element);
            if anchored {
                if let Some(parsed) = parse_anchored_drawing(
                    element,
                    ctx.part_id,
                    pkg_opt,
                    theme,
                    crate::drawing::DrawingResolveOptions {
                        measurer: Some(ctx.measurer),
                        textbox_depth: ctx.textbox_depth,
                        layout_tbx: ctx.layout_tbx.as_mut().map(|f| &mut **f as _),
                        preprobed_media,
                        strict_sandbox_media,
                        anchor_rel_bounds: ctx.anchor_rel_bounds,
                        anchor_extent_override: (None, None),
                    },
                ) {
                    ctx.floating_anchors.push(parsed);
                }
                ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                }));
            } else if let Some(resolved) = resolve_inline_drawing(
                element,
                ctx.part_id,
                pkg_opt,
                theme,
                crate::drawing::DrawingResolveOptions {
                    measurer: Some(ctx.measurer),
                    textbox_depth: ctx.textbox_depth,
                    layout_tbx: ctx.layout_tbx.as_mut().map(|f| &mut **f as _),
                    preprobed_media,
                    strict_sandbox_media,
                    ..Default::default()
                },
            ) {
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: resolved.occupied_w_pt,
                    height_pt: resolved.occupied_h_pt,
                    resolved: Some(resolved),
                }));
            } else if element.is_wml("pict") {
                ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                }));
            } else {
                let (w, h) = extract_inline_drawing_extent(element);
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: w,
                    height_pt: h,
                    resolved: None,
                }));
            }
        }
        ResolvedInlinePiece::AttachmentCard {
            node_id,
            element,
            utf16_start,
            utf16_len,
            ..
        } => {
            let pkg_opt = ctx.read_env.map(|r| r.pkg);
            let preprobed_media = ctx.read_env.and_then(|r| r.options.preprobed_media);
            let strict_sandbox_media = ctx.read_env.is_some_and(|r| r.options.strict_sandbox_media);
            if let Some(resolved) = resolve_inline_embedded_object_preview(
                element,
                ctx.part_id,
                pkg_opt,
                preprobed_media,
                strict_sandbox_media,
            ) {
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: resolved.occupied_w_pt,
                    height_pt: resolved.occupied_h_pt,
                    resolved: Some(resolved),
                }));
            } else {
                let card =
                    resolve_inline_embedded_object(element, ctx.part_id, pkg_opt, ctx.measurer);
                ctx.atoms.push(LineAtom::AttachmentCard(AttachmentCardAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    card,
                }));
            }
        }
        ResolvedInlinePiece::Math {
            node_id,
            element,
            is_display,
            utf16_start,
            utf16_len,
            style,
            revision_decoration,
        } => {
            let mut res = layout_omml_root(
                element,
                OmmlLayoutContext {
                    part_id: ctx.part_id,
                    paragraph_id: ctx.paragraph_id,
                    utf16_offset: *utf16_start,
                    base_style: style,
                    measurer: ctx.measurer,
                },
            );
            if revision_decoration.is_some() {
                for r in Arc::make_mut(&mut res.math.runs) {
                    r.revision_decoration = *revision_decoration;
                }
            }
            ctx.atoms.push(LineAtom::Math(MathAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                is_display: *is_display,
                align: res.align,
                math: res.math,
            }));
        }
        ResolvedInlinePiece::Ruby {
            node_id,
            data,
            utf16_start,
            style,
            revision_decoration,
            ..
        } => {
            let mut ruby_atom = layout_ruby_atom(*node_id, *utf16_start, data, style, ctx.ea_env)?;
            if let Some(rev) = *revision_decoration {
                for r in Arc::make_mut(&mut ruby_atom.ruby.base_runs) {
                    r.revision_decoration = Some(rev);
                }
                for r in Arc::make_mut(&mut ruby_atom.ruby.rt_runs) {
                    r.revision_decoration = Some(rev);
                }
            }
            ctx.visible_text.push_str(&ruby_atom.ruby.base_text);
            ctx.atoms.push(LineAtom::Ruby(ruby_atom));
        }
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
        } => {
            ctx.atoms.push(LineAtom::NoteRef(NoteRefAtom {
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
            }));
        }
        ResolvedInlinePiece::NoteSeparator {
            is_continuation,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            ctx.atoms.push(LineAtom::NoteSeparator(NoteSeparatorAtom {
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                is_continuation: *is_continuation,
                style: style.clone(),
            }));
        }
        ResolvedInlinePiece::BidiControl {
            utf16_start, style, ..
        } => {
            ctx.atoms.push(LineAtom::BidiControl(BidiControlAtom {
                utf16_start: *utf16_start,
                font_size_pt: effective_run_font_size(style),
            }));
        }
        ResolvedInlinePiece::Barcode {
            node_id,
            spec,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            if let Some(resolved) = build_inline_barcode_drawing(*node_id, ctx.part_id, spec) {
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: resolved.occupied_w_pt,
                    height_pt: resolved.occupied_h_pt,
                    resolved: Some(resolved),
                }));
            } else {
                ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                }));
            }
        }
    }
    Ok(())
}

pub(super) fn append_rect_to_bezpath(path: &mut kurbo::BezPath, x: f64, y: f64, w: f64, h: f64) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    path.move_to((x, y));
    path.line_to((x + w, y));
    path.line_to((x + w, y + h));
    path.line_to((x, y + h));
    path.close_path();
}

pub(super) fn build_inline_barcode_drawing(
    node_id: NodeId,
    part_id: &PartId,
    spec: &rocx_store::BarcodeSpec,
) -> Option<ResolvedInlineDrawing> {
    let geom = rocx_store::encode_barcode_vector_geometry(spec).ok()?;
    let w = geom.width_pt.clamp(8.0, MAX_DRAWING_EXTENT_PT);
    let h = geom.height_pt.clamp(8.0, MAX_DRAWING_EXTENT_PT);
    let sx = w / geom.view_width.max(1.0);
    let sy = h / geom.view_height.max(1.0);
    let fg_color = RgbColor::from_hex(&geom.fg_hex).unwrap_or(RgbColor::new(0, 0, 0));
    let bg_color = geom.bg_hex.as_deref().and_then(RgbColor::from_hex);

    let mut fg_path = kurbo::BezPath::new();
    for &(rx, ry, rw, rh) in geom.rects.iter().chain(geom.label_rects.iter()) {
        append_rect_to_bezpath(&mut fg_path, rx * sx, ry * sy, rw * sx, rh * sy);
    }

    let mut shapes = Vec::new();
    if let Some(bg) = bg_color {
        let mut bg_path = kurbo::BezPath::new();
        append_rect_to_bezpath(&mut bg_path, 0.0, 0.0, w, h);
        shapes.push(crate::smartart::DiagramShapeBox {
            rect: Rect::new(0.0, 0.0, w, h),
            vector_path: Some(bg_path),
            fill_color: Some(bg),
            stroke_color: None,
            stroke_width_pt: 0.0,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }
    if !fg_path.elements().is_empty() {
        shapes.push(crate::smartart::DiagramShapeBox {
            rect: Rect::new(0.0, 0.0, w, h),
            vector_path: Some(fg_path),
            fill_color: Some(fg_color),
            stroke_color: None,
            stroke_width_pt: 0.0,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }

    let drawing = DrawingBox {
        node_id,
        part_id: part_id.clone(),
        embed_rel_id: None,
        rect: Rect::new(0.0, 0.0, w, h),
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from(Vec::new()),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from(shapes),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };

    Some(ResolvedInlineDrawing {
        occupied_w_pt: w,
        occupied_h_pt: h,
        box_offset_x_pt: 0.0,
        box_offset_y_pt: 0.0,
        drawing,
    })
}

pub(super) fn extract_inline_drawing_extent(drawing: &OoxmlElement) -> (f64, f64) {
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "extent"
            && let (Some(cx), Some(cy)) = (
                el.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == "cx")
                    .and_then(|a| a.value.parse::<f64>().ok()),
                el.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == "cy")
                    .and_then(|a| a.value.parse::<f64>().ok()),
            )
        {
            return (
                (cx / 12_700.0).clamp(0.0, 2_000.0),
                (cy / 12_700.0).clamp(0.0, 2_000.0),
            );
        }
        for child in &el.children {
            if let OoxmlNode::Element(c) = child {
                stack.push(c);
            }
        }
    }
    (0.0, 0.0)
}

pub(super) fn is_only_page_break(atoms: &[LineAtom]) -> bool {
    let mut saw_page_break = false;
    for atom in atoms {
        match atom {
            LineAtom::Break(b) if b.kind == InlineBreakKind::Page => saw_page_break = true,
            LineAtom::Hidden(_) => {}
            _ => return false,
        }
    }
    saw_page_break
}

pub(super) fn resolve_heading_level(
    pre: &PrewalkedParagraph,
    para_style: &ResolvedParagraphStyle,
    style_meta: &StyleCatalogMeta,
) -> Option<u8> {
    if let Some(ol) = pre.outline_level {
        return Some(ol);
    }
    let sid = para_style.style_id.as_deref()?.to_ascii_lowercase();
    if let Some(&ol) = style_meta.outline_levels.get(&sid) {
        return Some(ol);
    }
    if let Some(rest) = sid.strip_prefix("heading")
        && let Ok(lvl) = rest.trim().parse::<u8>()
        && (1..=9).contains(&lvl)
    {
        return Some(lvl);
    }
    None
}

pub(super) fn effective_doc_grid_pitch(
    para_style: &ResolvedParagraphStyle,
    grid_pitch_pt: Option<f64>,
    in_table_cell: bool,
    compat: &CompatibilityProfile,
) -> Option<f64> {
    let pitch = grid_pitch_pt.filter(|p| *p > 0.0)?;
    if para_style.line_spacing.rule == LineSpacingRule::Exact || !para_style.snap_to_grid() {
        return None;
    }
    if in_table_cell && !compat.applies(CompatibilityRule::AdjustLineHeightInTable) {
        return None;
    }
    Some(pitch)
}

pub(super) fn compute_empty_line_metrics(
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
    grid_pitch_pt: Option<f64>,
) -> (f64, f64) {
    let rs = para_style.mark_run_style();
    let fam = rs.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
    let size = f64::from(rs.font_size_pt.max(1.0));
    let (asc_raw, desc_raw, gap_raw) = measurer.font_line_metrics(fam, size, rs.is_bold());
    let mut asc = if asc_raw > 0.0 { asc_raw } else { size * 0.8 };
    let mut desc = if desc_raw > 0.0 { desc_raw } else { size * 0.2 };
    let gap = if compat.applies(CompatibilityRule::NoLeading)
        || compat.applies(CompatibilityRule::SuppressTopSpacingWP)
    {
        0.0
    } else {
        gap_raw.max(0.0)
    };
    let mut natural = if asc_raw > 0.0 || desc_raw > 0.0 {
        (asc + desc + gap).max(1.0)
    } else {
        (asc + desc + gap).max(DEFAULT_LINE_HEIGHT_FALLBACK * (size / 11.0))
    };
    if compat.applies(CompatibilityRule::TruncateFontHeightsLikeWP6) {
        asc = asc.floor().max(1.0);
        desc = desc.floor().max(0.0);
        natural = natural.floor().max(1.0);
    }
    apply_line_spacing_and_grid(
        &para_style.line_spacing,
        natural,
        asc,
        desc,
        compat.applies(CompatibilityRule::PreserveExactLineBaseline),
        grid_pitch_pt,
    )
}

pub(super) fn apply_line_spacing_and_grid(
    spacing: &LineSpacing,
    natural_h: f64,
    ascent: f64,
    descent: f64,
    preserve_exact_baseline: bool,
    grid_pitch_pt: Option<f64>,
) -> (f64, f64) {
    if let Some(pitch) = grid_pitch_pt
        && pitch > 0.0
        && spacing.rule != LineSpacingRule::Exact
    {
        let pitches = ((natural_h - 0.001) / pitch).ceil().max(1.0);
        let snapped = pitches * pitch;
        if spacing.rule == LineSpacingRule::AtLeast && spacing.value > snapped {
            let h = spacing.value;
            let baseline = ascent + h - snapped + (snapped - natural_h) * 0.5;
            return (h, baseline);
        }
        let mult = if spacing.rule == LineSpacingRule::Auto {
            (spacing.value / 240.0).max(0.1)
        } else {
            1.0
        };
        let h = pitches.max(mult) * pitch;
        let baseline = ascent + (h - natural_h) * 0.5;
        return (h, baseline);
    }
    apply_line_spacing_rule(spacing, natural_h, ascent, descent, preserve_exact_baseline)
}

pub(super) fn apply_line_spacing_rule(
    spacing: &LineSpacing,
    natural_h: f64,
    ascent: f64,
    descent: f64,
    preserve_exact_baseline: bool,
) -> (f64, f64) {
    match spacing.rule {
        LineSpacingRule::Auto => {
            let mult = (spacing.value / 240.0).max(0.1);
            let h = (natural_h * mult).max(ascent + descent);
            (h, ascent)
        }
        LineSpacingRule::Exact => {
            let h = spacing.value.max(1.0);
            let baseline = if preserve_exact_baseline {
                ascent.min(h)
            } else {
                (h * 0.8).min(h).max(ascent.min(h))
            };
            (h, baseline)
        }
        LineSpacingRule::AtLeast => {
            let h = natural_h.max(spacing.value);
            (h, ascent)
        }
    }
}

pub(crate) fn resolve_note_ref_label(
    nr: &NoteRefAtom,
    note_marks: Option<&ResolvedNoteMarks>,
    active_note_id: Option<(bool, i32)>,
) -> String {
    if nr.custom_mark_follows {
        return String::new();
    }
    let lookup = if nr.is_note_ref_marker {
        active_note_id
    } else {
        Some((nr.is_footnote, nr.note_id))
    };
    if let Some((is_fn, id)) = lookup {
        if let Some(marks) = note_marks
            && let Some(resolved) = marks.label_for(is_fn, id)
        {
            return resolved.to_owned();
        }
        return id.to_string();
    }
    nr.note_id.to_string()
}

pub(crate) fn note_ref_run_style(nr: &NoteRefAtom) -> ResolvedRunStyle {
    let mut style = nr.style.clone();
    if !nr.is_note_ref_marker && style.vertical_align == VerticalAlign::Baseline {
        style.vertical_align = VerticalAlign::Superscript;
    }
    style
}
