use super::{
    Angle60k, Arc, ArtisticImageEffect, BezPath, CompositeTextboxOutput, CropRectFraction,
    DiagramShapeBox, DrawingBox, DrawingStyleExtras, EMU_PER_PT, GradientStop, ImageEffectsSpec,
    MAX_DRAWING_EXTENT_PT, MAX_SHAPE_POINTS, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, Rect,
    ResolvedInlineDrawing, RgbColor, ShapeAppearance, ShapeFill, ShapePathFillMode, ShapeSpec,
    ShapeStrokeDash, ShapeSubpath, TextOutlineCap, TextOutlineCompound, TextOutlineJoin,
    ThemeCatalog, XmlNamespace, apply_open_path_arrowheads, apply_shape_rect_transform,
    attach_ink_strokes_to_extras, attr_opt_i64, attr_str, build_custom_geometry,
    build_preset_bez_path_with_guides, find_child_local, find_descendant_named,
    find_svg_blip_rel_id, parse_blip_opacity, parse_line_end_arrow, parse_pct_100k, parse_src_rect,
    read_drawing_effects, resolve_color_element_rgba, resolve_color_rgba_ex, resolve_rel_target,
};

pub(crate) fn first_color_of_shape_fill(fill: Option<&ShapeFill>) -> Option<RgbColor> {
    match fill? {
        ShapeFill::LinearGradient { stops, .. } | ShapeFill::RadialGradient { stops, .. } => {
            stops.first().map(|s| s.color)
        }
        ShapeFill::Pattern { fg_color, .. } | ShapeFill::VmlPatternImage { fg_color, .. } => {
            Some(*fg_color)
        }
        ShapeFill::Blip { .. } => None,
    }
}

pub(crate) fn build_style_extras_if_needed(
    app: &ShapeAppearance<'_>,
    subpaths: Vec<ShapeSubpath>,
    arrowheads: Vec<DiagramShapeBox>,
    tbx_out: CompositeTextboxOutput,
) -> Option<Arc<DrawingStyleExtras>> {
    let has_non_default_subpaths = subpaths.len() > 1
        || subpaths
            .iter()
            .any(|s| s.fill_mode != ShapePathFillMode::Norm || !s.stroke);
    let default_join = TextOutlineJoin::default();
    let has_non_default_stroke = (app.stroke_alpha - 1.0).abs() > 1e-4
        || app.stroke_fill.is_some()
        || app.stroke_cap != TextOutlineCap::Butt
        || app.stroke_join != default_join
        || app.stroke_compound != TextOutlineCompound::Single
        || app.stroke_prst_dash.is_some()
        || app.stroke_custom_dash.is_some();
    let need = (app.fill_alpha - 1.0).abs() > 1e-4
        || has_non_default_stroke
        || has_non_default_subpaths
        || !arrowheads.is_empty()
        || app.effects.is_some()
        || !tbx_out.blocks.is_empty();
    if !need {
        return None;
    }
    Some(Arc::new(DrawingStyleExtras {
        fill_alpha: app.fill_alpha,
        stroke_alpha: app.stroke_alpha,
        stroke_fill: app.stroke_fill.clone(),
        stroke_cap: app.stroke_cap,
        stroke_join: app.stroke_join,
        stroke_compound: app.stroke_compound,
        stroke_prst_dash: app.stroke_prst_dash,
        stroke_custom_dash: app.stroke_custom_dash.clone(),
        subpaths: if has_non_default_subpaths {
            subpaths
        } else {
            Vec::new()
        },
        arrowheads,
        effects: app.effects,
        composite_textbox_blocks: tbx_out.blocks,
        composite_textbox_rect: tbx_out.local_rect,
        composite_textbox_transform: tbx_out.transform,
        ink_strokes: Arc::from([]),
    }))
}

pub(super) fn build_shape_geometry_paths(
    spec: &ShapeSpec<'_>,
    rect: Rect,
    rot_deg: f64,
    flip_h: bool,
    flip_v: bool,
) -> (Option<BezPath>, Vec<ShapeSubpath>) {
    if let Some(prst) = &spec.preset {
        let Some(mut path) = build_preset_bez_path_with_guides(prst, rect, &spec.adjustments)
        else {
            return (None, Vec::new());
        };
        apply_shape_rect_transform(&mut path, rect, rot_deg, flip_h, flip_v);
        return (Some(path), Vec::new());
    }
    let Some(cust) = spec.cust_geom else {
        return (None, Vec::new());
    };
    let Some(mut subpaths) = build_custom_geometry(cust, rect) else {
        return (None, Vec::new());
    };
    let mut merged = BezPath::new();
    for sub in &mut subpaths {
        apply_shape_rect_transform(&mut sub.path, rect, rot_deg, flip_h, flip_v);
        for el in sub.path.elements() {
            if merged.elements().len() >= MAX_SHAPE_POINTS {
                break;
            }
            merged.push(*el);
        }
    }
    if !merged.elements().is_empty() {
        (Some(merged), subpaths)
    } else {
        (None, Vec::new())
    }
}

pub(crate) fn merge_subpath_elements(subpaths: &[ShapeSubpath]) -> Option<BezPath> {
    let mut merged = BezPath::new();
    for sub in subpaths {
        for el in sub.path.elements() {
            if merged.elements().len() >= MAX_SHAPE_POINTS {
                break;
            }
            merged.push(*el);
        }
    }
    (!merged.elements().is_empty()).then_some(merged)
}

pub(super) fn apply_arrowheads_to_geom(
    vector_path: &mut Option<BezPath>,
    subpaths: &mut [ShapeSubpath],
    ln_el: Option<&OoxmlElement>,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
) -> Vec<DiagramShapeBox> {
    let Some(ln) = ln_el else {
        return Vec::new();
    };
    let head = parse_line_end_arrow(ln, "headEnd");
    let tail = parse_line_end_arrow(ln, "tailEnd");
    apply_arrowheads_with_specs(
        vector_path,
        subpaths,
        head,
        tail,
        stroke_color,
        stroke_width_pt,
    )
}

pub(crate) fn apply_arrowheads_with_specs(
    vector_path: &mut Option<BezPath>,
    subpaths: &mut [ShapeSubpath],
    head: Option<crate::shape_geom::LineEndArrowSpec<'_>>,
    tail: Option<crate::shape_geom::LineEndArrowSpec<'_>>,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
) -> Vec<DiagramShapeBox> {
    let Some(sc) = stroke_color else {
        return Vec::new();
    };
    if stroke_width_pt <= 0.0 || (head.is_none() && tail.is_none()) {
        return Vec::new();
    }

    if subpaths.is_empty() {
        let Some(vp) = vector_path.as_ref() else {
            return Vec::new();
        };
        let (trimmed, heads) =
            apply_open_path_arrowheads(vp.clone(), head, tail, sc, stroke_width_pt);
        if !heads.is_empty() {
            *vector_path = Some(trimmed);
        }
        return heads;
    }

    let open_indices: Vec<usize> = subpaths
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.stroke
                && !s.path.elements().is_empty()
                && !matches!(s.path.elements().last(), Some(kurbo::PathEl::ClosePath))
        })
        .map(|(i, _)| i)
        .collect();
    if open_indices.is_empty() {
        return Vec::new();
    }

    let mut all_heads = Vec::new();
    let first_idx = open_indices[0];
    let last_idx = open_indices[open_indices.len() - 1];
    if first_idx == last_idx {
        let (trimmed, heads) = apply_open_path_arrowheads(
            subpaths[first_idx].path.clone(),
            head,
            tail,
            sc,
            stroke_width_pt,
        );
        if !heads.is_empty() {
            subpaths[first_idx].path = trimmed;
            all_heads.extend(heads);
        }
    } else {
        if head.is_some() {
            let (trimmed, heads) = apply_open_path_arrowheads(
                subpaths[first_idx].path.clone(),
                head,
                None,
                sc,
                stroke_width_pt,
            );
            if !heads.is_empty() {
                subpaths[first_idx].path = trimmed;
                all_heads.extend(heads);
            }
        }
        if tail.is_some() {
            let (trimmed, heads) = apply_open_path_arrowheads(
                subpaths[last_idx].path.clone(),
                None,
                tail,
                sc,
                stroke_width_pt,
            );
            if !heads.is_empty() {
                subpaths[last_idx].path = trimmed;
                all_heads.extend(heads);
            }
        }
    }
    if !all_heads.is_empty() {
        *vector_path = merge_subpath_elements(subpaths);
    }
    all_heads
}

pub(super) fn finalize_standalone_geom_and_extras(
    shape_spec: Option<&ShapeSpec<'_>>,
    local_rect: Rect,
    rotation_deg: f64,
    flip_h: bool,
    flip_v: bool,
    app: &ShapeAppearance<'_>,
) -> (Option<BezPath>, Option<Arc<DrawingStyleExtras>>) {
    let (mut vector_path, mut subpaths) = shape_spec.map_or((None, Vec::new()), |spec| {
        build_shape_geometry_paths(spec, local_rect, rotation_deg, flip_h, flip_v)
    });
    let eff_stroke_rgb = app
        .stroke_color
        .or_else(|| first_color_of_shape_fill(app.stroke_fill.as_ref()));
    let arrowheads = apply_arrowheads_to_geom(
        &mut vector_path,
        &mut subpaths,
        app.ln_el,
        eff_stroke_rgb,
        app.stroke_width_pt,
    );
    let extras =
        build_style_extras_if_needed(app, subpaths, arrowheads, CompositeTextboxOutput::default());
    (vector_path, extras)
}

pub(super) fn parse_grad_fill(
    gf: &OoxmlElement,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> Option<ShapeFill> {
    let gs_lst = find_child_local(gf, "gsLst")?;
    let mut stops = Vec::new();
    for ch in &gs_lst.children {
        let OoxmlNode::Element(gs) = ch else {
            continue;
        };
        if gs.local_name.as_ref() != "gs" {
            continue;
        }
        let pos = attr_str(gs, "pos")
            .and_then(parse_pct_100k)
            .map_or(0.0, |v| f64::from(v.clamp(0, 100_000)) / 100_000.0);
        if let Some((color, alpha)) = resolve_color_rgba_ex(gs, theme, ph_color) {
            stops.push(GradientStop { pos, color, alpha });
        }
    }
    if stops.is_empty() {
        return None;
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if let Some(path_el) = find_child_local(gf, "path") {
        let (cx, cy) = find_child_local(path_el, "fillToRect").map_or((0.5, 0.5), |r| {
            let l = attr_opt_i64(Some(r), "l").unwrap_or(50_000) as f64 / 100_000.0;
            let t = attr_opt_i64(Some(r), "t").unwrap_or(50_000) as f64 / 100_000.0;
            let rr = attr_opt_i64(Some(r), "r").unwrap_or(50_000) as f64 / 100_000.0;
            let b = attr_opt_i64(Some(r), "b").unwrap_or(50_000) as f64 / 100_000.0;
            (
                (0.5 * (l + (1.0 - rr))).clamp(0.0, 1.0),
                (0.5 * (t + (1.0 - b))).clamp(0.0, 1.0),
            )
        });
        return Some(ShapeFill::RadialGradient {
            center_x: cx,
            center_y: cy,
            stops: Arc::from(stops),
        });
    }
    let angle_deg = find_child_local(gf, "lin")
        .and_then(|lin| attr_opt_i64(Some(lin), "ang"))
        .map_or(0.0, |v| Angle60k(v as i32).to_degrees());
    Some(ShapeFill::LinearGradient {
        angle_deg,
        stops: Arc::from(stops),
    })
}

pub(super) fn parse_patt_fill(
    pf: &OoxmlElement,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> Option<ShapeFill> {
    let preset = attr_str(pf, "prst").unwrap_or("pct50");
    let (fg_color, fg_alpha) = find_child_local(pf, "fgClr")
        .and_then(|c| resolve_color_rgba_ex(c, theme, ph_color))
        .unwrap_or((RgbColor::new(0, 0, 0), 1.0));
    let (bg_color, bg_alpha) = find_child_local(pf, "bgClr")
        .and_then(|c| resolve_color_rgba_ex(c, theme, ph_color))
        .unwrap_or((RgbColor::new(255, 255, 255), 1.0));
    Some(ShapeFill::Pattern {
        preset: Arc::from(preset),
        fg_color,
        fg_alpha,
        bg_color,
        bg_alpha,
    })
}

pub(super) fn parse_sp_blip_fill(bf: &OoxmlElement, part_id: &PartId) -> Option<ShapeFill> {
    let blip = find_child_local(bf, "blip")?;
    let rel_id = find_svg_blip_rel_id(blip)
        .map(Arc::<str>::from)
        .or_else(|| attr_str(blip, "embed").map(Arc::<str>::from))?;
    let crop = parse_src_rect(find_child_local(bf, "srcRect"));
    let opacity = parse_blip_opacity(Some(blip));
    let tile = find_child_local(bf, "tile").is_some();
    let stretch_fill_rect = find_child_local(bf, "stretch")
        .and_then(|st| find_child_local(st, "fillRect"))
        .and_then(|fr| {
            let l = attr_opt_i64(Some(fr), "l").unwrap_or(0) as f64 / 100_000.0;
            let t = attr_opt_i64(Some(fr), "t").unwrap_or(0) as f64 / 100_000.0;
            let r = attr_opt_i64(Some(fr), "r").unwrap_or(0) as f64 / 100_000.0;
            let b = attr_opt_i64(Some(fr), "b").unwrap_or(0) as f64 / 100_000.0;
            (l != 0.0 || t != 0.0 || r != 0.0 || b != 0.0).then_some([
                l.clamp(-1.0, 0.99),
                t.clamp(-1.0, 0.99),
                r.clamp(-1.0, 0.99),
                b.clamp(-1.0, 0.99),
            ])
        });
    Some(ShapeFill::Blip {
        part_id: part_id.clone(),
        rel_id,
        stretch_fill_rect,
        crop,
        opacity,
        tile,
    })
}

pub(crate) fn resolve_drawingml_color(
    container: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<RgbColor> {
    resolve_color_rgba_ex(container, theme, None).map(|(rgb, _)| rgb)
}

pub(super) fn rgba_pair_to_bytes(rgb: RgbColor, alpha: f32) -> [u8; 4] {
    [
        rgb.r,
        rgb.g,
        rgb.b,
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

pub(super) fn resolve_container_rgba(
    container: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<[u8; 4]> {
    resolve_color_rgba_ex(container, theme, None).map(|(rgb, a)| rgba_pair_to_bytes(rgb, a))
}

pub(super) fn parse_pct_offset_100(raw: &str) -> Option<i16> {
    let pct = parse_pct_100k(raw.trim())?;
    let val = (f64::from(pct) / 1000.0).round();
    Some(val.clamp(
        f64::from(ImageEffectsSpec::MIN_OFFSET),
        f64::from(ImageEffectsSpec::MAX_OFFSET),
    ) as i16)
}

pub(super) fn parse_a14_effect_element(el: &OoxmlElement, out: &mut ImageEffectsSpec) {
    let Some(kind) = ArtisticImageEffect::from_a14_local_name(el.local_name.as_ref()) else {
        return;
    };
    out.artistic_effect = kind;
    match kind {
        ArtisticImageEffect::Blur => {
            let r = attr_opt_i64(Some(el), "radius").unwrap_or(10);
            out.artistic_param = r.clamp(0, 100) as i16;
        }
        ArtisticImageEffect::LightScreen => {
            let g = attr_opt_i64(Some(el), "gridSize").unwrap_or(4);
            out.artistic_param = g.clamp(0, 10) as i16;
        }
        ArtisticImageEffect::Marker => {
            let sz = attr_opt_i64(Some(el), "size").unwrap_or(20);
            out.artistic_param = sz.clamp(0, 100) as i16;
        }
        ArtisticImageEffect::MosaicBubbles | ArtisticImageEffect::PencilSketch => {
            let p = attr_opt_i64(Some(el), "pressure").unwrap_or(50);
            out.artistic_param = p.clamp(0, 100) as i16;
        }
        ArtisticImageEffect::PencilGrayscale => {
            let ps = attr_opt_i64(Some(el), "pencilSize").unwrap_or(20);
            out.artistic_param = ps.clamp(0, 100) as i16;
        }
        ArtisticImageEffect::GlowEdges => {
            let sm = attr_opt_i64(Some(el), "smoothness").unwrap_or(2);
            out.artistic_param = sm.clamp(0, 10) as i16;
        }
        ArtisticImageEffect::SharpenSoften => {
            let raw = attr_opt_i64(Some(el), "amount").unwrap_or(25);
            let amt = if raw.abs() > 100 { raw / 1000 } else { raw };
            out.artistic_param = amt.clamp(-100, 100) as i16;
        }
        ArtisticImageEffect::BrightnessContrast => {
            let norm = |raw: i64| -> i16 {
                let v = if raw.abs() > 100 { raw / 1000 } else { raw };
                v.clamp(-100, 100) as i16
            };
            out.artistic_param = attr_opt_i64(Some(el), "bright").map_or(0, norm);
            out.artistic_param2 = attr_opt_i64(Some(el), "contrast").map_or(0, norm);
        }
        ArtisticImageEffect::ColorTemperature => {
            let t = attr_opt_i64(Some(el), "colorTemp").unwrap_or(6500);
            out.artistic_param = t.clamp(1500, 12_000) as i16;
        }
        ArtisticImageEffect::Saturation => {
            let raw = attr_opt_i64(Some(el), "sat").unwrap_or(100);
            let s = if raw > 400 { raw / 1000 } else { raw };
            out.artistic_param = s.clamp(0, 400) as i16;
        }
        ArtisticImageEffect::None
        | ArtisticImageEffect::Grayscale
        | ArtisticImageEffect::Invert => {}
    }
}

pub(super) fn scan_a14_img_effects(root: &OoxmlElement, out: &mut ImageEffectsSpec) {
    let mut budget = 128usize;
    let _ = scan_a14_img_effects_inner(root, out, 0, &mut budget);
}

pub(super) fn scan_a14_img_effects_inner(
    el: &OoxmlElement,
    out: &mut ImageEffectsSpec,
    depth: usize,
    budget: &mut usize,
) -> bool {
    if depth >= 16 || *budget == 0 {
        return false;
    }
    *budget -= 1;
    match el.local_name.as_ref() {
        "AlternateContent" => scan_a14_alternate_content(el, out, depth, budget),
        "imgEffect" => {
            let mut hit = false;
            for child in &el.children {
                if let Some(ce) = child.as_element()
                    && ArtisticImageEffect::from_a14_local_name(ce.local_name.as_ref()).is_some()
                {
                    parse_a14_effect_element(ce, out);
                    hit = true;
                }
            }
            hit
        }
        name if ArtisticImageEffect::from_a14_local_name(name).is_some() => {
            parse_a14_effect_element(el, out);
            true
        }
        _ => {
            let mut hit = false;
            for child in &el.children {
                if let Some(ce) = child.as_element()
                    && scan_a14_img_effects_inner(ce, out, depth + 1, budget)
                {
                    hit = true;
                }
            }
            hit
        }
    }
}

pub(super) fn scan_a14_alternate_content(
    el: &OoxmlElement,
    out: &mut ImageEffectsSpec,
    depth: usize,
    budget: &mut usize,
) -> bool {
    for child in &el.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.local_name.as_ref() == "Choice" {
            let req = attr_str(ce, "Requires").unwrap_or("");
            if (req.is_empty() || req.split_whitespace().any(|t| t == "a14"))
                && scan_a14_img_effects_inner(ce, out, depth + 1, budget)
            {
                return true;
            }
        }
    }
    for child in &el.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.local_name.as_ref() == "Fallback"
            && scan_a14_img_effects_inner(ce, out, depth + 1, budget)
        {
            return true;
        }
    }
    false
}

/// Parses all DrawingML and `<a14:imgEffect>` pixel adjustments on `<a:blip>` with theme colors.
pub(crate) fn parse_blip_effects(blip: &OoxmlElement, theme: &ThemeCatalog) -> ImageEffectsSpec {
    let mut out = read_drawing_effects(blip);
    for child in &blip.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        match ce.local_name.as_ref() {
            "duotone" => {
                let mut pair = Vec::with_capacity(2);
                for sub in &ce.children {
                    if let Some(clr_el) = sub.as_element()
                        && let Some((rgb, a)) = resolve_color_element_rgba(clr_el, theme)
                    {
                        pair.push(rgba_pair_to_bytes(rgb, a));
                        if pair.len() == 2 {
                            break;
                        }
                    }
                }
                if pair.len() == 2 {
                    out.duotone = Some([pair[0], pair[1]]);
                }
            }
            "clrChange" => {
                if let (Some(from_el), Some(to_el)) = (
                    find_child_local(ce, "clrFrom"),
                    find_child_local(ce, "clrTo"),
                ) && let (Some(from_c), Some(to_c)) = (
                    resolve_container_rgba(from_el, theme),
                    resolve_container_rgba(to_el, theme),
                ) {
                    out.color_change_from = Some(from_c);
                    out.color_change_to = Some(to_c);
                }
            }
            "clrRepl" => {
                if let Some(c) = resolve_container_rgba(ce, theme) {
                    out.color_replace = Some(c);
                }
            }
            "hsl" => {
                if let Some(hue) = attr_opt_i64(Some(ce), "hue") {
                    let deg = (hue as f64 / 60_000.0).round().clamp(-360.0, 360.0) as i16;
                    out.hue_shift_deg = deg;
                }
                if let Some(raw_lum) = attr_str(ce, "lum")
                    && let Some(lum) = parse_pct_offset_100(raw_lum)
                {
                    out.lum_shift = lum;
                }
            }
            "tint" => {
                if let Some(hue) = attr_opt_i64(Some(ce), "hue") {
                    let deg = (hue as f64 / 60_000.0)
                        .rem_euclid(360.0)
                        .round()
                        .clamp(0.0, 360.0) as i16;
                    out.tint_hue_deg = deg;
                }
                if let Some(raw_amt) = attr_str(ce, "amt")
                    && let Some(amt) = parse_pct_offset_100(raw_amt)
                {
                    out.tint_amount = amt;
                }
            }
            "blur" => {
                if let Some(rad_emu) = attr_opt_i64(Some(ce), "rad")
                    && rad_emu > 0
                {
                    let px = (rad_emu as f64 / 9_525.0)
                        .clamp(0.0, f64::from(ImageEffectsSpec::MAX_BLUR_RADIUS_PX));
                    out.blur_radius_px = px as f32;
                }
            }
            "extLst" | "AlternateContent" | "imgEffect" => {
                scan_a14_img_effects(ce, &mut out);
            }
            _ => {}
        }
    }
    out
}

pub(super) fn resolve_ink_strokes_for_container(
    container: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    extent_pt: Option<(f64, f64)>,
) -> Option<crate::inkml::ParsedInkml> {
    if let Some(ink_el) = find_descendant_named(container, "ink") {
        return crate::inkml::parse_inkml_from_element(ink_el, extent_pt);
    }
    let cp_el = find_descendant_named(container, "contentPart")?;
    resolve_content_part_inkml(cp_el, part_id, pkg, extent_pt)
}

pub(super) fn resolve_content_part_inkml(
    cp_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    extent_pt: Option<(f64, f64)>,
) -> Option<crate::inkml::ParsedInkml> {
    let package = pkg?;
    let rid = cp_el
        .attr(&XmlNamespace::Rels, "id")
        .or_else(|| attr_str(cp_el, "id"))?;
    let target = resolve_rel_target(package, part_id, rid)?;
    if let Some(part) = package.part(target) {
        return crate::inkml::parse_inkml_from_element(&part.root, extent_pt);
    }
    let raw = package.raw_part(target)?;
    crate::inkml::parse_inkml_from_xml_bytes(raw, extent_pt)
}

/// Parses an inline `<w14:contentPart>` element inside `<w:r>` as an InkML [`ResolvedInlineDrawing`].
pub(crate) fn parse_inline_content_part_drawing(
    cp_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
) -> Option<ResolvedInlineDrawing> {
    let xfrm = find_child_local(cp_el, "xfrm");
    let ext = xfrm.and_then(|x| find_child_local(x, "ext"));
    let explicit_extent_pt = attr_opt_i64(ext, "cx")
        .zip(attr_opt_i64(ext, "cy"))
        .and_then(|(cx, cy)| {
            let w = cx as f64 / EMU_PER_PT;
            let h = cy as f64 / EMU_PER_PT;
            (w > 0.0 && h > 0.0).then_some((w, h))
        });
    let parsed = resolve_content_part_inkml(cp_el, part_id, pkg, explicit_extent_pt)?;
    let w_pt = parsed.width_pt.clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h_pt = parsed.height_pt.clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let rect = Rect::new(0.0, 0.0, w_pt, h_pt);
    let mut style_extras = None;
    attach_ink_strokes_to_extras(&mut style_extras, Arc::from(parsed.strokes));
    let drawing = DrawingBox {
        node_id: cp_el.id,
        part_id: part_id.clone(),
        embed_rel_id: None,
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
        style_extras,
    };
    Some(ResolvedInlineDrawing {
        occupied_w_pt: w_pt,
        occupied_h_pt: h_pt,
        box_offset_x_pt: 0.0,
        box_offset_y_pt: 0.0,
        drawing,
    })
}

pub(super) fn parse_shape_spec(sp_pr: &OoxmlElement) -> Option<ShapeSpec<'_>> {
    if let Some(prst_geom) = find_child_local(sp_pr, "prstGeom") {
        let preset = attr_str(prst_geom, "prst").map(str::to_owned);
        let adjustments = parse_av_lst(find_child_local(prst_geom, "avLst"));
        return Some(ShapeSpec {
            preset,
            adjustments,
            cust_geom: None,
        });
    }
    if let Some(cust_geom) = find_child_local(sp_pr, "custGeom") {
        let adjustments = parse_av_lst(find_child_local(cust_geom, "avLst"));
        return Some(ShapeSpec {
            preset: None,
            adjustments,
            cust_geom: Some(cust_geom),
        });
    }
    None
}

pub(super) fn parse_av_lst(av_lst: Option<&OoxmlElement>) -> Vec<(String, f64)> {
    let Some(el) = av_lst else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &el.children {
        if let OoxmlNode::Element(gd) = child
            && gd.local_name.as_ref() == "gd"
            && let (Some(name), Some(fmla)) = (attr_str(gd, "name"), attr_str(gd, "fmla"))
            && let Some(raw) = fmla.trim().strip_prefix("val")
            && (raw.is_empty() || raw.starts_with(char::is_whitespace))
            && let Ok(val) =
                <f64 as lexical_parse_float::FromLexical>::from_lexical(raw.trim().as_bytes())
            && val.is_finite()
        {
            out.push((name.trim().to_owned(), val / 100_000.0));
        }
    }
    out
}
