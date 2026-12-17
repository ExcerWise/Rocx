use super::{
    ACCENT_TOKENS, Arc, AxisKind, AxisStyle, BTreeMap, BezPath, CX_NS, ChartCtx, ChartTextStyle,
    DEFAULT_PALETTE, DataLabelSpec, DiagramShapeBox, ErrorBarsSpec, ErrorValType,
    GlyphPositionSlot, LegacyTextEffects, MAX_CHART_POINTS, MAX_CHART_SHAPES, NodeId, OoxmlElement,
    OoxmlNode, OoxmlPackage, ParsedAxis, PartId, PositionedRun, PositionedRunExtras,
    PositionedRunKind, Rect, RgbColor, ShapeFill, ShapeStrokeDash, TextMeasurer, ThemeCatalog,
    TrendKind, TrendlineSpec, UnderlineStyle, VerticalAlign, VerticalRunOrientation, XmlNamespace,
    find_child_local, render_chart_ex_space, render_chart_space, resolve_fill_and_stroke_full,
    resolve_rel_target, shape_text_line,
};

/// Resolves `<c:chart r:id="..."/>`, `<cx:chart r:id="..."/>`, or `<c16r2:chart r:id="..."/>`
/// relative to `part_id` and lowers it into bounded vector shapes.
pub(crate) fn resolve_chart_diagram_shapes(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
    chart_el: &OoxmlElement,
    bounds: Rect,
    theme: &ThemeCatalog,
    measurer: Option<&dyn TextMeasurer>,
) -> Arc<[DiagramShapeBox]> {
    let Some(rel_id) = chart_el
        .attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "id"
                && (a.namespace == XmlNamespace::Rels || a.namespace == XmlNamespace::None)
        })
        .or_else(|| {
            chart_el
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "id")
        })
        .map(|a| a.value.as_ref())
    else {
        return Arc::from([]);
    };
    let Some(target_part_id) = resolve_rel_target(pkg, part_id, rel_id) else {
        return Arc::from([]);
    };
    let Some(chart_part) = pkg.part(target_part_id) else {
        return Arc::from([]);
    };
    let root = &chart_part.root;
    if root.local_name.as_ref() != "chartSpace" {
        return Arc::from([]);
    }
    if bounds.width() <= 4.0 || bounds.height() <= 4.0 {
        return Arc::from([]);
    }

    let mut out = Vec::new();
    let ctx = ChartCtx {
        part_id: target_part_id,
        drawing_id,
        theme,
        measurer,
    };
    if root.namespace.as_str() == CX_NS || root.namespace.as_str().contains("chartex") {
        render_chart_ex_space(&ctx, root, bounds, &mut out);
    } else {
        render_chart_space(&ctx, root, bounds, &mut out);
    }
    Arc::from(out)
}

pub(crate) fn c_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(crate) fn child_val<'a>(parent: &'a OoxmlElement, child_name: &str) -> Option<&'a str> {
    let ch = find_child_local(parent, child_name)?;
    c_attr(ch, "val")
}

pub(crate) fn parse_bool_child(parent: &OoxmlElement, child_name: &str, default: bool) -> bool {
    match find_child_local(parent, child_name) {
        None => default,
        Some(el) => !matches!(c_attr(el, "val"), Some("0" | "false" | "off")),
    }
}

pub(crate) fn theme_series_color(theme: &ThemeCatalog, idx: usize) -> RgbColor {
    let token = ACCENT_TOKENS[idx % ACCENT_TOKENS.len()];
    theme
        .resolve_color(token)
        .unwrap_or(DEFAULT_PALETTE[idx % DEFAULT_PALETTE.len()])
}

pub(crate) fn shade_rgb(c: RgbColor, factor: f64) -> RgbColor {
    let clamp_ch = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    if factor <= 1.0 {
        RgbColor::new(
            clamp_ch(f64::from(c.r) * factor),
            clamp_ch(f64::from(c.g) * factor),
            clamp_ch(f64::from(c.b) * factor),
        )
    } else {
        let t = (factor - 1.0).min(0.85);
        RgbColor::new(
            clamp_ch(f64::from(c.r) + (255.0 - f64::from(c.r)) * t),
            clamp_ch(f64::from(c.g) + (255.0 - f64::from(c.g)) * t),
            clamp_ch(f64::from(c.b) + (255.0 - f64::from(c.b)) * t),
        )
    }
}

pub(crate) fn make_box(
    rect: Rect,
    vector_path: Option<BezPath>,
    fill_color: Option<RgbColor>,
    shape_fill: Option<Box<ShapeFill>>,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
    stroke_dash: ShapeStrokeDash,
) -> DiagramShapeBox {
    DiagramShapeBox {
        rect,
        vector_path,
        fill_color,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
        runs: Vec::new(),
        image: None,
        shape_fill,
        text_warp: None,
        style_extras: None,
    }
}

pub(crate) fn push_shape(out: &mut Vec<DiagramShapeBox>, shape: DiagramShapeBox) {
    if out.len() < MAX_CHART_SHAPES {
        out.push(shape);
    }
}

pub(crate) fn extract_rich_text(el: &OoxmlElement) -> String {
    let mut text = String::new();
    for node in &el.children {
        if let OoxmlNode::Element(ce) = node {
            if ce.local_name.as_ref() == "p" {
                if !text.is_empty() {
                    text.push(' ');
                }
                collect_t_text(ce, &mut text);
            } else {
                let inner = extract_rich_text(ce);
                if !inner.is_empty() {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(&inner);
                }
            }
        }
    }
    text.trim().to_owned()
}

pub(super) fn collect_t_text(el: &OoxmlElement, buf: &mut String) {
    for node in &el.children {
        match node {
            OoxmlNode::Text(t) if el.local_name.as_ref() == "t" => buf.push_str(t.value.as_ref()),
            OoxmlNode::Element(ce) => collect_t_text(ce, buf),
            OoxmlNode::Text(_) => {}
        }
    }
}

pub(crate) fn extract_element_plain_text(el: &OoxmlElement) -> String {
    let mut s = String::new();
    for node in &el.children {
        match node {
            OoxmlNode::Text(t) => s.push_str(t.value.as_ref()),
            OoxmlNode::Element(ce) => s.push_str(&extract_element_plain_text(ce)),
        }
    }
    s.trim().to_owned()
}

pub(super) fn parse_str_cache_points(container: &OoxmlElement) -> Vec<String> {
    let cache = find_child_local(container, "strRef")
        .and_then(|r| find_child_local(r, "strCache"))
        .or_else(|| find_child_local(container, "strLit"))
        .or_else(|| {
            find_child_local(container, "multiLvlStrRef")
                .and_then(|r| find_child_local(r, "multiLvlStrCache"))
                .and_then(|mc| find_child_local(mc, "lvl"))
        });
    let Some(cache_el) = cache else {
        return Vec::new();
    };
    let mut map: BTreeMap<usize, String> = BTreeMap::new();
    for node in &cache_el.children {
        let OoxmlNode::Element(pt) = node else {
            continue;
        };
        if pt.local_name.as_ref() != "pt" {
            continue;
        }
        let Some(idx) = c_attr(pt, "idx").and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        if idx >= MAX_CHART_POINTS {
            continue;
        }
        let val = find_child_local(pt, "v")
            .map(extract_element_plain_text)
            .unwrap_or_default();
        map.insert(idx, val);
    }
    let max_idx = map.keys().next_back().map_or(0, |&k| k + 1);
    let mut out = vec![String::new(); max_idx];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

pub(super) fn parse_num_cache_points(container: &OoxmlElement) -> Vec<f64> {
    let cache = find_child_local(container, "numRef")
        .and_then(|r| find_child_local(r, "numCache"))
        .or_else(|| find_child_local(container, "numLit"));
    let Some(cache_el) = cache else {
        return Vec::new();
    };
    let mut map: BTreeMap<usize, f64> = BTreeMap::new();
    for node in &cache_el.children {
        let OoxmlNode::Element(pt) = node else {
            continue;
        };
        if pt.local_name.as_ref() != "pt" {
            continue;
        }
        let Some(idx) = c_attr(pt, "idx").and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        if idx >= MAX_CHART_POINTS {
            continue;
        }
        let val = find_child_local(pt, "v")
            .map(extract_element_plain_text)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        map.insert(idx, val);
    }
    let max_idx = map.keys().next_back().map_or(0, |&k| k + 1);
    let mut out = vec![0.0_f64; max_idx];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

pub(super) fn shape_text_run_oriented(
    ctx: &ChartCtx<'_>,
    text: &str,
    rect: Rect,
    style: ChartTextStyle,
    orientation: VerticalRunOrientation,
) -> Option<PositionedRun> {
    let measurer = ctx.measurer?;
    let clean = text.trim();
    if clean.is_empty() {
        return None;
    }
    let shaped = shape_text_line(measurer, clean, f64::from(style.size_pt), style.bold)?;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    let mut pen_x = 0.0_f64;
    let width = shaped.width_pt;
    let (x_pt, baseline_y_pt) = match orientation {
        VerticalRunOrientation::RotatedCcw90 => (
            rect.center().x + f64::from(style.size_pt) * 0.34,
            rect.center().y + 0.5 * width,
        ),
        VerticalRunOrientation::RotatedCw90 => (
            rect.center().x - f64::from(style.size_pt) * 0.34,
            rect.center().y - 0.5 * width,
        ),
        _ => (
            match style.align {
                'l' => rect.x0,
                'r' => rect.x1 - width,
                _ => rect.center().x - 0.5 * width,
            },
            rect.center().y + f64::from(style.size_pt) * 0.34,
        ),
    };
    for g in &shaped.glyphs {
        let (gx, gy) = match orientation {
            VerticalRunOrientation::RotatedCcw90 => (
                (x_pt + g.y_offset_pt) as f32,
                (baseline_y_pt - (pen_x + g.x_offset_pt)) as f32,
            ),
            VerticalRunOrientation::RotatedCw90 => (
                (x_pt - g.y_offset_pt) as f32,
                (baseline_y_pt + (pen_x + g.x_offset_pt)) as f32,
            ),
            _ => (
                (x_pt + pen_x + g.x_offset_pt) as f32,
                (baseline_y_pt + g.y_offset_pt) as f32,
            ),
        };
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: gx,
            y_pt: gy,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    Some(PositionedRun {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.drawing_id,
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt,
        baseline_y_pt,
        width_pt: if glyphs.is_empty() { width } else { pen_x },
        ascent_pt: shaped.ascent_pt.max(0.7 * f64::from(style.size_pt)),
        descent_pt: shaped.descent_pt.max(0.18 * f64::from(style.size_pt)),
        font_key: shaped.font_key,
        font_size_pt: style.size_pt,
        synthesis: shaped.synthesis,
        color: style.color,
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
        extras: PositionedRunExtras::pack(None, Some(Arc::new(clean.to_owned())), None),
        vertical_orientation: orientation,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    })
}

pub(crate) fn push_text_shape(
    out: &mut Vec<DiagramShapeBox>,
    ctx: &ChartCtx<'_>,
    text: &str,
    rect: Rect,
    style: ChartTextStyle,
) {
    if let Some(run) =
        shape_text_run_oriented(ctx, text, rect, style, VerticalRunOrientation::Horizontal)
    {
        let mut bx = make_box(rect, None, None, None, None, 0.0, ShapeStrokeDash::Solid);
        bx.runs.push(run);
        push_shape(out, bx);
    }
}

pub(crate) fn axis_tick_clearance(is_cat_ticks: bool) -> f64 {
    if is_cat_ticks { 42.0 } else { 32.0 }
}

pub(crate) fn axis_margin_width(is_cat_ticks: bool, has_title: bool) -> f64 {
    axis_tick_clearance(is_cat_ticks) + if has_title { 16.0 } else { 0.0 }
}

pub(crate) fn push_axis_title_shape(
    out: &mut Vec<DiagramShapeBox>,
    ctx: &ChartCtx<'_>,
    ax_pos: char,
    is_cat_ticks: bool,
    title: &str,
    plot_rect: Rect,
) {
    let tick_clear = axis_tick_clearance(is_cat_ticks);
    let (trect, orientation) = match ax_pos {
        'b' => (
            Rect::new(
                plot_rect.x0,
                plot_rect.y1 + 14.0,
                plot_rect.x1,
                plot_rect.y1 + 27.0,
            ),
            VerticalRunOrientation::Horizontal,
        ),
        't' => (
            Rect::new(
                plot_rect.x0,
                plot_rect.y0 - 27.0,
                plot_rect.x1,
                plot_rect.y0 - 14.0,
            ),
            VerticalRunOrientation::Horizontal,
        ),
        'r' => (
            Rect::new(
                plot_rect.x1 + tick_clear + 1.0,
                plot_rect.y0,
                plot_rect.x1 + tick_clear + 15.0,
                plot_rect.y1,
            ),
            VerticalRunOrientation::RotatedCw90,
        ),
        _ => (
            Rect::new(
                plot_rect.x0 - tick_clear - 15.0,
                plot_rect.y0,
                plot_rect.x0 - tick_clear - 1.0,
                plot_rect.y1,
            ),
            VerticalRunOrientation::RotatedCcw90,
        ),
    };
    let style = ChartTextStyle {
        size_pt: 8.5,
        bold: true,
        color: RgbColor::new(89, 89, 89),
        align: 'c',
    };
    if let Some(run) = shape_text_run_oriented(ctx, title, trect, style, orientation) {
        let mut bx = make_box(trect, None, None, None, None, 0.0, ShapeStrokeDash::Solid);
        bx.runs.push(run);
        push_shape(out, bx);
    }
}

pub(super) fn parse_title_text_from_container(parent: &OoxmlElement) -> Option<String> {
    let title = find_child_local(parent, "title")?;
    let tx = find_child_local(title, "tx")?;
    let txt = if let Some(rich) = find_child_local(tx, "rich") {
        extract_rich_text(rich)
    } else {
        parse_str_cache_points(tx)
            .into_iter()
            .next()
            .unwrap_or_default()
    };
    (!txt.is_empty()).then_some(txt)
}

pub(super) fn parse_axis_element(
    el: &OoxmlElement,
    part_id: &PartId,
    theme: &ThemeCatalog,
) -> ParsedAxis {
    let kind = if el.local_name.as_ref() == "valAx" {
        AxisKind::Val
    } else {
        AxisKind::Cat
    };
    let ax_id = child_val(el, "axId")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let ax_pos = match child_val(el, "axPos") {
        Some("l") => 'l',
        Some("r") => 'r',
        Some("t") => 't',
        Some("b") => 'b',
        _ if kind == AxisKind::Val => 'l',
        _ => 'b',
    };

    let mut style = AxisStyle {
        deleted: parse_bool_child(el, "delete", false),
        title: parse_title_text_from_container(el),
        major_unit: child_val(el, "majorUnit")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0),
        minor_unit: child_val(el, "minorUnit")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0),
        ..AxisStyle::default()
    };
    if let Some(sc) = find_child_local(el, "scaling") {
        style.explicit_min = child_val(sc, "min")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        style.explicit_max = child_val(sc, "max")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        style.reversed = child_val(sc, "orientation") == Some("maxMin");
        style.log_base = child_val(sc, "logBase")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && (2.0..=1000.0).contains(v));
    }
    if let Some(sp) = find_child_local(el, "spPr") {
        let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
        style.line_color = sc;
        style.line_width_pt = sw;
        style.line_dash = sd;
    }
    if let Some(mg) = find_child_local(el, "majorGridlines") {
        style.has_gridlines = true;
        if let Some(sp) = find_child_local(mg, "spPr") {
            let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
            if let Some(c) = sc {
                style.grid_color = c;
            }
            if sw > 0.0 {
                style.grid_width_pt = sw;
            }
            style.grid_dash = sd;
        }
    }
    if let Some(mg) = find_child_local(el, "minorGridlines") {
        style.has_minor_gridlines = true;
        if let Some(sp) = find_child_local(mg, "spPr") {
            let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
            if let Some(c) = sc {
                style.minor_grid_color = c;
            }
            if sw > 0.0 {
                style.minor_grid_width_pt = sw;
            }
            style.minor_grid_dash = sd;
        }
    }
    ParsedAxis {
        ax_id,
        kind,
        ax_pos,
        style,
    }
}

pub(super) fn parse_data_label_spec(el: &OoxmlElement) -> DataLabelSpec {
    let deleted = parse_bool_child(el, "delete", false);
    let separator = find_child_local(el, "separator").map(extract_element_plain_text);
    DataLabelSpec {
        show_val: parse_bool_child(el, "showVal", false),
        show_percent: parse_bool_child(el, "showPercent", false),
        show_cat_name: parse_bool_child(el, "showCatName", false),
        show_ser_name: parse_bool_child(el, "showSerName", false),
        show_leader_lines: parse_bool_child(el, "showLeaderLines", false),
        deleted,
        pos: child_val(el, "dLblPos").map(str::to_owned),
        separator,
    }
}

pub(super) fn parse_error_bars(
    el: &OoxmlElement,
    part_id: &PartId,
    theme: &ThemeCatalog,
) -> ErrorBarsSpec {
    let err_dir_x = child_val(el, "errDir") == Some("x");
    let bar_type = child_val(el, "errBarType").unwrap_or("both");
    let show_plus = bar_type != "minus";
    let show_minus = bar_type != "plus";
    let val_type = match child_val(el, "errValType") {
        Some("percentage") => ErrorValType::Percentage,
        Some("stdDev") => ErrorValType::StdDev,
        Some("stdErr") => ErrorValType::StdErr,
        Some("cust") => ErrorValType::Custom,
        _ => ErrorValType::Fixed,
    };
    let no_end_cap = parse_bool_child(el, "noEndCap", false);
    let val = child_val(el, "val")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(1.0);
    let plus = find_child_local(el, "plus")
        .map(parse_num_cache_points)
        .unwrap_or_default();
    let minus = find_child_local(el, "minus")
        .map(parse_num_cache_points)
        .unwrap_or_default();
    let (stroke_color, stroke_width_pt, stroke_dash) =
        if let Some(sp) = find_child_local(el, "spPr") {
            let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
            (sc, sw, sd)
        } else {
            (None, 0.75, ShapeStrokeDash::Solid)
        };
    ErrorBarsSpec {
        err_dir_x,
        show_plus,
        show_minus,
        val_type,
        no_end_cap,
        val,
        plus,
        minus,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
    }
}

pub(super) fn parse_trendline(
    el: &OoxmlElement,
    part_id: &PartId,
    theme: &ThemeCatalog,
) -> TrendlineSpec {
    let kind = match child_val(el, "trendlineType") {
        Some("exp") => TrendKind::Exponential,
        Some("log") => TrendKind::Logarithmic,
        Some("poly") => {
            let ord = child_val(el, "order")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(2)
                .clamp(2, 6);
            TrendKind::Polynomial(ord)
        }
        Some("power") => TrendKind::Power,
        Some("movingAvg") => {
            let period = child_val(el, "period")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(2)
                .clamp(2, 64);
            TrendKind::MovingAvg(period)
        }
        _ => TrendKind::Linear,
    };
    let forward = child_val(el, "forward")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let backward = child_val(el, "backward")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let intercept = child_val(el, "intercept")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());
    let (stroke_color, stroke_width_pt, stroke_dash) =
        if let Some(sp) = find_child_local(el, "spPr") {
            let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
            (sc, sw, sd)
        } else {
            (None, 1.25, ShapeStrokeDash::Dash)
        };
    TrendlineSpec {
        kind,
        forward,
        backward,
        intercept,
        disp_r_sqr: parse_bool_child(el, "dispRSqr", false),
        disp_eq: parse_bool_child(el, "dispEq", false),
        stroke_color,
        stroke_width_pt,
        stroke_dash,
    }
}
