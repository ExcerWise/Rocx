use super::{
    Arc, BezPath, BlockBox, CardTextRunSpec, EffectRectAlign, FontFallbackSpec, FontKey,
    GlyphPositionSlot, GlyphSynthesis, KurboArc, LegacyTextEffects, LineBox, MAX_DRAWING_EXTENT_PT,
    MAX_VML_POINTS, OoxmlElement, ParagraphBox, Point, PositionedRun, PositionedRunExtras,
    PositionedRunKind, Rect, ResolvedVmlElements, RgbColor, Script, ShapeFill, ShapePathFillMode,
    ShapeSubpath, ShapingOptions, TextEffectsSpec, TextFillEffect, TextMeasurer, TextOutlineDash,
    TextOutlineEffect, TextOutlineFill, TextShadowEffect, TextWarpPreset, TextWarpSpec,
    TextpathRunParams, UnderlineStyle, VerticalAlign, VerticalLayoutMode, VerticalRunOrientation,
    VmlFormulaEnv, VmlGeomBuild, VmlLeafSizeCtx, VmlTextpathCtx, attr_ci,
    build_card_positioned_run, build_preset_bez_path_with_guides, is_vml_false,
    merge_subpath_elements, parse_css_length_pt, parse_css_props, parse_len_in_unit_space,
    parse_pair_in_space, parse_vml_adj_list, parse_vml_color_attr, parse_vml_coord_space,
    parse_vml_frac, parse_vml_path, read_style_size, token_has_css_unit,
};

pub(super) fn build_vml_line_geom(ctx: &VmlLeafSizeCtx<'_>) -> VmlGeomBuild {
    let (x1, y1) = attr_ci(ctx.shape, "from").map_or((0.0, 0.0), |r| {
        parse_pair_in_space(r, ctx.ux_to_pt, ctx.uy_to_pt, ctx.in_group)
    });
    let (x2, y2) = attr_ci(ctx.shape, "to").map_or((0.0, 0.0), |r| {
        parse_pair_in_space(r, ctx.ux_to_pt, ctx.uy_to_pt, ctx.in_group)
    });
    let (p1x, p1y, p2x, p2y) = if ctx.in_group {
        (
            x1 * ctx.ux_to_pt,
            y1 * ctx.uy_to_pt,
            x2 * ctx.ux_to_pt,
            y2 * ctx.uy_to_pt,
        )
    } else {
        (x1, y1, x2, y2)
    };
    let min_x = p1x.min(p2x);
    let min_y = p1y.min(p2y);
    let span_x = (p1x - p2x).abs();
    let span_y = (p1y - p2y).abs();
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(span_x).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(span_y).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let sx = if span_x > 1e-6 { w / span_x } else { 1.0 };
    let sy = if span_y > 1e-6 { h / span_y } else { 1.0 };
    let mut bp = BezPath::new();
    bp.move_to(((p1x - min_x) * sx, (p1y - min_y) * sy));
    bp.line_to(((p2x - min_x) * sx, (p2y - min_y) * sy));
    let sub = ShapeSubpath {
        path: bp.clone(),
        fill_mode: ShapePathFillMode::None,
        stroke: true,
    };
    VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: if ctx.in_group {
            min_x / ctx.ux_to_pt
        } else {
            min_x
        },
        default_top: if ctx.in_group {
            min_y / ctx.uy_to_pt
        } else {
            min_y
        },
        vector_path: Some(bp),
        subpaths: vec![sub],
    }
}

pub(super) fn build_vml_curve_geom(ctx: &VmlLeafSizeCtx<'_>) -> VmlGeomBuild {
    let parse = |attr: &str| {
        let (x, y) = attr_ci(ctx.shape, attr).map_or((0.0, 0.0), |r| {
            parse_pair_in_space(r, ctx.ux_to_pt, ctx.uy_to_pt, ctx.in_group)
        });
        if ctx.in_group {
            (x * ctx.ux_to_pt, y * ctx.uy_to_pt)
        } else {
            (x, y)
        }
    };
    let p0 = parse("from");
    let c1 = parse("control1");
    let c2 = parse("control2");
    let p3 = parse("to");
    let min_x = p0.0.min(c1.0).min(c2.0).min(p3.0);
    let max_x = p0.0.max(c1.0).max(c2.0).max(p3.0);
    let min_y = p0.1.min(c1.1).min(c2.1).min(p3.1);
    let max_y = p0.1.max(c1.1).max(c2.1).max(p3.1);
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(span_x).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(span_y).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let sx = if span_x > 1e-6 { w / span_x } else { 1.0 };
    let sy = if span_y > 1e-6 { h / span_y } else { 1.0 };
    let map = |pt: (f64, f64)| Point::new((pt.0 - min_x) * sx, (pt.1 - min_y) * sy);
    let mut bp = BezPath::new();
    bp.move_to(map(p0));
    bp.curve_to(map(c1), map(c2), map(p3));
    let sub = ShapeSubpath {
        path: bp.clone(),
        fill_mode: ShapePathFillMode::Norm,
        stroke: true,
    };
    VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: if ctx.in_group {
            min_x / ctx.ux_to_pt
        } else {
            min_x
        },
        default_top: if ctx.in_group {
            min_y / ctx.uy_to_pt
        } else {
            min_y
        },
        vector_path: Some(bp),
        subpaths: vec![sub],
    }
}

pub(super) fn build_vml_polyline_geom(ctx: &VmlLeafSizeCtx<'_>) -> Option<VmlGeomBuild> {
    let raw = attr_ci(ctx.shape, "points")?;
    let tokens: Vec<&str> = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .take(MAX_VML_POINTS)
        .collect();
    if tokens.len() < 4 {
        return None;
    }
    let has_units = tokens.iter().any(|t| token_has_css_unit(t));
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);

    let use_coord_space = !has_units && !ctx.in_group && sw.is_some() && sh.is_some();
    let pts: Vec<(f64, f64)> = if use_coord_space {
        let (origin, size) = parse_vml_coord_space(ctx.shape, ctx.inh.shapetype)?;
        let w = sw.unwrap_or(ctx.def_w).clamp(1.0, MAX_DRAWING_EXTENT_PT);
        let h = sh.unwrap_or(ctx.def_h).clamp(1.0, MAX_DRAWING_EXTENT_PT);
        let mut bp = BezPath::new();
        for (idx, &[tx, ty]) in tokens.as_chunks::<2>().0.iter().enumerate() {
            let vx: f64 = lexical_parse_float::FromLexical::from_lexical(tx.as_bytes()).ok()?;
            let vy: f64 = lexical_parse_float::FromLexical::from_lexical(ty.as_bytes()).ok()?;
            if !vx.is_finite() || !vy.is_finite() {
                return None;
            }
            let pt = Point::new(
                ((vx - origin.0) / size.0) * w,
                ((vy - origin.1) / size.1) * h,
            );
            if idx == 0 {
                bp.move_to(pt);
            } else {
                bp.line_to(pt);
            }
        }
        let sub = ShapeSubpath {
            path: bp.clone(),
            fill_mode: ShapePathFillMode::Norm,
            stroke: true,
        };
        return Some(VmlGeomBuild {
            rect: Rect::new(0.0, 0.0, w, h),
            default_left: 0.0,
            default_top: 0.0,
            vector_path: Some(bp),
            subpaths: vec![sub],
        });
    } else {
        tokens
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|&[tx, ty]| {
                let (x, y) = if ctx.in_group {
                    (
                        parse_len_in_unit_space(tx, ctx.ux_to_pt)? * ctx.ux_to_pt,
                        parse_len_in_unit_space(ty, ctx.uy_to_pt)? * ctx.uy_to_pt,
                    )
                } else {
                    (parse_css_length_pt(tx)?, parse_css_length_pt(ty)?)
                };
                Some((x, y))
            })
            .collect()
    };
    if pts.len() < 2 {
        return None;
    }
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(x, y) in &pts {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let w = sw.unwrap_or(span_x).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(span_y).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let sx = if span_x > 1e-6 { w / span_x } else { 1.0 };
    let sy = if span_y > 1e-6 { h / span_y } else { 1.0 };
    let mut bp = BezPath::new();
    for (idx, &(x, y)) in pts.iter().enumerate() {
        let p = Point::new((x - min_x) * sx, (y - min_y) * sy);
        if idx == 0 {
            bp.move_to(p);
        } else {
            bp.line_to(p);
        }
    }
    let sub = ShapeSubpath {
        path: bp.clone(),
        fill_mode: ShapePathFillMode::Norm,
        stroke: true,
    };
    Some(VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: if ctx.in_group {
            min_x / ctx.ux_to_pt
        } else {
            min_x
        },
        default_top: if ctx.in_group {
            min_y / ctx.uy_to_pt
        } else {
            min_y
        },
        vector_path: Some(bp),
        subpaths: vec![sub],
    })
}

pub(super) fn build_vml_arc_geom(ctx: &VmlLeafSizeCtx<'_>) -> VmlGeomBuild {
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(ctx.def_w).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(ctx.def_h).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let start_deg = attr_ci(ctx.shape, "startangle")
        .and_then(|s| {
            <f64 as lexical_parse_float::FromLexical>::from_lexical(s.trim().as_bytes()).ok()
        })
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let end_deg = attr_ci(ctx.shape, "endangle")
        .and_then(|s| {
            <f64 as lexical_parse_float::FromLexical>::from_lexical(s.trim().as_bytes()).ok()
        })
        .filter(|v| v.is_finite())
        .unwrap_or(90.0);

    let cx = w * 0.5;
    let cy = h * 0.5;
    let start_rad = (start_deg - 90.0).to_radians();
    let sweep_rad = (end_deg - start_deg).clamp(-360.0, 360.0).to_radians();
    let mut arc_path = BezPath::new();
    let p0 = Point::new(cx + cx * start_rad.cos(), cy + cy * start_rad.sin());
    arc_path.move_to(p0);
    if sweep_rad.abs() > 1e-6 {
        let arc = KurboArc::new(Point::new(cx, cy), (cx, cy), start_rad, sweep_rad, 0.0);
        arc.to_cubic_beziers(0.1, |p1, p2, p3| arc_path.curve_to(p1, p2, p3));
    }
    let mut wedge_path = arc_path.clone();
    wedge_path.line_to(Point::new(cx, cy));
    wedge_path.close_path();

    let subpaths = vec![
        ShapeSubpath {
            path: wedge_path,
            fill_mode: ShapePathFillMode::Norm,
            stroke: false,
        },
        ShapeSubpath {
            path: arc_path.clone(),
            fill_mode: ShapePathFillMode::None,
            stroke: true,
        },
    ];
    VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: 0.0,
        default_top: 0.0,
        vector_path: Some(arc_path),
        subpaths,
    }
}

pub(super) fn build_vml_shape_geom(ctx: &VmlLeafSizeCtx<'_>) -> Option<VmlGeomBuild> {
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(ctx.def_w).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(ctx.def_h).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let rect = Rect::new(0.0, 0.0, w, h);
    let tag = ctx.shape.local_name.as_ref();

    if tag == "shape"
        && let Some(path_str) = ctx.inh.path_string(ctx.shape)
    {
        let (origin, size) = parse_vml_coord_space(ctx.shape, ctx.inh.shapetype)?;
        let adj = parse_vml_adj_list(ctx.shape, ctx.inh.shapetype);
        let env = VmlFormulaEnv::build(
            adj,
            ctx.inh.formulas,
            size,
            origin,
            w,
            h,
            ctx.stroke_weight_pt,
        );
        let subpaths = parse_vml_path(path_str, &env, origin, size, rect);
        if subpaths.is_empty() {
            return Some(VmlGeomBuild {
                rect,
                default_left: 0.0,
                default_top: 0.0,
                vector_path: None,
                subpaths: Vec::new(),
            });
        }
        let merged = merge_subpath_elements(&subpaths);
        return Some(VmlGeomBuild {
            rect,
            default_left: 0.0,
            default_top: 0.0,
            vector_path: merged,
            subpaths,
        });
    }

    let vp = match tag {
        "oval" => build_preset_bez_path_with_guides("ellipse", rect, &[]),
        "roundrect" => {
            let arcsize = attr_ci(ctx.shape, "arcsize")
                .and_then(parse_vml_frac)
                .map_or(0.2, |v| v.clamp(0.0, 1.0));
            let adjs = [("adj".to_owned(), arcsize * 0.5)];
            build_preset_bez_path_with_guides("roundRect", rect, &adjs)
        }
        _ => build_preset_bez_path_with_guides("rect", rect, &[]),
    };
    Some(VmlGeomBuild {
        rect,
        default_left: 0.0,
        default_top: 0.0,
        vector_path: vp,
        subpaths: Vec::new(),
    })
}

pub(super) fn map_vml_spt_to_warp(spt: u32) -> Option<TextWarpPreset> {
    Some(match spt {
        136 => TextWarpPreset::Plain,
        137 => TextWarpPreset::Stop,
        138 => TextWarpPreset::Triangle,
        139 => TextWarpPreset::TriangleInverted,
        140 => TextWarpPreset::Chevron,
        141 => TextWarpPreset::ChevronInverted,
        142 | 143 | 150 => TextWarpPreset::CirclePour,
        144 => TextWarpPreset::ArchUp,
        145 => TextWarpPreset::ArchDown,
        146 => TextWarpPreset::Circle,
        147 => TextWarpPreset::Button,
        148 => TextWarpPreset::ArchUpPour,
        149 => TextWarpPreset::ArchDownPour,
        151 => TextWarpPreset::ButtonPour,
        152 => TextWarpPreset::CurveUp,
        153 => TextWarpPreset::CurveDown,
        154 => TextWarpPreset::CascadeUp,
        155 => TextWarpPreset::CascadeDown,
        156 => TextWarpPreset::Wave1,
        157 => TextWarpPreset::Wave2,
        158 => TextWarpPreset::DoubleWave1,
        159 => TextWarpPreset::Wave4,
        160 => TextWarpPreset::Inflate,
        161 => TextWarpPreset::Deflate,
        162 => TextWarpPreset::InflateBottom,
        163 => TextWarpPreset::DeflateBottom,
        164 => TextWarpPreset::InflateTop,
        165 => TextWarpPreset::DeflateTop,
        166 | 167 => TextWarpPreset::Inflate,
        168 => TextWarpPreset::FadeRight,
        169 => TextWarpPreset::FadeLeft,
        170 => TextWarpPreset::FadeUp,
        171 => TextWarpPreset::FadeDown,
        172 => TextWarpPreset::SlantUp,
        173 => TextWarpPreset::SlantDown,
        174 => TextWarpPreset::CanUp,
        175 => TextWarpPreset::CanDown,
        _ => return None,
    })
}

pub(super) fn resolve_vml_wordart_warp(
    shape: &OoxmlElement,
    inh: &ResolvedVmlElements<'_>,
) -> Option<TextWarpSpec> {
    let parse_spt = |raw: &str| -> Option<u32> {
        let trimmed = raw.trim().trim_start_matches('#');
        if let Ok(n) = trimmed.parse::<u32>() {
            return Some(n);
        }
        if let Some((_, tail)) = trimmed.rsplit_once("_t") {
            return tail.parse::<u32>().ok();
        }
        None
    };
    let spt = attr_ci(shape, "spt")
        .and_then(parse_spt)
        .or_else(|| {
            inh.shapetype
                .and_then(|s| attr_ci(s, "spt"))
                .and_then(parse_spt)
        })
        .or_else(|| attr_ci(shape, "type").and_then(parse_spt))
        .or_else(|| {
            inh.shapetype
                .and_then(|s| attr_ci(s, "id"))
                .and_then(parse_spt)
        });
    let preset = spt.and_then(map_vml_spt_to_warp).or_else(|| {
        let p = inh.path_string(shape)?.to_ascii_lowercase();
        if p.contains("al") || p.contains("ae") || p.contains("ar") || p.contains("wa") {
            Some(TextWarpPreset::ArchUp)
        } else if p.contains('c') || p.contains('v') {
            Some(TextWarpPreset::Wave1)
        } else {
            None
        }
    })?;
    if preset.is_identity() {
        return None;
    }
    Some(TextWarpSpec {
        preset,
        adj1: None,
        adj2: None,
    })
}

pub(super) fn build_vml_textpath_blocks(
    shape: &OoxmlElement,
    inh: &ResolvedVmlElements<'_>,
    tctx: VmlTextpathCtx<'_>,
) -> (Arc<[BlockBox]>, Option<Arc<TextWarpSpec>>) {
    let part_id = tctx.part_id;
    let width_pt = tctx.width_pt;
    let height_pt = tctx.height_pt;
    let fill = tctx.fill;
    let stroke = tctx.stroke;
    let measurer = tctx.measurer;
    let Some(raw_text) = inh.textpath_attr("string") else {
        return (Arc::from([]), None);
    };
    let text = raw_text.replace('\r', "");
    if text.trim().is_empty() {
        return (Arc::from([]), None);
    }
    let tp_props = inh
        .textpath_attr("style")
        .map(parse_css_props)
        .unwrap_or_default();
    let font_family = tp_props
        .get("font-family")
        .and_then(|s| {
            s.split(',')
                .next()
                .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\'').trim())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or("Calibri")
        .to_owned();
    let bold = tp_props.get("font-weight").is_some_and(|w| {
        let low = w.trim().to_ascii_lowercase();
        low == "bold" || low == "bolder" || low.parse::<u32>().is_ok_and(|n| n >= 600)
    });
    let italic = tp_props.get("font-style").is_some_and(|s| {
        let low = s.trim().to_ascii_lowercase();
        low == "italic" || low == "oblique"
    });
    let explicit_sz = tp_props
        .get("font-size")
        .and_then(|s| parse_css_length_pt(s))
        .filter(|&sz| sz > 2.0 && sz.is_finite());

    let lines: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    let line_count = lines.len().max(1) as f64;
    let font_size_pt = match explicit_sz {
        Some(sz) => sz.clamp(4.0, 500.0) as f32,
        None => fit_textpath_font_size(
            measurer,
            &lines,
            &font_family,
            bold,
            italic,
            width_pt,
            height_pt / line_count,
        ),
    };

    let text_color = fill.0.unwrap_or(RgbColor::new(0, 0, 0));
    let mut effects = TextEffectsSpec::default();
    let mut has_fx = false;
    match fill.2.as_deref() {
        Some(ShapeFill::LinearGradient { angle_deg, stops }) => {
            effects.text_fill = Some(TextFillEffect::LinearGradient {
                angle_deg: *angle_deg,
                stops: Arc::clone(stops),
            });
            has_fx = true;
        }
        Some(ShapeFill::RadialGradient {
            center_x,
            center_y,
            stops,
        }) => {
            effects.text_fill = Some(TextFillEffect::RadialGradient {
                center_x: *center_x,
                center_y: *center_y,
                stops: Arc::clone(stops),
            });
            has_fx = true;
        }
        _ if fill.0.is_none() => {
            effects.text_fill = Some(TextFillEffect::NoFill);
            has_fx = true;
        }
        _ if fill.1 < 0.999 => {
            effects.text_fill = Some(TextFillEffect::Solid {
                color: text_color,
                alpha: fill.1,
            });
            has_fx = true;
        }
        _ => {}
    }
    if let Some(sc) = stroke.stroke_color
        && stroke.stroke_width_pt > 0.0
    {
        effects.text_outline = Some(TextOutlineEffect {
            width_pt: stroke.stroke_width_pt as f32,
            cap: stroke.stroke_cap,
            join: stroke.stroke_join,
            compound: stroke.stroke_compound,
            dash: stroke.stroke_prst_dash.unwrap_or(TextOutlineDash::Solid),
            fill: TextOutlineFill::Solid {
                color: sc,
                alpha: stroke.stroke_alpha,
            },
        });
        has_fx = true;
    }
    if let Some(sh_el) = inh.shadow
        && !is_vml_false(attr_ci(sh_el, "on"))
        && let Some(sh_col) = attr_ci(sh_el, "color").and_then(parse_vml_color_attr)
    {
        let (dx, dy) = attr_ci(sh_el, "offset")
            .and_then(|o| o.split_once(','))
            .map_or((2.0, 2.0), |(a, b)| {
                (
                    parse_css_length_pt(a).unwrap_or(2.0),
                    parse_css_length_pt(b).unwrap_or(2.0),
                )
            });
        effects.shadow = Some(TextShadowEffect {
            blur_radius_pt: 1.5,
            dist_pt: dx.hypot(dy).clamp(0.0, 32.0) as f32,
            dir_deg: dy.atan2(dx).to_degrees() as f32,
            sx: 1.0,
            sy: 1.0,
            kx_deg: 0.0,
            ky_deg: 0.0,
            align: EffectRectAlign::Center,
            color: sh_col,
            alpha: 0.6,
        });
        has_fx = true;
    }

    let line_h = f64::from(font_size_pt) * 1.15;
    let total_h = line_h * line_count;
    let y_start = ((height_pt - total_h) * 0.5).max(0.0);
    let mut line_boxes = Vec::with_capacity(lines.len());
    for (idx, line_str) in lines.iter().enumerate() {
        let y0 = y_start + (idx as f64) * line_h;
        let baseline_y = y0 + f64::from(font_size_pt) * 0.82;
        let run = build_textpath_run(
            TextpathRunParams {
                part_id,
                node_id: shape.id,
                text: line_str,
                font_family: &font_family,
                font_size_pt,
                bold,
                italic,
                box_width_pt: width_pt,
                baseline_y_pt: baseline_y,
                color: text_color,
                effects: has_fx.then(|| Arc::new(effects.clone())),
            },
            measurer,
        );
        let ascent_pt = run.ascent_pt;
        let descent_pt = run.descent_pt;
        line_boxes.push(LineBox {
            line_index: idx,
            rect: Rect::new(0.0, y0, width_pt, y0 + line_h),
            baseline_y_pt: baseline_y,
            ascent_pt,
            descent_pt,
            is_rtl: false,
            is_last_line_of_paragraph: idx + 1 == lines.len(),
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 0,
            runs: Arc::from(vec![run]),
            spacers: Arc::from([]),
            list_bullet_image: None,
            tab_leaders: Arc::from([]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode: VerticalLayoutMode::Horizontal,
        });
    }
    let para = BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: part_id.clone(),
        paragraph_id: shape.id,
        style_id: None,
        rect: Rect::new(0.0, 0.0, width_pt, height_pt),
        content_rect: Rect::new(0.0, 0.0, width_pt, height_pt),
        utf16_len: u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX),
        is_rtl: false,
        empty_line_height_pt: line_h,
        empty_baseline_y_pt: y_start + f64::from(font_size_pt) * 0.82,
        empty_caret_x_pt: 0.0,
        lines: Arc::from(line_boxes),
        borders: Arc::from([]),
        shadings: Arc::from([]),
        proof_spans: Arc::from([]),
        proof_squiggles: Arc::from([]),
        space_before_collapsed_pt: 0.0,
        space_after_collapsed_pt: 0.0,
        contextual_spacing_applied: false,
        keep_next: false,
        keep_lines: false,
        page_break_before: false,
        redacted: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        sdt_controls: Arc::from([]),
    }));
    let warp = resolve_vml_wordart_warp(shape, inh).map(Arc::new);
    (Arc::from(vec![para]), warp)
}

pub(super) fn shape_textpath_str(
    measurer: &dyn TextMeasurer,
    text: &str,
    font_family: &str,
    font_size_pt: f64,
    bold: bool,
    italic: bool,
) -> Option<rocx_fonts::ShapedRun> {
    let spec = FontFallbackSpec {
        ascii: Some(font_family),
        h_ansi: Some(font_family),
        east_asia: None,
        cs: Some(font_family),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt,
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold,
        italic,
        small_caps: false,
        ..ShapingOptions::default()
    };
    measurer
        .shape_text(text, &spec, false, Script::Common, &opts)
        .ok()
}

pub(super) fn fit_textpath_font_size(
    measurer: Option<&dyn TextMeasurer>,
    lines: &[&str],
    font_family: &str,
    bold: bool,
    italic: bool,
    width_pt: f64,
    line_box_h: f64,
) -> f32 {
    let trial = (line_box_h * 0.78).clamp(8.0, 144.0);
    let max_w = (width_pt * 0.94).max(8.0);
    if let Some(m) = measurer {
        let mut widest = 0.0_f64;
        for line in lines {
            if let Some(shaped) = shape_textpath_str(m, line, font_family, trial, bold, italic) {
                widest = widest.max(shaped.width_pt);
            }
        }
        if widest > 1.0 {
            let scaled = (trial * (max_w / widest)).min(line_box_h * 0.88);
            return scaled.clamp(6.0, 300.0) as f32;
        }
    }
    let chars = lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    ((line_box_h * 0.72).min(max_w / (chars * 0.55))).clamp(8.0, line_box_h.max(8.0)) as f32
}

pub(super) fn build_textpath_run(
    p: TextpathRunParams<'_>,
    measurer: Option<&dyn TextMeasurer>,
) -> PositionedRun {
    if let Some(m) = measurer
        && let Some(shaped) = shape_textpath_str(
            m,
            p.text,
            p.font_family,
            f64::from(p.font_size_pt),
            p.bold,
            p.italic,
        )
    {
        let x_pt = ((p.box_width_pt - shaped.width_pt) * 0.5).max(0.0);
        let mut run = build_card_positioned_run(
            &CardTextRunSpec {
                part_id: p.part_id,
                node_id: p.node_id,
                text: p.text,
                x_pt,
                baseline_y_pt: p.baseline_y_pt,
                font_size_pt: p.font_size_pt,
                bold: p.bold,
                color: p.color,
            },
            &shaped,
        );
        if p.effects.is_some() {
            run.extras = PositionedRunExtras::pack(
                None,
                (!p.text.is_empty()).then(|| Arc::new(p.text.to_owned())),
                p.effects,
            );
        }
        return run;
    }
    let est_w =
        (p.text.chars().count() as f64 * f64::from(p.font_size_pt) * 0.55).min(p.box_width_pt);
    let x_pt = ((p.box_width_pt - est_w) * 0.5).max(0.0);
    PositionedRun {
        part_id: p.part_id.clone(),
        paragraph_id: p.node_id,
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt,
        baseline_y_pt: p.baseline_y_pt,
        width_pt: est_w,
        ascent_pt: f64::from(p.font_size_pt) * 0.78,
        descent_pt: f64::from(p.font_size_pt) * 0.22,
        font_key: FontKey(0),
        font_size_pt: p.font_size_pt,
        synthesis: GlyphSynthesis::default(),
        color: p.color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::<[GlyphPositionSlot]>::from([]),
        extras: PositionedRunExtras::pack(
            None,
            (!p.text.is_empty()).then(|| Arc::new(p.text.to_owned())),
            p.effects,
        ),
        vertical_orientation: VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    }
}
