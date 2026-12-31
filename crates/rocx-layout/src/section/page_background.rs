use super::{
    Arc, BlockBox, BorderBox, BorderEdgeKind, CompatibilityProfile, CompatibilityRule, DrawingBox,
    GradientStop, InlineSpacerKind, LineBox, MAX_BORDER_SPACE_PT, OoxmlElement, OoxmlNode,
    OoxmlPackage, PageBackground, PageBordersDisplay, PageBordersOffset, PageVerticalAlign,
    ParagraphBox, Rect, ResolvedBorderEdge, RgbColor, SectionBreakType, SectionColumnBox,
    SectionSpec, TableBox, VmlBackgroundFill,
};

/// Computes `(effective_left_pt, effective_right_pt)` accounting for `mirrorMargins`, `gutter`, and `rtlGutter`.
#[must_use]
pub(crate) fn effective_page_lr_margins(
    spec: &SectionSpec,
    display_page_number: u32,
) -> (f64, f64) {
    let is_even = display_page_number.is_multiple_of(2);
    let flipped = spec.mirror_margins && is_even;
    let horiz_gutter = if spec.gutter_at_top {
        0.0
    } else {
        spec.gutter_pt
    };
    if !flipped {
        if spec.rtl_gutter {
            (spec.margin_left_pt, spec.margin_right_pt + horiz_gutter)
        } else {
            (spec.margin_left_pt + horiz_gutter, spec.margin_right_pt)
        }
    } else if spec.rtl_gutter {
        // Inside = margin_left_pt (right edge in RTL? flipped inside sits on left side of even RTL page)
        (spec.margin_right_pt + horiz_gutter, spec.margin_left_pt)
    } else {
        // Flipped LTR facing pages: inside (`left` + `gutter`) sits on the RIGHT edge of even pages
        (spec.margin_right_pt, spec.margin_left_pt + horiz_gutter)
    }
}

/// Returns true when `section_idx` uses multi-column flow balanced against a following `Continuous` break.
#[must_use]
pub(crate) fn is_section_continuous_balanced(
    section_idx: usize,
    specs: &[SectionSpec],
    compat: &CompatibilityProfile,
) -> bool {
    let Some(curr) = specs.get(section_idx) else {
        return false;
    };
    let Some(next) = specs.get(section_idx + 1) else {
        return false;
    };
    curr.columns.len() > 1
        && next.break_type == SectionBreakType::Continuous
        && !compat.applies(CompatibilityRule::NoColumnBalance)
}

/// Emits vertical column separator rules (`BorderEdgeKind::ColumnSeparator`) between adjacent columns.
pub(crate) fn emit_column_separators(
    spec: &SectionSpec,
    columns: &[SectionColumnBox],
    band_top_pt: f64,
) -> Vec<BorderBox> {
    if !spec.has_column_sep || columns.len() <= 1 {
        return Vec::new();
    }
    let band_bottom_pt = columns
        .iter()
        .flat_map(|col| col.blocks.iter())
        .map(|b| b.rect().y1)
        .fold(band_top_pt, f64::max);
    if band_bottom_pt <= band_top_pt + 1e-3 {
        return Vec::new();
    }
    let mut seps = Vec::with_capacity(columns.len().saturating_sub(1));
    for pair in columns.windows(2) {
        let a = pair[0].rect;
        let b = pair[1].rect;
        let sep_x = if a.x1 <= b.x0 {
            (a.x1 + b.x0) * 0.5
        } else {
            (b.x1 + a.x0) * 0.5
        };
        seps.push(BorderBox {
            edge: BorderEdgeKind::ColumnSeparator,
            rect: Rect::new(sep_x - 0.25, band_top_pt, sep_x + 0.25, band_bottom_pt),
            style_val: Arc::from("single"),
            width_pt: 0.5,
            color: RgbColor::new(0, 0, 0),
            shadow: false,
        });
    }
    seps
}

/// Emits page-level borders (`w:pgBorders`) honoring `display`, `offsetFrom`, and edge specs.
pub(crate) fn emit_page_borders(
    spec: &SectionSpec,
    eff_content_rect: Rect,
    section_page_index: usize,
    display_page_number: u32,
) -> Vec<BorderBox> {
    let Some(pb) = &spec.page_borders else {
        return Vec::new();
    };
    let visible = match pb.display {
        PageBordersDisplay::AllPages => true,
        PageBordersDisplay::FirstPage => section_page_index == 0,
        PageBordersDisplay::NotFirstPage => section_page_index > 0,
    };
    if !visible {
        return Vec::new();
    }
    let inset_space = |edge: &Option<ResolvedBorderEdge>| {
        edge.as_ref()
            .map_or(0.0, |e| e.space_pt.clamp(0.0, MAX_BORDER_SPACE_PT))
    };
    let (frame_x0, frame_y0, frame_x1, frame_y1) = match pb.offset_from {
        PageBordersOffset::Page => {
            let mut gx0 = 0.0;
            let mut gy0 = 0.0;
            let mut gx1 = 0.0;
            if spec.gutter_pt > 0.0 {
                if spec.gutter_at_top {
                    gy0 = spec.gutter_pt;
                } else {
                    let is_even = display_page_number.is_multiple_of(2);
                    let flipped = spec.mirror_margins && is_even;
                    let gutter_left =
                        (!flipped && !spec.rtl_gutter) || (flipped && spec.rtl_gutter);
                    if gutter_left {
                        gx0 = spec.gutter_pt;
                    } else {
                        gx1 = spec.gutter_pt;
                    }
                }
            }
            (
                (gx0 + inset_space(&pb.left)).min(spec.width_pt * 0.45),
                (gy0 + inset_space(&pb.top)).min(spec.height_pt * 0.45),
                (spec.width_pt - gx1 - inset_space(&pb.right)).max(spec.width_pt * 0.55),
                (spec.height_pt - inset_space(&pb.bottom)).max(spec.height_pt * 0.55),
            )
        }
        PageBordersOffset::Text => (
            (eff_content_rect.x0 - inset_space(&pb.left)).max(0.0),
            (eff_content_rect.y0 - inset_space(&pb.top)).max(0.0),
            (eff_content_rect.x1 + inset_space(&pb.right)).min(spec.width_pt),
            (eff_content_rect.y1 + inset_space(&pb.bottom)).min(spec.height_pt),
        ),
    };
    let mut out = Vec::new();
    push_page_border_edge(
        &mut out, &pb.top, frame_x0, frame_y0, frame_x1, frame_y0, true,
    );
    push_page_border_edge(
        &mut out, &pb.bottom, frame_x0, frame_y1, frame_x1, frame_y1, true,
    );
    push_page_border_edge(
        &mut out, &pb.left, frame_x0, frame_y0, frame_x0, frame_y1, false,
    );
    push_page_border_edge(
        &mut out, &pb.right, frame_x1, frame_y0, frame_x1, frame_y1, false,
    );
    out
}

pub(super) fn push_page_border_edge(
    out: &mut Vec<BorderBox>,
    edge: &Option<ResolvedBorderEdge>,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    horizontal: bool,
) {
    let Some(spec) = edge else {
        return;
    };
    let half = spec.width_pt * 0.5;
    let rect = if horizontal {
        Rect::new(x0, y0 - half, x1, y0 + half)
    } else {
        Rect::new(x0 - half, y0, x0 + half, y1)
    };
    out.push(BorderBox {
        edge: BorderEdgeKind::PageBorder,
        rect,
        style_val: spec.val.clone(),
        width_pt: spec.width_pt,
        color: spec.color.unwrap_or_else(|| RgbColor::new(0, 0, 0)),
        shadow: spec.shadow,
    });
}

/// Applies `w:vAlign` (`center`, `bottom`, `both`) to a laid-out column band's blocks.
pub(crate) fn apply_band_vertical_alignment(
    col_blocks: &mut [Vec<BlockBox>],
    v_align: PageVerticalAlign,
    band_top_pt: f64,
    band_bottom_pt: f64,
) {
    if v_align == PageVerticalAlign::Top {
        return;
    }
    let avail_h = (band_bottom_pt - band_top_pt).max(0.0);
    if avail_h <= 0.0 {
        return;
    }
    let mut min_y0 = f64::INFINITY;
    let mut max_y1 = f64::NEG_INFINITY;
    for col in col_blocks.iter() {
        for blk in col {
            let r = blk.rect();
            min_y0 = min_y0.min(r.y0);
            max_y1 = max_y1.max(r.y1);
        }
    }
    if !min_y0.is_finite() || max_y1 <= min_y0 {
        return;
    }
    let content_h = max_y1 - min_y0;
    let slack = (avail_h - content_h).max(0.0);
    if slack <= 0.25 {
        return;
    }
    match v_align {
        PageVerticalAlign::Top => {}
        PageVerticalAlign::Center => {
            let dy = ((band_top_pt + band_bottom_pt) * 0.5 - (min_y0 + max_y1) * 0.5).max(0.0);
            for col in col_blocks {
                shift_blocks_xy(col, 0.0, dy);
            }
        }
        PageVerticalAlign::Bottom => {
            let dy = (band_bottom_pt - max_y1).max(0.0);
            for col in col_blocks {
                shift_blocks_xy(col, 0.0, dy);
            }
        }
        PageVerticalAlign::Both => {
            for col in col_blocks {
                if col.len() <= 1 {
                    continue;
                }
                let col_max = col.iter().map(|b| b.rect().y1).fold(band_top_pt, f64::max);
                let col_slack = (band_bottom_pt - col_max).max(0.0);
                let gaps = (col.len() - 1) as f64;
                for (idx, blk) in col.iter_mut().enumerate().skip(1) {
                    let dy = col_slack * (idx as f64 / gaps);
                    shift_block_xy(blk, 0.0, dy);
                }
            }
        }
    }
}

/// Shifts a slice of laid-out blocks cleanly by `(dx, dy)` in page points.
pub(crate) fn shift_blocks_xy(blocks: &mut [BlockBox], dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    for blk in blocks {
        shift_block_xy(blk, dx, dy);
    }
}

/// Shifts one laid-out block (paragraph or nested table recursively) by `(dx, dy)` in page points.
pub(crate) fn shift_block_xy(blk: &mut BlockBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    match blk {
        BlockBox::Paragraph(p) => shift_paragraph_xy(Arc::make_mut(p), dx, dy),
        BlockBox::Table(t) => shift_table_xy(Arc::make_mut(t), dx, dy),
        BlockBox::SubDocument(s) => {
            let sub = Arc::make_mut(s);
            sub.rect = shift_rect(sub.rect, dx, dy);
        }
    }
}

pub(crate) fn shift_rect(r: Rect, dx: f64, dy: f64) -> Rect {
    Rect::new(r.x0 + dx, r.y0 + dy, r.x1 + dx, r.y1 + dy)
}

pub(super) fn shift_paragraph_xy(p: &mut ParagraphBox, dx: f64, dy: f64) {
    p.rect = shift_rect(p.rect, dx, dy);
    p.content_rect = shift_rect(p.content_rect, dx, dy);
    p.empty_baseline_y_pt += dy;
    p.empty_caret_x_pt += dx;
    for line in Arc::make_mut(&mut p.lines) {
        shift_line_contents_xy(line, dx, dy, false);
    }
    for b in Arc::make_mut(&mut p.borders) {
        b.rect = shift_rect(b.rect, dx, dy);
    }
    for s in Arc::make_mut(&mut p.shadings) {
        s.rect = shift_rect(s.rect, dx, dy);
    }
    for q in Arc::make_mut(&mut p.proof_squiggles) {
        q.x_pt += dx;
        q.baseline_y_pt += dy;
    }
    for ctl in Arc::make_mut(&mut p.sdt_controls) {
        ctl.rect = shift_rect(ctl.rect, dx, dy);
    }
}

pub(super) fn shift_table_xy(t: &mut TableBox, dx: f64, dy: f64) {
    t.rect = shift_rect(t.rect, dx, dy);
    for b in Arc::make_mut(&mut t.borders) {
        b.rect = shift_rect(b.rect, dx, dy);
    }
    for s in Arc::make_mut(&mut t.shadings) {
        s.rect = shift_rect(s.rect, dx, dy);
    }
    for row in Arc::make_mut(&mut t.rows) {
        row.rect = shift_rect(row.rect, dx, dy);
        for cell in Arc::make_mut(&mut row.cells) {
            cell.rect = shift_rect(cell.rect, dx, dy);
            shift_blocks_xy(Arc::make_mut(&mut cell.blocks), dx, dy);
        }
    }
}

/// Shared line-coordinate shifter used both by initial placement (`reset_y0 = true`) and post-layout shifts (`reset_y0 = false`).
pub(crate) fn shift_line_contents_xy(line: &mut LineBox, dx: f64, dy: f64, reset_y0: bool) {
    let is_vert = line.vertical_mode.is_vertical_flow();
    line.rect = if reset_y0 && !is_vert {
        Rect::new(
            line.rect.x0 + dx,
            dy,
            line.rect.x1 + dx,
            dy + line.rect.height(),
        )
    } else {
        shift_rect(line.rect, dx, dy)
    };
    if is_vert {
        line.baseline_y_pt += dx;
    } else {
        line.baseline_y_pt += dy;
    }

    for r in Arc::make_mut(&mut line.runs) {
        r.x_pt += dx;
        r.baseline_y_pt += dy;
        for g in Arc::make_mut(&mut r.glyphs) {
            g.x_pt += dx as f32;
            g.y_pt += dy as f32;
        }
    }
    for sp in Arc::make_mut(&mut line.spacers) {
        sp.x_pt += dx;
        sp.y_pt += dy;
        match &mut sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => {
                shift_drawing_box(Arc::make_mut(db), dx, dy);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                crate::omml::shift_math_layout_box(Arc::make_mut(mb), dx, dy);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                crate::model::shift_ruby_layout_box(Arc::make_mut(rb), dx, dy);
            }
            InlineSpacerKind::AttachmentCard(card) => {
                crate::drawing::shift_attachment_card(Arc::make_mut(card), dx, dy);
            }
            _ => {}
        }
    }
    for tl in Arc::make_mut(&mut line.tab_leaders) {
        tl.rect = shift_rect(tl.rect, dx, dy);
        if is_vert {
            tl.baseline_y_pt += dx;
        } else {
            tl.baseline_y_pt += dy;
        }
    }
    for sh in Arc::make_mut(&mut line.shadings) {
        sh.rect = shift_rect(sh.rect, dx, dy);
    }
    for b in Arc::make_mut(&mut line.inline_borders) {
        b.rect = shift_rect(b.rect, dx, dy);
    }
    for mark in Arc::make_mut(&mut line.formatting_marks) {
        mark.x_pt += dx;
        mark.baseline_y_pt += dy;
    }
    if let Some(ref mut img) = line.list_bullet_image {
        let img_mut = Arc::make_mut(img);
        img_mut.rect = shift_rect(img_mut.rect, dx, dy);
    }
}

pub(crate) fn shift_drawing_box(db: &mut DrawingBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    db.rect = shift_rect(db.rect, dx, dy);
    if let Some(vp) = &mut db.vector_path {
        vp.apply_affine(kurbo::Affine::translate((dx, dy)));
    }
    if !db.textbox_blocks.is_empty() {
        let mut tb: Vec<BlockBox> = db.textbox_blocks.iter().cloned().collect();
        shift_blocks_xy(&mut tb, dx, dy);
        db.textbox_blocks = Arc::from(tb);
    }
    if !db.diagram_shapes.is_empty() {
        let mut shapes: Vec<crate::smartart::DiagramShapeBox> = db.diagram_shapes.to_vec();
        crate::smartart::shift_diagram_shapes(&mut shapes, dx, dy);
        db.diagram_shapes = Arc::from(shapes);
    }
    if let Some(card) = &mut db.attachment_card {
        crate::drawing::shift_attachment_card(Arc::make_mut(card), dx, dy);
    }
    if let Some(ex) = &mut db.style_extras {
        crate::model::shift_drawing_style_extras(Arc::make_mut(ex), dx, dy);
    }
}

/// Parses document-level `<w:background>` / `<v:background>` / `<v:fill>`.
pub(crate) fn parse_page_background(pkg: &OoxmlPackage) -> Option<PageBackground> {
    let main_part = pkg.main_part();
    let w_bg = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))?;

    let v_bg = w_bg
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "background");

    if let Some(vb) = v_bg
        && attr_local(vb, "filled")
            .is_some_and(|v| v.eq_ignore_ascii_case("f") || v.eq_ignore_ascii_case("false"))
    {
        return None;
    }

    let w_color = w_bg.wml_attr("color").and_then(parse_vml_color);
    let v_fillcolor = v_bg
        .and_then(|vb| attr_local(vb, "fillcolor"))
        .and_then(parse_vml_color);

    // Word omits page fill when neither <w:background w:color> nor <v:background fillcolor> is set.
    let base_color = w_color.or(v_fillcolor)?;

    let v_fill = v_bg.and_then(|vb| {
        vb.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.local_name.as_ref() == "fill")
    });

    let fill = v_fill.and_then(|vf| {
        let ftype = attr_local(vf, "type").unwrap_or("solid");
        let fg_color = v_fillcolor.unwrap_or(base_color);
        let color2 = attr_local(vf, "color2")
            .and_then(parse_vml_color)
            .unwrap_or(RgbColor::new(255, 255, 255));
        let rel_id = attr_local(vf, "id").map(Arc::<str>::from);
        let part_id = pkg.main_part_id().clone();

        match ftype {
            "pattern" => rel_id.map(|rel_id| VmlBackgroundFill::PatternImage {
                part_id,
                rel_id,
                fg_color,
                bg_color: color2,
            }),
            "frame" => rel_id.map(|rel_id| VmlBackgroundFill::FrameImage { part_id, rel_id }),
            "tile" => rel_id.map(|rel_id| VmlBackgroundFill::TileImage { part_id, rel_id }),
            "gradient" => {
                let angle_deg = attr_local(vf, "angle")
                    .and_then(|s| {
                        <f64 as lexical_parse_float::FromLexical>::from_lexical(s.trim().as_bytes())
                            .ok()
                    })
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0);
                let focus = parse_vml_pct(attr_local(vf, "focus").unwrap_or("0")).unwrap_or(0.0);
                let stops = parse_vml_gradient_stops(vf, fg_color, color2, focus, false);
                Some(VmlBackgroundFill::LinearGradient {
                    angle_deg,
                    focus,
                    stops: Arc::from(stops),
                })
            }
            "gradientRadial" => {
                let focus = parse_vml_pct(attr_local(vf, "focus").unwrap_or("0")).unwrap_or(0.0);
                let has_center = vf
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|e| {
                        e.local_name.as_ref() == "fill"
                            && attr_local(e, "type") == Some("gradientCenter")
                    });
                let (cx, cy) = parse_vml_focus_position(attr_local(vf, "focusposition"))
                    .unwrap_or(if has_center { (0.5, 0.5) } else { (0.0, 0.0) });
                let stops = parse_vml_gradient_stops(vf, fg_color, color2, focus, true);
                Some(VmlBackgroundFill::RadialGradient {
                    center_x: cx,
                    center_y: cy,
                    stops: Arc::from(stops),
                })
            }
            _ => None,
        }
    });

    Some(PageBackground { base_color, fill })
}

pub(super) fn attr_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn parse_vml_pct(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if let Some(pct) = t.strip_suffix('%') {
        <f64 as lexical_parse_float::FromLexical>::from_lexical(pct.trim().as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100.0).clamp(-1.0, 1.0))
    } else {
        <f64 as lexical_parse_float::FromLexical>::from_lexical(t.as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(-1.0, 1.0))
    }
}

pub(super) fn parse_vml_focus_position(raw: Option<&str>) -> Option<(f64, f64)> {
    let raw = raw?.trim();
    let (a, b) = raw.split_once(',')?;
    let parse_coord = |s: &str| -> Option<f64> {
        let t = s.trim();
        let val = if let Some(p) = t.strip_suffix('%') {
            <f64 as lexical_parse_float::FromLexical>::from_lexical(p.trim().as_bytes()).ok()?
                / 100.0
        } else {
            <f64 as lexical_parse_float::FromLexical>::from_lexical(t.as_bytes()).ok()?
        };
        val.is_finite().then_some(val.clamp(0.0, 1.0))
    };
    Some((parse_coord(a)?, parse_coord(b)?))
}

pub(super) fn parse_vml_gradient_stops(
    vf: &OoxmlElement,
    c1: RgbColor,
    c2: RgbColor,
    focus: f64,
    is_radial: bool,
) -> Vec<GradientStop> {
    if let Some(raw_colors) = attr_local(vf, "colors") {
        let mut stops = Vec::new();
        for entry in raw_colors.split(';') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((pos_raw, col_raw)) = entry.split_once(char::is_whitespace) else {
                continue;
            };
            let pos = if let Some(fixed) = pos_raw.trim().strip_suffix('f') {
                <f64 as lexical_parse_float::FromLexical>::from_lexical(fixed.as_bytes())
                    .ok()
                    .map(|v| (v / 65536.0).clamp(0.0, 1.0))
            } else {
                <f64 as lexical_parse_float::FromLexical>::from_lexical(pos_raw.trim().as_bytes())
                    .ok()
                    .map(|v| v.clamp(0.0, 1.0))
            };
            if let (Some(pos), Some(color)) = (pos, parse_vml_color(col_raw)) {
                stops.push(GradientStop {
                    pos,
                    color,
                    alpha: 1.0,
                });
            }
        }
        if stops.len() >= 2 {
            if is_radial && focus >= 0.99 {
                for st in &mut stops {
                    st.pos = 1.0 - st.pos;
                }
            }
            stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            return stops;
        }
    }
    if !is_radial && (focus - 0.5).abs() < 0.05 {
        return vec![
            GradientStop {
                pos: 0.0,
                color: c1,
                alpha: 1.0,
            },
            GradientStop {
                pos: 0.5,
                color: c2,
                alpha: 1.0,
            },
            GradientStop {
                pos: 1.0,
                color: c1,
                alpha: 1.0,
            },
        ];
    }
    if focus >= 0.99 {
        vec![
            GradientStop {
                pos: 0.0,
                color: c2,
                alpha: 1.0,
            },
            GradientStop {
                pos: 1.0,
                color: c1,
                alpha: 1.0,
            },
        ]
    } else {
        vec![
            GradientStop {
                pos: 0.0,
                color: c1,
                alpha: 1.0,
            },
            GradientStop {
                pos: 1.0,
                color: c2,
                alpha: 1.0,
            },
        ]
    }
}

pub(crate) fn parse_vml_color(raw: &str) -> Option<RgbColor> {
    let base = raw.split_whitespace().next()?;
    if let Some(hex) = base.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some(RgbColor::new(r, g, b));
        }
        return RgbColor::from_hex(hex);
    }
    if let Some(rgb) = RgbColor::from_hex(base) {
        return Some(rgb);
    }
    crate::theme_fmt::parse_preset_color_name(base)
}

pub(super) fn is_standard_line_border(val: &str) -> bool {
    matches!(
        val.to_ascii_lowercase().as_str(),
        "nil"
            | "none"
            | "single"
            | "thick"
            | "double"
            | "dotted"
            | "dashed"
            | "dashsmallgap"
            | "dotdash"
            | "dashdotstroked"
            | "dotdotdash"
            | "triple"
            | "thinthicksmallgap"
            | "thickthinsmallgap"
            | "thinthickthinsmallgap"
            | "thinthickmediumgap"
            | "thickthinmediumgap"
            | "thinthickthinmediumgap"
            | "thinthicklargegap"
            | "thickthinlargegap"
            | "thinthickthinlargegap"
            | "wave"
            | "doublewave"
            | "threedemboss"
            | "threedengrave"
            | "outset"
            | "inset"
    )
}
