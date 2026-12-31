use super::{
    Angle60k, Arc, BevelPreset3d, CameraPreset3d, EMU_PER_PT, EffectHashSink, EffectRectAlign,
    GradientStop, LightRig3d, MAX_EFFECT_3D_PT, MAX_EFFECT_CONTOUR_PT, MAX_EFFECT_DIST_PT,
    MAX_EFFECT_OUTLINE_PT, MAX_EFFECT_RADIUS_PT, MAX_GRADIENT_STOPS, MAX_WARP_ADJ_MAGNITUDE,
    MaterialPreset3d, OoxmlElement, OoxmlNode, ParsedGradient, Percentage1000, RgbColor,
    ShapeEffectsSpec, TextBevelSpec, TextEffectsSpec, TextFillEffect, TextGlowEffect,
    TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineEffect, TextOutlineFill,
    TextOutlineJoin, TextProps3dEffect, TextReflectionEffect, TextScene3dEffect, TextShadowEffect,
    TextWarpPreset, TextWarpSpec, ThemeCatalog, ThemeFmtEffectStyle, XmlNamespace,
    parse_color_element, parse_color_entry,
};

/// Converts a theme `<a:effectStyle>` into a [`ShapeEffectsSpec`] substituting `phClr`.
pub(crate) fn shape_effects_from_fmt_style(
    style: &ThemeFmtEffectStyle,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> ShapeEffectsSpec {
    let outer_shadow = style.outer_shadow.as_ref().and_then(|sh| {
        let (color, alpha) = sh.color.resolve(theme, ph_color)?;
        Some(TextShadowEffect {
            blur_radius_pt: emu_to_f32(sh.blur_rad_emu).clamp(0.0, MAX_EFFECT_RADIUS_PT),
            dist_pt: emu_to_f32(sh.dist_emu).clamp(0.0, MAX_EFFECT_DIST_PT),
            dir_deg: Angle60k(sh.dir_60k).to_degrees() as f32,
            sx: (Percentage1000(sh.sx_100k).to_fraction() as f32).clamp(-4.0, 4.0),
            sy: (Percentage1000(sh.sy_100k).to_fraction() as f32).clamp(-4.0, 4.0),
            kx_deg: (Angle60k(sh.kx_60k).to_degrees() as f32).clamp(-75.0, 75.0),
            ky_deg: (Angle60k(sh.ky_60k).to_degrees() as f32).clamp(-75.0, 75.0),
            align: EffectRectAlign::from_ooxml(&sh.align).unwrap_or(EffectRectAlign::Bottom),
            color,
            alpha,
        })
    });
    let glow = style.glow.as_ref().and_then(|(rad, entry)| {
        let (color, alpha) = entry.resolve(theme, ph_color)?;
        Some(TextGlowEffect {
            radius_pt: emu_to_f32(*rad).clamp(0.0, MAX_EFFECT_RADIUS_PT),
            color,
            alpha,
        })
    });
    ShapeEffectsSpec {
        outer_shadow,
        inner_shadow: None,
        glow,
        reflection: None,
        soft_edge_pt: emu_to_f32(style.soft_edge_emu).clamp(0.0, MAX_EFFECT_RADIUS_PT),
        blur_pt: emu_to_f32(style.blur_emu).clamp(0.0, MAX_EFFECT_RADIUS_PT),
        blur_grow: true,
        scene_3d: None,
        props_3d: None,
    }
}

/// Parses DrawingML `<a:effectLst>`, `<a:scene3d>`, and `<a:sp3d>` on `<spPr>`/`<grpSpPr>`,
/// layering onto an optional theme `<a:effectRef>` base.
pub(crate) fn parse_dml_sp_effects(
    sp_pr: &OoxmlElement,
    base: Option<ShapeEffectsSpec>,
    theme: &ThemeCatalog,
) -> Option<ShapeEffectsSpec> {
    let mut spec = base.unwrap_or_default();
    if let Some(eff_lst) = find_local_child(sp_pr, "effectLst") {
        if let Some(el) = find_local_child(eff_lst, "outerShdw")
            && let Some(sh) = parse_w14_shadow(el, theme)
        {
            spec.outer_shadow = Some(sh);
        }
        if let Some(el) = find_local_child(eff_lst, "innerShdw")
            && let Some(sh) = parse_w14_shadow(el, theme)
        {
            spec.inner_shadow = Some(sh);
        }
        if let Some(el) = find_local_child(eff_lst, "glow")
            && let Some(gl) = parse_w14_glow(el, theme)
        {
            spec.glow = Some(gl);
        }
        if let Some(el) = find_local_child(eff_lst, "reflection") {
            spec.reflection = Some(parse_w14_reflection(el));
        }
        if let Some(el) = find_local_child(eff_lst, "softEdge") {
            spec.soft_edge_pt = attr_w14_i64(el, "rad")
                .map_or(0.0, emu_to_f32)
                .clamp(0.0, MAX_EFFECT_RADIUS_PT);
        }
        if let Some(el) = find_local_child(eff_lst, "blur") {
            spec.blur_pt = attr_w14_i64(el, "rad")
                .map_or(0.0, emu_to_f32)
                .clamp(0.0, MAX_EFFECT_RADIUS_PT);
            spec.blur_grow = attr_w14_str(el, "grow").is_none_or(|v| v != "0" && v != "false");
        }
    }
    if let Some(sc) = find_local_child(sp_pr, "scene3d") {
        spec.scene_3d = Some(parse_w14_scene3d(sc));
    }
    if let Some(sp3d) = find_local_child(sp_pr, "sp3d") {
        spec.props_3d = Some(parse_w14_props3d(sp3d, theme));
    }
    (!spec.is_empty()).then_some(spec)
}

/// Parses `<a:prstTxWarp prst="...">` inside `<a:bodyPr>` or `<wps:bodyPr>`.
#[must_use]
pub fn parse_prst_tx_warp(body_pr: &OoxmlElement) -> Option<TextWarpSpec> {
    let warp = find_local_child(body_pr, "prstTxWarp")?;
    let prst_raw = attr_local_str(warp, "prst")?;
    let preset = TextWarpPreset::from_ooxml_str(prst_raw)?;
    if preset.is_identity() {
        return None;
    }
    let mut adj1 = None;
    let mut adj2 = None;
    if let Some(av_lst) = find_local_child(warp, "avLst") {
        for child in &av_lst.children {
            let Some(gd) = child.as_element() else {
                continue;
            };
            if gd.local_name.as_ref() != "gd" {
                continue;
            }
            let Some(name) = attr_local_str(gd, "name") else {
                continue;
            };
            let Some(fmla) = attr_local_str(gd, "fmla") else {
                continue;
            };
            let Some(raw) = fmla.trim().strip_prefix("val ") else {
                continue;
            };
            let Ok(val): Result<f64, _> =
                lexical_parse_float::FromLexical::from_lexical(raw.trim().as_bytes())
            else {
                continue;
            };
            if !val.is_finite() {
                continue;
            }
            let clamped = val.clamp(-MAX_WARP_ADJ_MAGNITUDE, MAX_WARP_ADJ_MAGNITUDE);
            match name.trim() {
                "adj" | "adj1" => adj1 = Some(clamped),
                "adj2" => adj2 = Some(clamped),
                _ => {}
            }
        }
    }
    Some(TextWarpSpec { preset, adj1, adj2 })
}

/// Parses Word 2010 `w14:*` rich text effects from a `<w:rPr>` element.
#[must_use]
pub fn parse_w14_text_effects(rpr: &OoxmlElement, theme: &ThemeCatalog) -> Option<TextEffectsSpec> {
    let mut out = TextEffectsSpec::default();
    let mut any = false;
    for child in &rpr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::W14 {
            continue;
        }
        match ce.local_name.as_ref() {
            "glow" => {
                if let Some(g) = parse_w14_glow(ce, theme) {
                    out.glow = Some(g);
                    any = true;
                }
            }
            "shadow" => {
                if let Some(s) = parse_w14_shadow(ce, theme) {
                    out.shadow = Some(s);
                    any = true;
                }
            }
            "reflection" => {
                out.reflection = Some(parse_w14_reflection(ce));
                any = true;
            }
            "textOutline" => {
                out.text_outline = Some(parse_w14_text_outline(ce, theme));
                any = true;
            }
            "textFill" => {
                if let Some(f) = parse_w14_text_fill(ce, theme) {
                    out.text_fill = Some(f);
                    any = true;
                }
            }
            "scene3d" => {
                out.scene_3d = Some(parse_w14_scene3d(ce));
                any = true;
            }
            "props3d" => {
                out.props_3d = Some(parse_w14_props3d(ce, theme));
                any = true;
            }
            _ => {}
        }
    }
    any.then_some(out)
}

pub(super) fn parse_w14_glow(el: &OoxmlElement, theme: &ThemeCatalog) -> Option<TextGlowEffect> {
    let radius_pt = attr_w14_i64(el, "rad")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_RADIUS_PT);
    let (color, alpha) = resolve_w14_color_rgba(el, theme)?;
    Some(TextGlowEffect {
        radius_pt,
        color,
        alpha,
    })
}

pub(super) fn parse_w14_shadow(
    el: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<TextShadowEffect> {
    let (color, alpha) = resolve_w14_color_rgba(el, theme)?;
    let blur_radius_pt = attr_w14_i64(el, "blurRad")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_RADIUS_PT);
    let dist_pt = attr_w14_i64(el, "dist")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_DIST_PT);
    let dir_deg = attr_w14_angle_deg(el, "dir").unwrap_or(0.0);
    let sx = attr_w14_pct_frac(el, "sx").map_or(1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let sy = attr_w14_pct_frac(el, "sy").map_or(1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let kx_deg = attr_w14_angle_deg(el, "kx").map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let ky_deg = attr_w14_angle_deg(el, "ky").map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let align = attr_w14_str(el, "algn")
        .and_then(EffectRectAlign::from_ooxml)
        .unwrap_or(EffectRectAlign::Bottom);
    Some(TextShadowEffect {
        blur_radius_pt,
        dist_pt,
        dir_deg,
        sx,
        sy,
        kx_deg,
        ky_deg,
        align,
        color,
        alpha,
    })
}

pub(super) fn parse_w14_reflection(el: &OoxmlElement) -> TextReflectionEffect {
    let blur_radius_pt = attr_w14_i64(el, "blurRad")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_RADIUS_PT);
    let start_alpha = attr_w14_pct_frac(el, "stA").map_or(1.0, |v| (v as f32).clamp(0.0, 1.0));
    let start_pos = attr_w14_pct_frac(el, "stPos").map_or(0.0, |v| (v as f32).clamp(0.0, 1.0));
    let end_alpha = attr_w14_pct_frac(el, "endA").map_or(0.0, |v| (v as f32).clamp(0.0, 1.0));
    let end_pos = attr_w14_pct_frac(el, "endPos").map_or(1.0, |v| (v as f32).clamp(0.0, 1.0));
    let dist_pt = attr_w14_i64(el, "dist")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_DIST_PT);
    let dir_deg = attr_w14_angle_deg(el, "dir").unwrap_or(90.0);
    let fade_dir_deg = attr_w14_angle_deg(el, "fadeDir").unwrap_or(90.0);
    let sx = attr_w14_pct_frac(el, "sx").map_or(1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let sy = attr_w14_pct_frac(el, "sy").map_or(-1.0, |v| (v as f32).clamp(-4.0, 4.0));
    let kx_deg = attr_w14_angle_deg(el, "kx").map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let ky_deg = attr_w14_angle_deg(el, "ky").map_or(0.0, |v| v.clamp(-75.0, 75.0));
    let align = attr_w14_str(el, "algn")
        .and_then(EffectRectAlign::from_ooxml)
        .unwrap_or(EffectRectAlign::BottomLeft);
    TextReflectionEffect {
        blur_radius_pt,
        start_alpha,
        start_pos,
        end_alpha,
        end_pos,
        dist_pt,
        dir_deg,
        fade_dir_deg,
        sx,
        sy,
        kx_deg,
        ky_deg,
        align,
    }
}

pub(super) fn parse_w14_text_fill(
    el: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<TextFillEffect> {
    if find_local_child(el, "noFill").is_some() {
        return Some(TextFillEffect::NoFill);
    }
    if let Some(solid) = find_local_child(el, "solidFill")
        && let Some((color, alpha)) = resolve_w14_color_rgba(solid, theme)
    {
        return Some(TextFillEffect::Solid { color, alpha });
    }
    if let Some(gf) = find_local_child(el, "gradFill") {
        return parse_w14_grad_fill(gf, theme).map(|g| match g {
            ParsedGradient::Linear { angle_deg, stops } => {
                TextFillEffect::LinearGradient { angle_deg, stops }
            }
            ParsedGradient::Radial {
                center_x,
                center_y,
                stops,
            } => TextFillEffect::RadialGradient {
                center_x,
                center_y,
                stops,
            },
        });
    }
    None
}

pub(crate) fn parse_w14_text_outline(el: &OoxmlElement, theme: &ThemeCatalog) -> TextOutlineEffect {
    parse_outline_inner(el, theme, true)
}

pub(crate) fn parse_dml_ln_outline(el: &OoxmlElement, theme: &ThemeCatalog) -> TextOutlineEffect {
    parse_outline_inner(el, theme, false)
}

pub(super) fn parse_outline_inner(
    el: &OoxmlElement,
    theme: &ThemeCatalog,
    default_black_when_omitted: bool,
) -> TextOutlineEffect {
    let width_pt = attr_w14_i64(el, "w")
        .map_or(0.75, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_OUTLINE_PT);
    let cap = match attr_w14_str(el, "cap").map(str::trim) {
        Some("rnd") => TextOutlineCap::Round,
        Some("sq") => TextOutlineCap::Square,
        _ => TextOutlineCap::Butt,
    };
    let compound = match attr_w14_str(el, "cmpd").map(str::trim) {
        Some("dbl") => TextOutlineCompound::Double,
        Some("thickThin") => TextOutlineCompound::ThickThin,
        Some("thinThick") => TextOutlineCompound::ThinThick,
        Some("tri") => TextOutlineCompound::Triple,
        _ => TextOutlineCompound::Single,
    };
    let dash = find_local_child(el, "prstDash")
        .and_then(|d| attr_w14_str(d, "val"))
        .map_or(TextOutlineDash::Solid, |v| match v.trim() {
            "dot" => TextOutlineDash::Dot,
            "dash" => TextOutlineDash::Dash,
            "lgDash" => TextOutlineDash::LgDash,
            "dashDot" => TextOutlineDash::DashDot,
            "lgDashDot" => TextOutlineDash::LgDashDot,
            "lgDashDotDot" => TextOutlineDash::LgDashDotDot,
            "sysDot" => TextOutlineDash::SysDot,
            "sysDash" => TextOutlineDash::SysDash,
            "sysDashDot" => TextOutlineDash::SysDashDot,
            "sysDashDotDot" => TextOutlineDash::SysDashDotDot,
            _ => TextOutlineDash::Solid,
        });
    let join = if find_local_child(el, "round").is_some() {
        TextOutlineJoin::Round
    } else if find_local_child(el, "bevel").is_some() {
        TextOutlineJoin::Bevel
    } else if let Some(miter) = find_local_child(el, "miter") {
        let limit = attr_w14_pct_frac(miter, "lim").map_or(4.0, |v| (v as f32).clamp(1.0, 20.0));
        TextOutlineJoin::Miter { limit }
    } else {
        TextOutlineJoin::default()
    };

    let fill = if find_local_child(el, "noFill").is_some() {
        TextOutlineFill::None
    } else if let Some(solid) = find_local_child(el, "solidFill")
        && let Some((color, alpha)) = resolve_w14_color_rgba(solid, theme)
    {
        TextOutlineFill::Solid { color, alpha }
    } else if let Some(gf) = find_local_child(el, "gradFill")
        && let Some(grad) = parse_w14_grad_fill(gf, theme)
    {
        match grad {
            ParsedGradient::Linear { angle_deg, stops } => {
                TextOutlineFill::LinearGradient { angle_deg, stops }
            }
            ParsedGradient::Radial {
                center_x,
                center_y,
                stops,
            } => TextOutlineFill::RadialGradient {
                center_x,
                center_y,
                stops,
            },
        }
    } else if let Some((color, alpha)) = resolve_w14_color_rgba(el, theme) {
        TextOutlineFill::Solid { color, alpha }
    } else if default_black_when_omitted {
        TextOutlineFill::Solid {
            color: RgbColor::new(0, 0, 0),
            alpha: 1.0,
        }
    } else {
        TextOutlineFill::None
    };

    TextOutlineEffect {
        width_pt,
        cap,
        join,
        compound,
        dash,
        fill,
    }
}

pub(super) fn parse_w14_scene3d(el: &OoxmlElement) -> TextScene3dEffect {
    let camera = find_local_child(el, "camera");
    let camera_preset = camera.and_then(|c| attr_w14_str(c, "prst")).map_or(
        CameraPreset3d::OrthographicFront,
        CameraPreset3d::from_ooxml,
    );
    let rot = camera.and_then(|c| find_local_child(c, "rot"));
    let lat_deg = rot
        .and_then(|r| attr_w14_angle_deg(r, "lat"))
        .unwrap_or(0.0);
    let lon_deg = rot
        .and_then(|r| attr_w14_angle_deg(r, "lon"))
        .unwrap_or(0.0);
    let rev_deg = rot
        .and_then(|r| attr_w14_angle_deg(r, "rev"))
        .unwrap_or(0.0);

    let rig_el = find_local_child(el, "lightRig");
    let light_rig = rig_el
        .and_then(|r| attr_w14_str(r, "rig"))
        .map_or(LightRig3d::ThreePt, LightRig3d::from_ooxml);
    let light_dir = rig_el
        .and_then(|r| attr_w14_str(r, "dir"))
        .and_then(EffectRectAlign::from_ooxml)
        .unwrap_or(EffectRectAlign::TopLeft);

    TextScene3dEffect {
        camera_preset,
        lat_deg,
        lon_deg,
        rev_deg,
        light_rig,
        light_dir,
    }
}

pub(super) fn parse_w14_props3d(el: &OoxmlElement, theme: &ThemeCatalog) -> TextProps3dEffect {
    let extrusion_h_pt = attr_w14_i64(el, "extrusionH")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_3D_PT);
    let contour_w_pt = attr_w14_i64(el, "contourW")
        .map_or(0.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_CONTOUR_PT);
    let z_pt = attr_w14_i64(el, "z")
        .map_or(0.0, emu_to_f32)
        .clamp(-MAX_EFFECT_3D_PT, MAX_EFFECT_3D_PT);
    let material = attr_w14_str(el, "prstMaterial")
        .map_or(MaterialPreset3d::WarmMatte, MaterialPreset3d::from_ooxml);
    let bevel_top = find_local_child(el, "bevelT").map(parse_bevel);
    let bevel_bottom = find_local_child(el, "bevelB").map(parse_bevel);
    let extrusion_color =
        find_local_child(el, "extrusionClr").and_then(|c| resolve_w14_color_rgba(c, theme));
    let contour_color =
        find_local_child(el, "contourClr").and_then(|c| resolve_w14_color_rgba(c, theme));
    TextProps3dEffect {
        extrusion_h_pt,
        contour_w_pt,
        z_pt,
        material,
        bevel_top,
        bevel_bottom,
        extrusion_color,
        contour_color,
    }
}

pub(super) fn parse_bevel(el: &OoxmlElement) -> TextBevelSpec {
    let width_pt = attr_w14_i64(el, "w")
        .map_or(6.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_CONTOUR_PT);
    let height_pt = attr_w14_i64(el, "h")
        .map_or(6.0, emu_to_f32)
        .clamp(0.0, MAX_EFFECT_CONTOUR_PT);
    let preset = attr_w14_str(el, "prst").map_or(BevelPreset3d::Circle, BevelPreset3d::from_ooxml);
    TextBevelSpec {
        width_pt,
        height_pt,
        preset,
    }
}

pub(super) fn parse_w14_grad_fill(
    gf: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<ParsedGradient> {
    let gs_lst = find_local_child(gf, "gsLst")?;
    let mut stops = Vec::new();
    for ch in &gs_lst.children {
        if stops.len() >= MAX_GRADIENT_STOPS {
            break;
        }
        let Some(gs) = ch.as_element() else {
            continue;
        };
        if gs.local_name.as_ref() != "gs" {
            continue;
        }
        let pos = attr_w14_pct_frac(gs, "pos").unwrap_or(0.0).clamp(0.0, 1.0);
        if let Some((color, alpha)) = resolve_w14_color_rgba(gs, theme) {
            stops.push(GradientStop { pos, color, alpha });
        }
    }
    if stops.is_empty() {
        return None;
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if let Some(path_el) = find_local_child(gf, "path") {
        let (cx, cy) = find_local_child(path_el, "fillToRect").map_or((0.5, 0.5), |r| {
            let l = attr_w14_pct_frac(r, "l").unwrap_or(0.5);
            let t = attr_w14_pct_frac(r, "t").unwrap_or(0.5);
            let rr = attr_w14_pct_frac(r, "r").unwrap_or(0.5);
            let b = attr_w14_pct_frac(r, "b").unwrap_or(0.5);
            (
                (0.5 * (l + (1.0 - rr))).clamp(0.0, 1.0),
                (0.5 * (t + (1.0 - b))).clamp(0.0, 1.0),
            )
        });
        return Some(ParsedGradient::Radial {
            center_x: cx,
            center_y: cy,
            stops: Arc::from(stops),
        });
    }
    let angle_deg = find_local_child(gf, "lin")
        .and_then(|lin| attr_w14_i64(lin, "ang"))
        .map_or(0.0, |v| {
            Angle60k(v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32).to_degrees()
        });
    Some(ParsedGradient::Linear {
        angle_deg,
        stops: Arc::from(stops),
    })
}

/// Resolves any DrawingML or `w14:*` color container (`srgbClr`, `schemeClr`, `hslClr`, `sysClr`,
/// `prstClr`, `scrgbClr`) with optional `phClr` substitution and ordered color transforms.
pub(crate) fn resolve_color_rgba_ex(
    container: &OoxmlElement,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> Option<(RgbColor, f32)> {
    parse_color_entry(container)?.resolve(theme, ph_color)
}

/// Resolves a single DrawingML color element (`srgbClr`, `schemeClr`, etc.) directly.
pub(crate) fn resolve_color_element_rgba(
    color_el: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<(RgbColor, f32)> {
    parse_color_element(color_el)?.resolve(theme, None)
}

/// Resolves a `w14:*` or `a:*` color container without placeholder color substitution.
pub(crate) fn resolve_w14_color_rgba(
    container: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<(RgbColor, f32)> {
    resolve_color_rgba_ex(container, theme, None)
}

pub(super) fn find_local_child<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

pub(super) fn attr_local_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn attr_w14_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attr(&XmlNamespace::W14, local)
        .or_else(|| el.attr(&XmlNamespace::None, local))
        .or_else(|| attr_local_str(el, local))
}

pub(super) fn attr_w14_i64(el: &OoxmlElement, local: &str) -> Option<i64> {
    attr_w14_str(el, local)?.trim().parse::<i64>().ok()
}

pub(super) fn attr_w14_angle_deg(el: &OoxmlElement, local: &str) -> Option<f32> {
    let raw = attr_w14_i64(el, local)?;
    let clamped = raw.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let deg = Angle60k(clamped).to_degrees() as f32;
    deg.is_finite().then_some(deg)
}

pub(super) fn attr_w14_pct_frac(el: &OoxmlElement, local: &str) -> Option<f64> {
    parse_ooxml_pct_frac(attr_w14_str(el, local)?)
}

pub(super) fn parse_ooxml_pct_frac(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let v: f64 =
            lexical_parse_float::FromLexical::from_lexical(pct_str.trim().as_bytes()).ok()?;
        return v.is_finite().then_some(v / 100.0);
    }
    let v = trimmed.parse::<i64>().ok()?;
    let clamped = v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    Some(Percentage1000(clamped).to_fraction())
}

pub(super) fn emu_to_f32(emu: i64) -> f32 {
    let v = (emu.max(0) as f64 / EMU_PER_PT) as f32;
    if v.is_finite() { v } else { 0.0 }
}

pub(super) fn hash_opt_glow(h: &mut dyn EffectHashSink, glow: Option<TextGlowEffect>) {
    match glow {
        None => h.put_u8(0),
        Some(g) => {
            h.put_u8(1);
            h.put_f32(g.radius_pt);
            h.put_rgb(g.color);
            h.put_f32(g.alpha);
        }
    }
}

pub(super) fn hash_opt_shadow(h: &mut dyn EffectHashSink, shadow: Option<TextShadowEffect>) {
    match shadow {
        None => h.put_u8(0),
        Some(s) => {
            h.put_u8(1);
            h.put_f32(s.blur_radius_pt);
            h.put_f32(s.dist_pt);
            h.put_f32(s.dir_deg);
            h.put_f32(s.sx);
            h.put_f32(s.sy);
            h.put_f32(s.kx_deg);
            h.put_f32(s.ky_deg);
            h.put_u8(s.align as u8);
            h.put_rgb(s.color);
            h.put_f32(s.alpha);
        }
    }
}

pub(super) fn hash_opt_reflection(h: &mut dyn EffectHashSink, refl: Option<TextReflectionEffect>) {
    match refl {
        None => h.put_u8(0),
        Some(r) => {
            h.put_u8(1);
            h.put_f32(r.blur_radius_pt);
            h.put_f32(r.start_alpha);
            h.put_f32(r.start_pos);
            h.put_f32(r.end_alpha);
            h.put_f32(r.end_pos);
            h.put_f32(r.dist_pt);
            h.put_f32(r.dir_deg);
            h.put_f32(r.fade_dir_deg);
            h.put_f32(r.sx);
            h.put_f32(r.sy);
            h.put_f32(r.kx_deg);
            h.put_f32(r.ky_deg);
            h.put_u8(r.align as u8);
        }
    }
}

pub(super) fn hash_stops(h: &mut dyn EffectHashSink, stops: &[GradientStop]) {
    h.put_u64(stops.len() as u64);
    for st in stops {
        h.put_f64(st.pos);
        h.put_rgb(st.color);
        h.put_f32(st.alpha);
    }
}

pub(super) fn hash_opt_fill(h: &mut dyn EffectHashSink, fill: Option<&TextFillEffect>) {
    match fill {
        None => h.put_u8(0),
        Some(TextFillEffect::NoFill) => h.put_u8(1),
        Some(TextFillEffect::Solid { color, alpha }) => {
            h.put_u8(2);
            h.put_rgb(*color);
            h.put_f32(*alpha);
        }
        Some(TextFillEffect::LinearGradient { angle_deg, stops }) => {
            h.put_u8(3);
            h.put_f64(*angle_deg);
            hash_stops(h, stops);
        }
        Some(TextFillEffect::RadialGradient {
            center_x,
            center_y,
            stops,
        }) => {
            h.put_u8(4);
            h.put_f64(*center_x);
            h.put_f64(*center_y);
            hash_stops(h, stops);
        }
    }
}

pub(super) fn hash_opt_outline(h: &mut dyn EffectHashSink, outline: Option<&TextOutlineEffect>) {
    match outline {
        None => h.put_u8(0),
        Some(o) => {
            h.put_u8(1);
            h.put_f32(o.width_pt);
            h.put_u8(o.cap as u8);
            match o.join {
                TextOutlineJoin::Round => h.put_u8(0),
                TextOutlineJoin::Bevel => h.put_u8(1),
                TextOutlineJoin::Miter { limit } => {
                    h.put_u8(2);
                    h.put_f32(limit);
                }
            }
            h.put_u8(o.compound as u8);
            h.put_u8(o.dash as u8);
            match &o.fill {
                TextOutlineFill::None => h.put_u8(0),
                TextOutlineFill::Solid { color, alpha } => {
                    h.put_u8(1);
                    h.put_rgb(*color);
                    h.put_f32(*alpha);
                }
                TextOutlineFill::LinearGradient { angle_deg, stops } => {
                    h.put_u8(2);
                    h.put_f64(*angle_deg);
                    hash_stops(h, stops);
                }
                TextOutlineFill::RadialGradient {
                    center_x,
                    center_y,
                    stops,
                } => {
                    h.put_u8(3);
                    h.put_f64(*center_x);
                    h.put_f64(*center_y);
                    hash_stops(h, stops);
                }
            }
        }
    }
}

pub(super) fn hash_opt_scene3d(h: &mut dyn EffectHashSink, scene: Option<TextScene3dEffect>) {
    match scene {
        None => h.put_u8(0),
        Some(s) => {
            h.put_u8(1);
            h.put_u8(s.camera_preset as u8);
            h.put_f32(s.lat_deg);
            h.put_f32(s.lon_deg);
            h.put_f32(s.rev_deg);
            h.put_u8(s.light_rig as u8);
            h.put_u8(s.light_dir as u8);
        }
    }
}

pub(super) fn hash_opt_bevel(h: &mut dyn EffectHashSink, bevel: Option<TextBevelSpec>) {
    match bevel {
        None => h.put_u8(0),
        Some(b) => {
            h.put_u8(1);
            h.put_f32(b.width_pt);
            h.put_f32(b.height_pt);
            h.put_u8(b.preset as u8);
        }
    }
}

pub(super) fn hash_opt_rgba(h: &mut dyn EffectHashSink, rgba: Option<(RgbColor, f32)>) {
    match rgba {
        None => h.put_u8(0),
        Some((c, a)) => {
            h.put_u8(1);
            h.put_rgb(c);
            h.put_f32(a);
        }
    }
}

pub(super) fn hash_opt_props3d(h: &mut dyn EffectHashSink, props: Option<TextProps3dEffect>) {
    match props {
        None => h.put_u8(0),
        Some(p) => {
            h.put_u8(1);
            h.put_f32(p.extrusion_h_pt);
            h.put_f32(p.contour_w_pt);
            h.put_f32(p.z_pt);
            h.put_u8(p.material as u8);
            hash_opt_bevel(h, p.bevel_top);
            hash_opt_bevel(h, p.bevel_bottom);
            hash_opt_rgba(h, p.extrusion_color);
            hash_opt_rgba(h, p.contour_color);
        }
    }
}
