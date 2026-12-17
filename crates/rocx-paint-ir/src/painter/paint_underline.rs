use super::{
    BorderBox, BorderEdgeKind, DisplayCommand, FORMAT_CHANGE_TINT_ALPHA, FidelityDiagnosticKind,
    FidelityDiagnostics, FontVariationCoord, MAX_TAB_LEADER_GLYPHS, MAX_WAVE_HALF_PERIODS,
    PageDisplayList, PositionedGlyph, PositionedRun, RevisionDecoration, RevisionKind, Rgba8,
    StrokeDash, TabLeaderBox, UnderlineStyle, VariableGlyphRun, WAVE_AMPLITUDE_PT,
    WAVE_HALF_PERIOD_PT, adapt_color_for_dark_canvas, author_markup_color, border_rect_to_path,
    border_style_to_dash, emit_border_stroke, emit_styled_border_geometry, fill_positive_rect,
    pack_synthesis_flags, rgb_to_rgba8,
};

pub(super) const fn revision_glyph_color(base: Rgba8, rev: Option<RevisionDecoration>) -> Rgba8 {
    let Some(dec) = rev else {
        return base;
    };
    match dec.kind {
        RevisionKind::FormatChange
        | RevisionKind::NumberingChange
        | RevisionKind::TableCellMerge => base,
        RevisionKind::Insertion
        | RevisionKind::Deletion
        | RevisionKind::MoveFrom
        | RevisionKind::MoveTo
        | RevisionKind::ParagraphMarkInsert
        | RevisionKind::ParagraphMarkDelete
        | RevisionKind::TableRowInsert
        | RevisionKind::TableRowDelete
        | RevisionKind::TableCellInsert
        | RevisionKind::TableCellDelete
        | RevisionKind::CustomXmlInsert
        | RevisionKind::CustomXmlDelete
        | RevisionKind::CustomXmlMoveFrom
        | RevisionKind::CustomXmlMoveTo => author_markup_color(dec.author_color),
    }
}

pub(super) fn paint_table_cell_revision_overlay(
    cell: &rocx_layout::TableCellBox,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let Some(dec) = cell.revision_decoration else {
        return;
    };
    let r = cell.rect;
    if !r.x0.is_finite()
        || !r.y0.is_finite()
        || !r.x1.is_finite()
        || !r.y1.is_finite()
        || r.width() <= 0.0
        || r.height() <= 0.0
    {
        return;
    }
    let rev_color = adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
    let (alpha, dash) = match dec.kind {
        RevisionKind::TableCellInsert => (24u8, StrokeDash::Solid),
        RevisionKind::TableCellDelete => (28u8, StrokeDash::Dashed),
        RevisionKind::TableCellMerge => (20u8, StrokeDash::Dotted),
        _ => (20u8, StrokeDash::Dotted),
    };
    fill_positive_rect(
        r,
        Rgba8::rgba(rev_color.r, rev_color.g, rev_color.b, alpha),
        list,
    );
    let inset = 0.75_f64.min(r.width() * 0.25).min(r.height() * 0.25);
    let inner = kurbo::Rect::new(r.x0 + inset, r.y0 + inset, r.x1 - inset, r.y1 - inset);
    if inner.width() > 0.0 && inner.height() > 0.0 {
        let mut rect_path = kurbo::BezPath::new();
        rect_path.move_to((inner.x0, inner.y0));
        rect_path.line_to((inner.x1, inner.y0));
        rect_path.line_to((inner.x1, inner.y1));
        rect_path.line_to((inner.x0, inner.y1));
        rect_path.close_path();
        list.push(DisplayCommand::StrokePathStyled {
            path: rect_path,
            color: rev_color,
            width_pt: 1.0,
            dash,
        });
    }
    if dec.kind == RevisionKind::TableCellDelete {
        let mut cross = kurbo::BezPath::new();
        cross.move_to((r.x0, r.y0));
        cross.line_to((r.x1, r.y1));
        cross.move_to((r.x0, r.y1));
        cross.line_to((r.x1, r.y0));
        list.push(DisplayCommand::StrokePathStyled {
            path: cross,
            color: rev_color,
            width_pt: 0.75,
            dash: StrokeDash::Solid,
        });
    }
}

pub(super) fn paint_revision_format_tint(
    run: &PositionedRun,
    dec: RevisionDecoration,
    baseline_shift_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if !matches!(
        dec.kind,
        RevisionKind::FormatChange | RevisionKind::NumberingChange | RevisionKind::TableCellMerge
    ) || run.width_pt <= 0.0
        || !run.width_pt.is_finite()
        || !run.x_pt.is_finite()
        || !run.baseline_y_pt.is_finite()
    {
        return;
    }
    let rev_color = adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
    let eff_baseline_y = run.baseline_y_pt - f64::from(baseline_shift_pt);
    let y0 = eff_baseline_y - run.ascent_pt.max(0.0);
    let y1 = eff_baseline_y + run.descent_pt.max(0.0);
    if y0.is_finite() && y1.is_finite() {
        fill_positive_rect(
            kurbo::Rect::new(run.x_pt, y0, run.x_pt + run.width_pt, y1),
            Rgba8::rgba(
                rev_color.r,
                rev_color.g,
                rev_color.b,
                FORMAT_CHANGE_TINT_ALPHA,
            ),
            list,
        );
    }
}

pub(super) fn paint_revision_decoration(
    run: &PositionedRun,
    dec: RevisionDecoration,
    baseline_shift_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if run.width_pt <= 0.0
        || !run.width_pt.is_finite()
        || !run.x_pt.is_finite()
        || !run.baseline_y_pt.is_finite()
    {
        return;
    }
    let x0 = run.x_pt;
    let x1 = run.x_pt + run.width_pt;
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_baseline_y = run.baseline_y_pt - f64::from(baseline_shift_pt);
    let rev_color = adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
    let base_thick = (size * 0.065).clamp(0.5, 2.5);
    let ul_offset = if run.underline != UnderlineStyle::None {
        1.5
    } else {
        0.0
    };
    let ul_y = eff_baseline_y + (size * 0.14).max(1.2) + ul_offset;
    let strike_y = eff_baseline_y - size * 0.28;

    match dec.kind {
        RevisionKind::Insertion
        | RevisionKind::ParagraphMarkInsert
        | RevisionKind::TableRowInsert
        | RevisionKind::TableCellInsert
        | RevisionKind::CustomXmlInsert => {
            emit_horizontal_styled(
                x0,
                x1,
                ul_y,
                rev_color,
                base_thick as f32,
                StrokeDash::Solid,
                list,
            );
        }
        RevisionKind::Deletion
        | RevisionKind::ParagraphMarkDelete
        | RevisionKind::TableRowDelete
        | RevisionKind::TableCellDelete
        | RevisionKind::CustomXmlDelete => {
            emit_horizontal_styled(
                x0,
                x1,
                strike_y,
                rev_color,
                base_thick as f32,
                StrokeDash::Solid,
                list,
            );
        }
        RevisionKind::MoveTo | RevisionKind::CustomXmlMoveTo => {
            emit_horizontal_styled(
                x0,
                x1,
                ul_y,
                rev_color,
                (base_thick * 2.0) as f32,
                StrokeDash::Double,
                list,
            );
        }
        RevisionKind::MoveFrom | RevisionKind::CustomXmlMoveFrom => {
            emit_horizontal_styled(
                x0,
                x1,
                strike_y,
                rev_color,
                (base_thick * 2.0) as f32,
                StrokeDash::Double,
                list,
            );
        }
        RevisionKind::FormatChange
        | RevisionKind::NumberingChange
        | RevisionKind::TableCellMerge => {
            emit_horizontal_styled(
                x0,
                x1,
                ul_y,
                rev_color,
                base_thick as f32,
                StrokeDash::Dotted,
                list,
            );
        }
    }
}

pub(crate) fn push_glyph_run(
    font_key: u64,
    size_pt: f32,
    color: Rgba8,
    synthesis_flags: u8,
    variations: &[FontVariationCoord],
    glyphs: Vec<PositionedGlyph>,
    list: &mut PageDisplayList,
) {
    if glyphs.is_empty() {
        return;
    }
    if !variations.is_empty() {
        let encoded = variations
            .iter()
            .map(|coord| (u32::from_be_bytes(coord.tag), coord.value))
            .collect();
        list.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key,
                size_pt,
                color,
                synthesis_flags,
                variations: encoded,
                glyphs,
            },
        )));
    } else if synthesis_flags == 0 {
        list.push(DisplayCommand::DrawGlyphRun {
            font_key,
            size_pt,
            color,
            glyphs,
        });
    } else {
        list.push(DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt,
            color,
            synthesis_flags,
            glyphs,
        });
    }
}

pub(super) fn paint_run_decorations(
    run: &PositionedRun,
    fg_color: Rgba8,
    baseline_shift_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if run.width_pt <= 0.0 || !run.width_pt.is_finite() {
        return;
    }
    let x0 = run.x_pt;
    let x1 = run.x_pt + run.width_pt;
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_baseline_y = run.baseline_y_pt - f64::from(baseline_shift_pt);

    if run.underline != UnderlineStyle::None {
        let ul_color = run.underline_color.map_or(fg_color, |c| {
            adapt_color_for_dark_canvas(rgb_to_rgba8(c), dark_canvas)
        });
        let ul_y = eff_baseline_y + (size * 0.14).max(1.2);
        paint_underline(run.underline, x0, x1, ul_y, size, ul_color, list);
    }

    if run.double_strike {
        let mid_y = eff_baseline_y - size * 0.28;
        let thick = ((size * 0.06).clamp(0.5, 2.0) * 1.8) as f32;
        emit_horizontal_styled(x0, x1, mid_y, fg_color, thick, StrokeDash::Double, list);
    } else if run.strike {
        let y = eff_baseline_y - size * 0.28;
        let thick = (size * 0.06).clamp(0.5, 2.0);
        emit_horizontal_solid(x0, x1, y, fg_color, thick, list);
    }
}

pub(super) fn paint_underline(
    style: UnderlineStyle,
    x0: f64,
    x1: f64,
    y: f64,
    font_size_pt: f64,
    color: Rgba8,
    list: &mut PageDisplayList,
) {
    let base_thick = (font_size_pt * 0.065).clamp(0.5, 2.5);
    match style {
        UnderlineStyle::None => {}
        UnderlineStyle::Single | UnderlineStyle::Words => {
            emit_horizontal_solid(x0, x1, y, color, base_thick, list);
        }
        UnderlineStyle::Thick => {
            emit_horizontal_solid(x0, x1, y, color, base_thick * 1.8, list);
        }
        UnderlineStyle::Double => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 2.0) as f32,
                StrokeDash::Double,
                list,
            );
        }
        UnderlineStyle::Dotted => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                base_thick as f32,
                StrokeDash::Dotted,
                list,
            );
        }
        UnderlineStyle::DottedHeavy => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 1.8) as f32,
                StrokeDash::Dotted,
                list,
            );
        }
        UnderlineStyle::Dash | UnderlineStyle::DashLong => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                base_thick as f32,
                StrokeDash::Dashed,
                list,
            );
        }
        UnderlineStyle::DashedHeavy | UnderlineStyle::DashLongHeavy => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 1.8) as f32,
                StrokeDash::Dashed,
                list,
            );
        }
        UnderlineStyle::DotDash | UnderlineStyle::DotDotDash => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                base_thick as f32,
                StrokeDash::DashDot,
                list,
            );
        }
        UnderlineStyle::DashDotHeavy | UnderlineStyle::DashDotDotHeavy => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 1.8) as f32,
                StrokeDash::DashDot,
                list,
            );
        }
        UnderlineStyle::Wave => {
            emit_wave_stroke(x0, x1, y, color, base_thick.max(0.75), list);
        }
        UnderlineStyle::WavyHeavy => {
            emit_wave_stroke(x0, x1, y, color, (base_thick * 1.8).max(1.25), list);
        }
        UnderlineStyle::WavyDouble => {
            let stroke_w = (base_thick * 0.8).max(0.55);
            let gap = (base_thick * 1.1).max(1.0);
            emit_wave_stroke(x0, x1, y - gap, color, stroke_w, list);
            emit_wave_stroke(x0, x1, y + gap, color, stroke_w, list);
        }
    }
}

pub(super) fn emit_wave_stroke(
    x0: f64,
    x1: f64,
    mid_y: f64,
    color: Rgba8,
    width_pt: f64,
    list: &mut PageDisplayList,
) {
    let Some(path) = build_wave_underline_path(x0, x1, mid_y) else {
        return;
    };
    list.push(DisplayCommand::StrokePath {
        path,
        color,
        width_pt,
    });
}

pub(super) fn build_wave_underline_path(x0: f64, x1: f64, mid_y: f64) -> Option<kurbo::BezPath> {
    if !x0.is_finite() || !x1.is_finite() || !mid_y.is_finite() || x1 <= x0 {
        return None;
    }
    let steps_f = ((x1 - x0) / WAVE_HALF_PERIOD_PT).ceil();
    let mut path = kurbo::BezPath::new();
    if !steps_f.is_finite() || steps_f > MAX_WAVE_HALF_PERIODS {
        path.move_to((x0, mid_y));
        path.line_to((x1, mid_y));
        return Some(path);
    }
    let steps = (steps_f as usize).max(1);
    path.move_to((x0, mid_y));
    for k in 1..=steps {
        let next_x = (x0 + (k as f64) * WAVE_HALF_PERIOD_PT).min(x1);
        let prev_x = x0 + ((k - 1) as f64) * WAVE_HALF_PERIOD_PT;
        let prev_y = wave_y_at(k - 1, mid_y);
        let target_y = wave_y_at(k, mid_y);
        let y = if k == steps && next_x < prev_x + WAVE_HALF_PERIOD_PT {
            let t = ((next_x - prev_x) / WAVE_HALF_PERIOD_PT).clamp(0.0, 1.0);
            prev_y + (target_y - prev_y) * t
        } else {
            target_y
        };
        path.line_to((next_x, y));
    }
    Some(path)
}

pub(super) const fn wave_y_at(step: usize, mid_y: f64) -> f64 {
    if step == 0 {
        mid_y
    } else if step.is_multiple_of(2) {
        mid_y + WAVE_AMPLITUDE_PT
    } else {
        mid_y - WAVE_AMPLITUDE_PT
    }
}

pub(super) fn emit_horizontal_solid(
    x0: f64,
    x1: f64,
    y: f64,
    color: Rgba8,
    width_pt: f64,
    list: &mut PageDisplayList,
) {
    let mut path = kurbo::BezPath::new();
    path.move_to((x0, y));
    path.line_to((x1, y));
    list.push(DisplayCommand::StrokePath {
        path,
        color,
        width_pt,
    });
}

pub(super) fn emit_horizontal_styled(
    x0: f64,
    x1: f64,
    y: f64,
    color: Rgba8,
    width_pt: f32,
    dash: StrokeDash,
    list: &mut PageDisplayList,
) {
    let mut path = kurbo::BezPath::new();
    path.move_to((x0, y));
    path.line_to((x1, y));
    list.push(DisplayCommand::StrokePathStyled {
        path,
        color,
        width_pt,
        dash,
    });
}

pub(super) fn paint_tab_leader(
    tl: &TabLeaderBox,
    is_vertical_flow: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if tl.glyph_count == 0
        || !tl.font_size_pt.is_finite()
        || tl.font_size_pt <= 0.0
        || !tl.advance_pt.is_finite()
        || tl.advance_pt <= 0.0
        || !tl.rect.x0.is_finite()
        || !tl.rect.y0.is_finite()
        || !tl.offset_pt.is_finite()
        || !tl.baseline_y_pt.is_finite()
    {
        return;
    }
    let count = tl.glyph_count.min(MAX_TAB_LEADER_GLYPHS);
    let mut glyphs = Vec::with_capacity(count);
    let vert = is_vertical_flow;
    if vert {
        list.push(DisplayCommand::PushTransform(
            kurbo::Affine::translate((tl.baseline_y_pt, tl.rect.y0))
                * kurbo::Affine::rotate(std::f64::consts::FRAC_PI_2),
        ));
    }
    let y = if vert { 0.0 } else { tl.baseline_y_pt as f32 };
    let x_base = if vert { 0.0 } else { tl.rect.x0 };
    for i in 0..count {
        let x = x_base + tl.offset_pt + (i as f64) * tl.advance_pt;
        glyphs.push(PositionedGlyph {
            glyph_id: tl.glyph_id,
            x: x as f32,
            y,
        });
    }
    push_glyph_run(
        tl.font_key.0,
        tl.font_size_pt,
        adapt_color_for_dark_canvas(rgb_to_rgba8(tl.color), dark_canvas),
        pack_synthesis_flags(tl.synthesis),
        &[],
        glyphs,
        list,
    );
    if vert {
        list.push(DisplayCommand::PopTransform);
    }
}

pub(super) fn paint_page_border_box(
    border: &BorderBox,
    page_w: f64,
    page_h: f64,
    dark_canvas: bool,
    diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    let cast_shadow = is_page_border_shadow_side(border, page_w, page_h);
    paint_border_box_inner(border, !cast_shadow, dark_canvas, diagnostics, list);
}

pub(super) fn is_page_border_shadow_side(border: &BorderBox, page_w: f64, page_h: f64) -> bool {
    let r = border.rect;
    let is_horizontal = if (r.width() - r.height()).abs() > 1e-6 && border.width_pt > 0.0 {
        let h_err = (r.height() - border.width_pt).abs();
        let v_err = (r.width() - border.width_pt).abs();
        if (h_err - v_err).abs() > 1e-6 {
            h_err < v_err
        } else {
            r.width() >= r.height()
        }
    } else {
        r.width() >= r.height()
    };
    if is_horizontal {
        (r.y0 + r.y1) * 0.5 >= page_h * 0.5
    } else {
        (r.x0 + r.x1) * 0.5 >= page_w * 0.5
    }
}

pub(super) fn paint_border_box(
    border: &BorderBox,
    suppress_shadow: bool,
    dark_canvas: bool,
    diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    let side_suppress = match border.edge {
        BorderEdgeKind::Top
        | BorderEdgeKind::Left
        | BorderEdgeKind::Between
        | BorderEdgeKind::Bar
        | BorderEdgeKind::ColumnSeparator
        | BorderEdgeKind::NoteSeparator => true,
        BorderEdgeKind::Bottom
        | BorderEdgeKind::Right
        | BorderEdgeKind::PageBorder
        | BorderEdgeKind::InlineRun
        | BorderEdgeKind::TableCell
        | BorderEdgeKind::TableCellTl2Br
        | BorderEdgeKind::TableCellTr2Bl => false,
    };
    paint_border_box_inner(
        border,
        suppress_shadow || side_suppress,
        dark_canvas,
        diagnostics,
        list,
    );
}

pub(super) fn is_supported_border_style(style_lc: &str) -> bool {
    matches!(
        style_lc,
        "single"
            | "dotted"
            | "dashed"
            | "dashsmallgap"
            | "dotdash"
            | "dashdotstroked"
            | "dotdotdash"
            | "double"
            | "triple"
            | "thinthicksmallgap"
            | "thinthickmediumgap"
            | "thinthicklargegap"
            | "thickthinsmallgap"
            | "thickthinmediumgap"
            | "thickthinlargegap"
            | "thinthickthinsmallgap"
            | "thinthickthinmediumgap"
            | "thinthickthinlargegap"
            | "inset"
            | "outset"
            | "wave"
            | "doublewave"
    )
}

pub(super) fn paint_border_box_inner(
    border: &BorderBox,
    suppress_shadow: bool,
    dark_canvas: bool,
    diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    if border.width_pt <= 0.0 || !border.width_pt.is_finite() {
        return;
    }
    let val = border.style_val.as_ref();
    if val.eq_ignore_ascii_case("none") || val.eq_ignore_ascii_case("nil") {
        return;
    }
    let path = border_rect_to_path(border);
    let color = adapt_color_for_dark_canvas(rgb_to_rgba8(border.color), dark_canvas);
    if border.edge == BorderEdgeKind::PageBorder
        && crate::art_borders::paint_art_border_edge(border, color, list)
    {
        return;
    }
    if let Some(diag) = diagnostics
        && !is_supported_border_style(&val.to_ascii_lowercase())
    {
        diag.record(
            FidelityDiagnosticKind::UnsupportedBorderStyle,
            "border_fallback_solid",
        );
    }

    if border.shadow && !suppress_shadow {
        let shadow_color = Rgba8::rgba(0, 0, 0, 96);
        let shadow_w = border.width_pt.clamp(0.75, 2.5);
        let offset = border.width_pt.clamp(1.0, 2.5);
        let shadow_path = if border.edge == BorderEdgeKind::InlineRun {
            let r = border.rect;
            let mut sp = kurbo::BezPath::new();
            sp.move_to((r.x0 + offset, r.y1 + offset));
            sp.line_to((r.x1 + offset, r.y1 + offset));
            sp.line_to((r.x1 + offset, r.y0 + offset));
            sp
        } else {
            kurbo::Affine::translate((offset, offset)) * path.clone()
        };
        emit_border_stroke(
            shadow_path,
            shadow_color,
            shadow_w,
            border_style_to_dash(val),
            list,
        );
    }
    emit_styled_border_geometry(val, &path, color, border.width_pt, list);
}

pub(super) fn linear_segment_endpoints(
    path: &kurbo::BezPath,
) -> Option<(kurbo::Point, kurbo::Point)> {
    let els = path.elements();
    if els.len() == 2
        && let (kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)) = (els[0], els[1])
    {
        return Some((p0, p1));
    }
    None
}

pub(super) fn offset_segment_path(
    p0: kurbo::Point,
    p1: kurbo::Point,
    nx: f64,
    ny: f64,
    off: f64,
) -> kurbo::BezPath {
    let mut bp = kurbo::BezPath::new();
    bp.move_to((p0.x + nx * off, p0.y + ny * off));
    bp.line_to((p1.x + nx * off, p1.y + ny * off));
    bp
}
