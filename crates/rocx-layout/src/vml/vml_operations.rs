use super::{
    Arc, BTreeMap, CropRectFraction, GradientStop, LineEndArrowSpec, OoxmlElement, OoxmlNode,
    OoxmlPackage, PartId, Rect, ResolvedVmlElements, RgbColor, ShapeAppearance, ShapeFill,
    ShapeStrokeDash, ShapeSubpath, TextOutlineCap, TextOutlineCompound, TextOutlineDash,
    TextOutlineJoin, VmlDashSpec, VmlFormulaEnv, VmlGeomBuild, VmlLeafSizeCtx, VmlPathParser,
    any_rel_attr, attr_str, build_vml_arc_geom, build_vml_curve_geom, build_vml_line_geom,
    build_vml_polyline_geom, build_vml_shape_geom, parse_css_length_pt, parse_vml_color,
    resolve_rel_target,
};

pub(super) fn attr_ci<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    attr_str(el, local).or_else(|| {
        el.attributes
            .iter()
            .find(|a| a.local_name.eq_ignore_ascii_case(local))
            .map(|a| a.value.as_ref())
    })
}

pub(super) fn is_vml_false(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("f" | "false" | "0")
    )
}

pub(super) fn is_vml_true(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("t" | "true" | "1" | "on")
    )
}

pub(super) fn is_header_footer_part(part_id: &PartId) -> bool {
    let s = part_id.as_str();
    s.contains("/header") || s.contains("/footer")
}

pub(super) fn find_primary_vml_element(pict: &OoxmlElement) -> Option<&OoxmlElement> {
    pict.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|el| is_vml_drawable_tag(el.local_name.as_ref()))
        .map(AsRef::as_ref)
}

pub(super) fn is_vml_drawable_tag(tag: &str) -> bool {
    matches!(
        tag,
        "shape" | "rect" | "roundrect" | "oval" | "line" | "polyline" | "arc" | "curve" | "group"
    )
}

pub(super) fn is_vml_watermark_shape(
    shape: &OoxmlElement,
    props: &BTreeMap<String, String>,
    part_id: &PartId,
    inherited: &ResolvedVmlElements<'_>,
) -> bool {
    if attr_str(shape, "id").is_some_and(|id| {
        let low = id.to_ascii_lowercase();
        low.contains("watermark") || low.contains("powerpluswatermark")
    }) {
        return true;
    }
    if !is_header_footer_part(part_id) {
        return false;
    }
    if inherited.textpath.is_some() {
        return true;
    }
    let is_abs_back = props
        .get("position")
        .is_some_and(|p| p.eq_ignore_ascii_case("absolute"))
        && props
            .get("z-index")
            .and_then(|z| z.trim().parse::<i64>().ok())
            .is_some_and(|z| z < 0);
    is_abs_back
        && crate::drawing::find_descendant_named(shape, "imagedata").is_some()
        && crate::drawing::find_descendant_named(shape, "textbox").is_none()
}

pub(crate) fn parse_vml_color_attr(raw: &str) -> Option<RgbColor> {
    let base = raw.split('[').next().unwrap_or(raw).trim();
    if base.is_empty() || base.eq_ignore_ascii_case("none") || base.eq_ignore_ascii_case("auto") {
        return None;
    }
    parse_vml_color(base)
}

pub(super) fn parse_vml_opacity_val(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(pct) = s.strip_suffix('%') {
        <f32 as lexical_parse_float::FromLexical>::from_lexical(pct.trim().as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else if let Some(fixed) = s.strip_suffix('f').or_else(|| s.strip_suffix('F')) {
        <f32 as lexical_parse_float::FromLexical>::from_lexical(fixed.trim().as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 65_536.0).clamp(0.0, 1.0))
    } else {
        <f32 as lexical_parse_float::FromLexical>::from_lexical(s.as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
    }
}

pub(super) fn parse_vml_frac(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if let Some(pct) = t.strip_suffix('%') {
        <f64 as lexical_parse_float::FromLexical>::from_lexical(pct.trim().as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v / 100.0)
    } else if let Some(fixed) = t.strip_suffix('f').or_else(|| t.strip_suffix('F')) {
        <f64 as lexical_parse_float::FromLexical>::from_lexical(fixed.trim().as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v / 65_536.0)
    } else {
        <f64 as lexical_parse_float::FromLexical>::from_lexical(t.as_bytes())
            .ok()
            .filter(|v| v.is_finite())
    }
}

pub(super) fn parse_vml_rotation_and_flip(props: &BTreeMap<String, String>) -> (f64, bool, bool) {
    let rot = props
        .get("rotation")
        .and_then(|v| {
            let trimmed = v.trim().trim_end_matches("deg").trim();
            <f64 as lexical_parse_float::FromLexical>::from_lexical(trimmed.as_bytes())
                .ok()
                .filter(|n| n.is_finite())
        })
        .map_or(0.0, |deg| ((deg % 360.0) + 360.0) % 360.0);
    let flip_raw = props
        .get("flip")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let flip_h = flip_raw.contains('x');
    let flip_v = flip_raw.contains('y');
    (rot, flip_h, flip_v)
}

pub(super) fn parse_coord_pair(raw: &str) -> Option<(f64, f64)> {
    let mut parts = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    let x: f64 = lexical_parse_float::FromLexical::from_lexical(parts.next()?.as_bytes()).ok()?;
    let y: f64 = lexical_parse_float::FromLexical::from_lexical(parts.next()?.as_bytes()).ok()?;
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

pub(super) fn parse_vml_coord_space(
    shape: &OoxmlElement,
    st: Option<&OoxmlElement>,
) -> Option<((f64, f64), (f64, f64))> {
    let origin = attr_ci(shape, "coordorigin")
        .or_else(|| st.and_then(|s| attr_ci(s, "coordorigin")))
        .and_then(parse_coord_pair)
        .unwrap_or((0.0, 0.0));
    let size = attr_ci(shape, "coordsize")
        .or_else(|| st.and_then(|s| attr_ci(s, "coordsize")))
        .and_then(parse_coord_pair)
        .unwrap_or((21_600.0, 21_600.0));
    if !size.0.is_finite() || !size.1.is_finite() || size.0.abs() < 1e-6 || size.1.abs() < 1e-6 {
        return None;
    }
    Some((origin, size))
}

pub(super) fn token_has_css_unit(tok: &str) -> bool {
    let low = tok.trim().to_ascii_lowercase();
    low.ends_with("pt")
        || low.ends_with("in")
        || low.ends_with("cm")
        || low.ends_with("mm")
        || low.ends_with("px")
}

pub(super) fn parse_len_in_unit_space(raw: &str, unit_to_pt: f64) -> Option<f64> {
    let t = raw.trim();
    if token_has_css_unit(t) {
        let pt = parse_css_length_pt(t)?;
        (unit_to_pt.abs() > 1e-9).then_some(pt / unit_to_pt)
    } else {
        <f64 as lexical_parse_float::FromLexical>::from_lexical(t.as_bytes())
            .ok()
            .filter(|v| v.is_finite())
    }
}

pub(super) fn parse_pair_in_space(
    raw: &str,
    ux_to_pt: f64,
    uy_to_pt: f64,
    in_group: bool,
) -> (f64, f64) {
    let mut parts = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    let parse_axis = |tok: Option<&str>, u: f64| -> f64 {
        let Some(t) = tok else {
            return 0.0;
        };
        if in_group {
            parse_len_in_unit_space(t, u).unwrap_or(0.0)
        } else {
            parse_css_length_pt(t).unwrap_or(0.0)
        }
    };
    let x = parse_axis(parts.next(), ux_to_pt);
    let y = parse_axis(parts.next(), uy_to_pt);
    (x, y)
}

pub(super) fn resolve_vml_fill(
    shape: &OoxmlElement,
    inh: &ResolvedVmlElements<'_>,
    default_filled: bool,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
) -> (Option<RgbColor>, f32, Option<Box<ShapeFill>>) {
    let explicit_off = is_vml_false(attr_ci(shape, "filled"))
        || is_vml_false(inh.fill_attr("on"))
        || (attr_ci(shape, "filled").is_none()
            && inh
                .shapetype
                .is_some_and(|s| is_vml_false(attr_ci(s, "filled"))));
    if explicit_off {
        return (None, 1.0, None);
    }

    let raw_color = inh
        .fill_attr("color")
        .or_else(|| inh.attr(shape, "fillcolor"));
    let fill_color = raw_color.and_then(parse_vml_color_attr).or_else(|| {
        if default_filled && raw_color.is_none() {
            Some(RgbColor::new(0xFF, 0xFF, 0xFF))
        } else {
            None
        }
    });
    let alpha1 = inh
        .fill_attr("opacity")
        .and_then(parse_vml_opacity_val)
        .unwrap_or(1.0);
    let alpha2 = inh
        .fill_attr("opacity2")
        .and_then(parse_vml_opacity_val)
        .unwrap_or(alpha1);

    let ftype = inh
        .fill_attr("type")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "solid".to_owned());

    if ftype == "solid" {
        return (fill_color, alpha1, None);
    }

    let c1 = fill_color.unwrap_or(RgbColor::new(0xFF, 0xFF, 0xFF));
    let c2 = inh
        .fill_attr("color2")
        .and_then(parse_vml_color_attr)
        .unwrap_or(RgbColor::new(0xFF, 0xFF, 0xFF));

    let rel_id = inh
        .fill
        .and_then(any_rel_attr)
        .or_else(|| inh.fallback_fill.and_then(any_rel_attr))
        .filter(|id| pkg.is_none_or(|p| resolve_rel_target(p, part_id, id).is_some()))
        .map(Arc::<str>::from);

    let shape_fill = match ftype.as_str() {
        "gradient" => {
            let vml_angle = inh
                .fill_attr("angle")
                .and_then(|s| {
                    <f64 as lexical_parse_float::FromLexical>::from_lexical(s.trim().as_bytes())
                        .ok()
                })
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let focus = inh
                .fill_attr("focus")
                .and_then(parse_vml_frac)
                .map_or(0.0, |v| v.clamp(-1.0, 1.0));
            let stops = build_vml_gradient_stops(inh, c1, c2, alpha1, alpha2, focus, false);
            Some(Box::new(ShapeFill::LinearGradient {
                angle_deg: vml_angle + 90.0,
                stops: Arc::from(stops),
            }))
        }
        "gradientradial" => {
            let focus = inh
                .fill_attr("focus")
                .and_then(parse_vml_frac)
                .map_or(0.0, |v| v.clamp(-1.0, 1.0));
            let (cx, cy) = inh
                .fill_attr("focusposition")
                .and_then(parse_vml_focus_pos)
                .unwrap_or((0.0, 0.0));
            let stops = build_vml_gradient_stops(inh, c1, c2, alpha1, alpha2, focus, true);
            Some(Box::new(ShapeFill::RadialGradient {
                center_x: cx,
                center_y: cy,
                stops: Arc::from(stops),
            }))
        }
        "pattern" => rel_id.map(|id| {
            Box::new(ShapeFill::VmlPatternImage {
                part_id: part_id.clone(),
                rel_id: id,
                fg_color: c1,
                fg_alpha: alpha1,
                bg_color: c2,
                bg_alpha: alpha2,
            })
        }),
        "tile" => rel_id.map(|id| {
            Box::new(ShapeFill::Blip {
                part_id: part_id.clone(),
                rel_id: id,
                stretch_fill_rect: None,
                crop: CropRectFraction::default(),
                opacity: alpha1,
                tile: true,
            })
        }),
        "frame" => rel_id.map(|id| {
            Box::new(ShapeFill::Blip {
                part_id: part_id.clone(),
                rel_id: id,
                stretch_fill_rect: None,
                crop: CropRectFraction::default(),
                opacity: alpha1,
                tile: false,
            })
        }),
        _ => None,
    };
    (fill_color, alpha1, shape_fill)
}

pub(super) fn parse_vml_focus_pos(raw: &str) -> Option<(f64, f64)> {
    let (a, b) = raw.trim().split_once(',')?;
    let x = parse_vml_frac(a)?.clamp(0.0, 1.0);
    let y = parse_vml_frac(b)?.clamp(0.0, 1.0);
    Some((x, y))
}

pub(super) fn build_vml_gradient_stops(
    inh: &ResolvedVmlElements<'_>,
    c1: RgbColor,
    c2: RgbColor,
    a1: f32,
    a2: f32,
    focus: f64,
    is_radial: bool,
) -> Vec<GradientStop> {
    if let Some(raw_colors) = inh.fill_attr("colors") {
        let mut stops = Vec::new();
        for entry in raw_colors.split(';').take(64) {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((pos_raw, col_raw)) = entry.split_once(char::is_whitespace) else {
                continue;
            };
            let Some(pos) = parse_vml_frac(pos_raw).map(|v| v.clamp(0.0, 1.0)) else {
                continue;
            };
            if let Some(color) = parse_vml_color_attr(col_raw) {
                let alpha = a1 + (a2 - a1) * (pos as f32);
                stops.push(GradientStop { pos, color, alpha });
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
    if !is_radial && (focus.abs() - 0.5).abs() < 0.05 {
        let (outer_c, outer_a, mid_c, mid_a) = if focus < 0.0 {
            (c2, a2, c1, a1)
        } else {
            (c1, a1, c2, a2)
        };
        return vec![
            GradientStop {
                pos: 0.0,
                color: outer_c,
                alpha: outer_a,
            },
            GradientStop {
                pos: 0.5,
                color: mid_c,
                alpha: mid_a,
            },
            GradientStop {
                pos: 1.0,
                color: outer_c,
                alpha: outer_a,
            },
        ];
    }
    if focus >= 0.99 {
        vec![
            GradientStop {
                pos: 0.0,
                color: c2,
                alpha: a2,
            },
            GradientStop {
                pos: 1.0,
                color: c1,
                alpha: a1,
            },
        ]
    } else {
        vec![
            GradientStop {
                pos: 0.0,
                color: c1,
                alpha: a1,
            },
            GradientStop {
                pos: 1.0,
                color: c2,
                alpha: a2,
            },
        ]
    }
}

pub(super) fn map_vml_dashstyle(raw: &str, stroke_width_pt: f64) -> VmlDashSpec {
    let low = raw.trim().to_ascii_lowercase();
    let (shape_dash, outline_dash) = match low.as_str() {
        "solid" | "" => (ShapeStrokeDash::Solid, None),
        "shortdash" => (ShapeStrokeDash::Dash, Some(TextOutlineDash::SysDash)),
        "shortdot" => (ShapeStrokeDash::Dot, Some(TextOutlineDash::SysDot)),
        "shortdashdot" => (ShapeStrokeDash::DashDot, Some(TextOutlineDash::SysDashDot)),
        "shortdashdotdot" => (
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::SysDashDotDot),
        ),
        "dot" => (ShapeStrokeDash::Dot, Some(TextOutlineDash::Dot)),
        "dash" => (ShapeStrokeDash::Dash, Some(TextOutlineDash::Dash)),
        "longdash" => (ShapeStrokeDash::Dash, Some(TextOutlineDash::LgDash)),
        "dashdot" => (ShapeStrokeDash::DashDot, Some(TextOutlineDash::DashDot)),
        "longdashdot" => (ShapeStrokeDash::DashDot, Some(TextOutlineDash::LgDashDot)),
        "longdashdotdot" => (
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::LgDashDotDot),
        ),
        _ => {
            let w = (stroke_width_pt as f32).max(0.5);
            let nums: Vec<f32> = low
                .split(|c: char| c.is_ascii_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .take(16)
                .filter_map(|s| {
                    <f32 as lexical_parse_float::FromLexical>::from_lexical(s.as_bytes()).ok()
                })
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| (v * w).clamp(0.25, 200.0))
                .collect();
            return if nums.len() >= 2 {
                VmlDashSpec {
                    shape_dash: ShapeStrokeDash::Dash,
                    outline_dash: None,
                    custom_dash: Some((nums, 0.0)),
                }
            } else {
                VmlDashSpec {
                    shape_dash: ShapeStrokeDash::Solid,
                    outline_dash: None,
                    custom_dash: None,
                }
            };
        }
    };
    VmlDashSpec {
        shape_dash,
        outline_dash,
        custom_dash: None,
    }
}

pub(super) fn map_vml_arrow_kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" | "" => None,
        "block" => Some("triangle"),
        "classic" => Some("stealth"),
        "diamond" => Some("diamond"),
        "oval" => Some("oval"),
        "open" => Some("open"),
        _ => None,
    }
}

pub(super) fn map_vml_arrow_mult(raw: Option<&str>, is_len: bool) -> f64 {
    let key = raw.map(|s| s.trim().to_ascii_lowercase());
    match (is_len, key.as_deref()) {
        (false, Some("narrow")) | (true, Some("short")) => 2.5,
        (false, Some("wide")) | (true, Some("long")) => 5.0,
        _ => 3.5,
    }
}

pub(super) fn parse_vml_arrows<'a>(
    inh: &'a ResolvedVmlElements<'a>,
) -> (Option<LineEndArrowSpec<'a>>, Option<LineEndArrowSpec<'a>>) {
    let head = inh
        .stroke_attr("startarrow")
        .and_then(map_vml_arrow_kind)
        .map(|kind| LineEndArrowSpec {
            kind,
            width_mult: map_vml_arrow_mult(inh.stroke_attr("startarrowwidth"), false),
            len_mult: map_vml_arrow_mult(inh.stroke_attr("startarrowlength"), true),
        });
    let tail = inh
        .stroke_attr("endarrow")
        .and_then(map_vml_arrow_kind)
        .map(|kind| LineEndArrowSpec {
            kind,
            width_mult: map_vml_arrow_mult(inh.stroke_attr("endarrowwidth"), false),
            len_mult: map_vml_arrow_mult(inh.stroke_attr("endarrowlength"), true),
        });
    (head, tail)
}

pub(super) fn resolve_vml_stroke<'a>(
    shape: &'a OoxmlElement,
    inh: &'a ResolvedVmlElements<'a>,
    default_stroked: bool,
) -> ShapeAppearance<'a> {
    let mut app = ShapeAppearance::default();
    let explicit_off = is_vml_false(attr_ci(shape, "stroked"))
        || is_vml_false(inh.stroke_attr("on"))
        || (attr_ci(shape, "stroked").is_none()
            && inh
                .shapetype
                .is_some_and(|s| is_vml_false(attr_ci(s, "stroked"))));
    if explicit_off {
        return app;
    }

    let raw_sc = inh
        .stroke_attr("color")
        .or_else(|| inh.attr(shape, "strokecolor"));
    let has_stroke_hint = raw_sc.is_some()
        || inh.attr(shape, "strokeweight").is_some()
        || inh.stroke_attr("weight").is_some()
        || inh.stroke_attr("dashstyle").is_some()
        || inh.stroke_attr("linestyle").is_some()
        || inh.stroke_attr("startarrow").is_some()
        || inh.stroke_attr("endarrow").is_some()
        || is_vml_true(attr_ci(shape, "stroked"))
        || is_vml_true(inh.stroke_attr("on"));

    let stroke_color = match raw_sc {
        Some(raw) => parse_vml_color_attr(raw),
        None if default_stroked || has_stroke_hint => Some(RgbColor::new(0, 0, 0)),
        None => None,
    };
    let Some(sc) = stroke_color else {
        return app;
    };

    let weight = inh
        .stroke_attr("weight")
        .or_else(|| inh.attr(shape, "strokeweight"))
        .and_then(parse_css_length_pt)
        .unwrap_or(0.75)
        .clamp(0.1, 24.0);
    let stroke_alpha = inh
        .stroke_attr("opacity")
        .and_then(parse_vml_opacity_val)
        .unwrap_or(1.0);
    let dash = inh.stroke_attr("dashstyle").map_or(
        VmlDashSpec {
            shape_dash: ShapeStrokeDash::Solid,
            outline_dash: None,
            custom_dash: None,
        },
        |d| map_vml_dashstyle(d, weight),
    );
    let stroke_compound = match inh
        .stroke_attr("linestyle")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("thinthin") => TextOutlineCompound::Double,
        Some("thickthin") => TextOutlineCompound::ThickThin,
        Some("thinthick") => TextOutlineCompound::ThinThick,
        Some("triple") => TextOutlineCompound::Triple,
        _ => TextOutlineCompound::Single,
    };
    let stroke_cap = match inh
        .stroke_attr("endcap")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("round") => TextOutlineCap::Round,
        Some("square") => TextOutlineCap::Square,
        _ => TextOutlineCap::Butt,
    };
    let miter_limit = inh
        .stroke_attr("miterlimit")
        .and_then(|s| {
            <f32 as lexical_parse_float::FromLexical>::from_lexical(s.trim().as_bytes()).ok()
        })
        .filter(|v| v.is_finite() && *v >= 1.0)
        .unwrap_or(8.0)
        .clamp(1.0, 20.0);
    let stroke_join = match inh
        .stroke_attr("joinstyle")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("round") => TextOutlineJoin::Round,
        Some("bevel") => TextOutlineJoin::Bevel,
        Some("miter") => TextOutlineJoin::Miter { limit: miter_limit },
        _ => TextOutlineJoin::default(),
    };

    app.stroke_color = Some(sc);
    app.stroke_alpha = stroke_alpha;
    app.stroke_width_pt = weight;
    app.stroke_dash = dash.shape_dash;
    app.stroke_prst_dash = dash.outline_dash;
    app.stroke_custom_dash = dash.custom_dash;
    app.stroke_cap = stroke_cap;
    app.stroke_join = stroke_join;
    app.stroke_compound = stroke_compound;
    app
}

pub(super) fn parse_vml_adj_list(shape: &OoxmlElement, st: Option<&OoxmlElement>) -> Vec<f64> {
    let mut adj = vec![0.0_f64; 10];
    let fill_from = |raw: &str, dst: &mut Vec<f64>| {
        for (i, part) in raw.split(',').take(10).enumerate() {
            let t = part.trim();
            if !t.is_empty()
                && let Ok(v) = <f64 as lexical_parse_float::FromLexical>::from_lexical(t.as_bytes())
                && v.is_finite()
            {
                dst[i] = v;
            }
        }
    };
    if let Some(st_adj) = st.and_then(|s| attr_ci(s, "adj")) {
        fill_from(st_adj, &mut adj);
    }
    if let Some(sh_adj) = attr_ci(shape, "adj") {
        fill_from(sh_adj, &mut adj);
    }
    adj
}

pub(super) fn parse_vml_path(
    path_str: &str,
    env: &VmlFormulaEnv,
    coord_origin: (f64, f64),
    coord_size: (f64, f64),
    rect: Rect,
) -> Vec<ShapeSubpath> {
    if coord_size.0.abs() < 1e-6
        || coord_size.1.abs() < 1e-6
        || !rect.width().is_finite()
        || !rect.height().is_finite()
    {
        return Vec::new();
    }
    VmlPathParser::new(path_str, env, coord_origin, coord_size, rect).run()
}

pub(super) fn build_vml_leaf_geometry(ctx: &VmlLeafSizeCtx<'_>) -> Option<VmlGeomBuild> {
    let tag = ctx.shape.local_name.as_ref();
    match tag {
        "line" => Some(build_vml_line_geom(ctx)),
        "curve" => Some(build_vml_curve_geom(ctx)),
        "polyline" => build_vml_polyline_geom(ctx),
        "arc" => Some(build_vml_arc_geom(ctx)),
        _ => build_vml_shape_geom(ctx),
    }
}

pub(super) fn read_style_size(
    props: &BTreeMap<String, String>,
    in_group: bool,
    ux_to_pt: f64,
    uy_to_pt: f64,
) -> (Option<f64>, Option<f64>) {
    let parse_dim = |key: &str, u: f64| -> Option<f64> {
        let raw = props.get(key)?;
        if in_group {
            parse_len_in_unit_space(raw, u).map(|v| (v * u).abs())
        } else {
            parse_css_length_pt(raw)
        }
    };
    (parse_dim("width", ux_to_pt), parse_dim("height", uy_to_pt))
}
