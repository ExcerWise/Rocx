use super::{
    ASVG_NS, Angle60k, Arc, CropRectFraction, GradientStop, GroupResolvedFill,
    InlineAttachmentCard, MAX_DRAWING_EXTENT_PT, MAX_THEME_SEARCH_NODES, MediaProbeMap,
    OoxmlElement, OoxmlNode, OoxmlPackage, PX_TO_PT, PartId, Percentage1000, ProbedMediaInfo, Rect,
    RgbColor, ShapeAppearance, ShapeFill, ShapeStrokeDash, TargetMode, TextMeasurer,
    TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineFill, TextOutlineJoin,
    ThemeCatalog, ThemeFmtFill, ThemeFmtLine, XmlNamespace, attr_emu_pt, attr_opt_i64, attr_str,
    card_from_summary, emu_i64_to_pt, fallback_ole_summary, find_child_local, find_embedded_rel_id,
    parse_dml_ln_outline, parse_dml_sp_effects, parse_grad_fill, parse_patt_fill, parse_pct_100k,
    parse_sp_blip_fill, part_name_key, probe_raster_dimensions, probe_svg_dimensions,
    read_embedded_object_summary, resolve_color_rgba_ex, shape_effects_from_fmt_style,
};

/// Resolves an inline `<w:object>` element into an inert [`InlineAttachmentCard`].
pub(crate) fn resolve_inline_embedded_object(
    obj_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    measurer: &dyn TextMeasurer,
) -> Arc<InlineAttachmentCard> {
    let w_pt = attr_opt_i64(Some(obj_el), "dxaOrig")
        .filter(|&v| v > 0)
        .map_or(180.0, |v| (v as f64 / 20.0).clamp(110.0, 360.0));
    let h_pt = attr_opt_i64(Some(obj_el), "dyaOrig")
        .filter(|&v| v > 0)
        .map_or(48.0, |v| (v as f64 / 20.0).clamp(36.0, 120.0));
    let summary = pkg
        .and_then(|p| read_embedded_object_summary(p, part_id, obj_el, None))
        .unwrap_or_else(|| fallback_ole_summary(obj_el, part_id));
    let rel_id = find_embedded_rel_id(obj_el);
    card_from_summary(
        summary,
        rel_id,
        Rect::new(0.0, 0.0, w_pt, h_pt),
        Some(measurer),
    )
}

/// Translates an [`InlineAttachmentCard`] and its shaped runs by `(dx, dy)` in page points.
pub(crate) fn shift_attachment_card(card: &mut InlineAttachmentCard, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    card.rect = Rect::new(
        card.rect.x0 + dx,
        card.rect.y0 + dy,
        card.rect.x1 + dx,
        card.rect.y1 + dy,
    );
    for run in Arc::make_mut(&mut card.runs) {
        run.x_pt += dx;
        run.baseline_y_pt += dy;
        for glyph in Arc::make_mut(&mut run.glyphs) {
            glyph.x_pt += dx as f32;
            glyph.y_pt += dy as f32;
        }
    }
}

pub(super) fn parse_blip_opacity(blip: Option<&OoxmlElement>) -> f32 {
    let Some(blip_el) = blip else {
        return 1.0;
    };
    let alpha_el = blip_el.children.iter().find_map(|c| {
        let OoxmlNode::Element(el) = c else {
            return None;
        };
        if el.namespace == XmlNamespace::DrawingMl && el.local_name.as_ref() == "alphaModFix" {
            Some(el.as_ref())
        } else {
            None
        }
    });
    let Some(amt) = attr_opt_i64(alpha_el, "amt") else {
        return 1.0;
    };
    (amt as f64 / 100_000.0).clamp(0.0, 1.0) as f32
}

pub(super) fn lookup_preprobed<'a>(
    map: &'a MediaProbeMap,
    target: &PartId,
) -> Option<&'a ProbedMediaInfo> {
    if let Some(info) = map.get(target) {
        return Some(info);
    }
    let key = part_name_key(target.as_str());
    map.iter()
        .find(|(k, _)| part_name_key(k.as_str()) == key)
        .map(|(_, v)| v)
}

pub(super) fn preprobed_natural_pt(info: &ProbedMediaInfo) -> (f64, f64) {
    match info {
        ProbedMediaInfo::Raster {
            width_px,
            height_px,
            ..
        } => (
            f64::from(*width_px) * PX_TO_PT,
            f64::from(*height_px) * PX_TO_PT,
        ),
        ProbedMediaInfo::Svg {
            width_pt,
            height_pt,
            ..
        } => (*width_pt, *height_pt),
    }
}

pub(super) fn resolve_blip_and_media(
    blip: Option<&OoxmlElement>,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    preprobed_media: Option<&MediaProbeMap>,
    strict_sandbox_media: bool,
) -> (Option<Arc<str>>, Option<(f64, f64)>) {
    let Some(blip_el) = blip else {
        return (None, None);
    };
    let raster_rid = attr_str(blip_el, "embed").map(Arc::<str>::from);
    let svg_rid = find_svg_blip_rel_id(blip_el);

    let Some(package) = pkg else {
        return (svg_rid.map(Arc::<str>::from).or(raster_rid), None);
    };

    if let Some(ref srid) = svg_rid
        && let Some(target) = resolve_rel_target(package, part_id, srid)
    {
        if let Some(probed_map) = preprobed_media
            && let Some(info) = lookup_preprobed(probed_map, target)
        {
            return (
                Some(Arc::from(srid.as_str())),
                Some(preprobed_natural_pt(info)),
            );
        }
        if !strict_sandbox_media
            && let Some(bytes) = package.raw_part(target)
            && let Some(probed) = probe_svg_dimensions(bytes)
        {
            return (
                Some(Arc::from(srid.as_str())),
                Some((probed.width_pt, probed.height_pt)),
            );
        }
    }

    if let Some(ref rrid) = raster_rid
        && let Some(target) = resolve_rel_target(package, part_id, rrid)
    {
        if let Some(probed_map) = preprobed_media
            && let Some(info) = lookup_preprobed(probed_map, target)
        {
            return (raster_rid, Some(preprobed_natural_pt(info)));
        }
        if !strict_sandbox_media && let Some(bytes) = package.raw_part(target) {
            if let Some(probed) = probe_svg_dimensions(bytes) {
                return (raster_rid, Some((probed.width_pt, probed.height_pt)));
            }
            if let Some((pw, ph)) = probe_raster_dimensions(bytes) {
                return (
                    raster_rid,
                    Some((f64::from(pw) * PX_TO_PT, f64::from(ph) * PX_TO_PT)),
                );
            }
        }
    }

    (raster_rid, None)
}

pub(crate) fn resolve_rel_target<'a>(
    pkg: &'a OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> Option<&'a PartId> {
    let rel = pkg.relationships().find_by_id(Some(part_id), rel_id)?;
    if rel.target_mode != TargetMode::Internal {
        return None;
    }
    rel.resolved_target.as_ref()
}

pub(crate) fn find_svg_blip_rel_id(blip: &OoxmlElement) -> Option<String> {
    let mut stack = vec![blip];
    let mut visited = 0_usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > MAX_THEME_SEARCH_NODES {
            break;
        }
        let is_svg_blip = el.local_name.as_ref() == "svgBlip" && el.namespace.as_str() == ASVG_NS;
        if is_svg_blip && let Some(rid) = attr_str(el, "embed") {
            return Some(rid.to_owned());
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn resolve_extent_dimensions(
    cx_emu: Option<i64>,
    cy_emu: Option<i64>,
    natural_media_pt: Option<(f64, f64)>,
    crop: CropRectFraction,
) -> (f64, f64) {
    let w_opt = cx_emu.filter(|&v| v > 0).map(emu_i64_to_pt);
    let h_opt = cy_emu.filter(|&v| v > 0).map(emu_i64_to_pt);

    let cropped_media = natural_media_pt.map(|(nw, nh)| {
        let cw = (1.0 - crop.left - crop.right).clamp(0.01, 1.0);
        let ch = (1.0 - crop.top - crop.bottom).clamp(0.01, 1.0);
        ((nw * cw).max(0.1), (nh * ch).max(0.1))
    });

    match (w_opt, h_opt) {
        (Some(w), Some(h)) => (
            w.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            h.clamp(0.0, MAX_DRAWING_EXTENT_PT),
        ),
        (Some(w), None) => {
            let h = cropped_media.map_or(0.0, |(mw, mh)| w * (mh / mw));
            (
                w.clamp(0.0, MAX_DRAWING_EXTENT_PT),
                h.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            )
        }
        (None, Some(h)) => {
            let w = cropped_media.map_or(0.0, |(mw, mh)| h * (mw / mh));
            (
                w.clamp(0.0, MAX_DRAWING_EXTENT_PT),
                h.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            )
        }
        (None, None) => cropped_media.map_or((0.0, 0.0), |(mw, mh)| {
            (
                mw.clamp(0.0, MAX_DRAWING_EXTENT_PT),
                mh.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            )
        }),
    }
}

pub(super) fn parse_src_rect(el: Option<&OoxmlElement>) -> CropRectFraction {
    let Some(el) = el else {
        return CropRectFraction::default();
    };
    let read_pct = |name: &str| {
        attr_opt_i64(Some(el), name).map_or(0.0, |v| {
            Percentage1000(v as i32).to_fraction().clamp(0.0, 0.99)
        })
    };
    CropRectFraction {
        left: read_pct("l"),
        top: read_pct("t"),
        right: read_pct("r"),
        bottom: read_pct("b"),
    }
}

pub(super) fn parse_effect_extent(el: Option<&OoxmlElement>) -> (f64, f64, f64, f64) {
    let Some(el) = el else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    (
        attr_emu_pt(el, "l"),
        attr_emu_pt(el, "t"),
        attr_emu_pt(el, "r"),
        attr_emu_pt(el, "b"),
    )
}

pub(crate) fn resolve_fill_and_stroke_full(
    sp_pr: &OoxmlElement,
    part_id: &PartId,
    theme: &ThemeCatalog,
) -> (
    Option<RgbColor>,
    Option<Box<ShapeFill>>,
    Option<RgbColor>,
    f64,
    ShapeStrokeDash,
) {
    let app = resolve_shape_appearance(sp_pr, None, part_id, theme, None);
    (
        app.fill_color,
        app.shape_fill,
        app.stroke_color,
        app.stroke_width_pt,
        app.stroke_dash,
    )
}

pub(super) fn resolve_group_fill_only(
    grp_sp_pr: &OoxmlElement,
    part_id: &PartId,
    theme: &ThemeCatalog,
    outer_fill: Option<&GroupResolvedFill>,
) -> Option<GroupResolvedFill> {
    if find_child_local(grp_sp_pr, "noFill").is_some() {
        return None;
    }
    if find_child_local(grp_sp_pr, "grpFill").is_some() {
        return outer_fill.cloned();
    }
    if let Some(sf) = find_child_local(grp_sp_pr, "solidFill")
        && let Some((c, a)) = resolve_color_rgba_ex(sf, theme, None)
    {
        return Some(GroupResolvedFill {
            fill_color: Some(c),
            fill_alpha: a,
            shape_fill: None,
        });
    }
    if let Some(gf) = find_child_local(grp_sp_pr, "gradFill") {
        return Some(GroupResolvedFill {
            fill_color: None,
            fill_alpha: 1.0,
            shape_fill: parse_grad_fill(gf, theme, None).map(Box::new),
        });
    }
    if let Some(pf) = find_child_local(grp_sp_pr, "pattFill") {
        return Some(GroupResolvedFill {
            fill_color: None,
            fill_alpha: 1.0,
            shape_fill: parse_patt_fill(pf, theme, None).map(Box::new),
        });
    }
    if let Some(bf) = find_child_local(grp_sp_pr, "blipFill") {
        return Some(GroupResolvedFill {
            fill_color: None,
            fill_alpha: 1.0,
            shape_fill: parse_sp_blip_fill(bf, part_id).map(Box::new),
        });
    }
    outer_fill.cloned()
}

pub(super) fn convert_theme_fmt_fill(
    fill: &ThemeFmtFill,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> (Option<RgbColor>, f32, Option<ShapeFill>) {
    match fill {
        ThemeFmtFill::None => (None, 1.0, None),
        ThemeFmtFill::Solid(entry) => {
            if let Some((c, a)) = entry.resolve(theme, ph_color) {
                (Some(c), a, None)
            } else {
                (None, 1.0, None)
            }
        }
        ThemeFmtFill::LinearGrad { angle_60k, stops } => {
            let out = resolve_theme_grad_stops(stops, theme, ph_color);
            if out.is_empty() {
                (None, 1.0, None)
            } else {
                (
                    None,
                    1.0,
                    Some(ShapeFill::LinearGradient {
                        angle_deg: Angle60k(*angle_60k).to_degrees(),
                        stops: Arc::from(out),
                    }),
                )
            }
        }
        ThemeFmtFill::RadialGrad {
            fill_to_rect_100k,
            stops,
        } => {
            let out = resolve_theme_grad_stops(stops, theme, ph_color);
            if out.is_empty() {
                (None, 1.0, None)
            } else {
                let [l, t, r, b] = *fill_to_rect_100k;
                let cx = (0.5 * (f64::from(l) / 100_000.0 + (1.0 - f64::from(r) / 100_000.0)))
                    .clamp(0.0, 1.0);
                let cy = (0.5 * (f64::from(t) / 100_000.0 + (1.0 - f64::from(b) / 100_000.0)))
                    .clamp(0.0, 1.0);
                (
                    None,
                    1.0,
                    Some(ShapeFill::RadialGradient {
                        center_x: cx,
                        center_y: cy,
                        stops: Arc::from(out),
                    }),
                )
            }
        }
        ThemeFmtFill::Pattern { preset, fg, bg } => {
            let (fg_color, fg_alpha) = fg
                .as_ref()
                .and_then(|c| c.resolve(theme, ph_color))
                .unwrap_or((RgbColor::new(0, 0, 0), 1.0));
            let (bg_color, bg_alpha) = bg
                .as_ref()
                .and_then(|c| c.resolve(theme, ph_color))
                .unwrap_or((RgbColor::new(255, 255, 255), 1.0));
            (
                None,
                1.0,
                Some(ShapeFill::Pattern {
                    preset: Arc::from(preset.as_str()),
                    fg_color,
                    fg_alpha,
                    bg_color,
                    bg_alpha,
                }),
            )
        }
    }
}

pub(super) fn resolve_theme_grad_stops(
    stops: &[crate::theme_fmt::ThemeGradStop],
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) -> Vec<GradientStop> {
    let mut out = Vec::with_capacity(stops.len());
    for s in stops {
        if let Some((c, a)) = s.color.resolve(theme, ph_color) {
            out.push(GradientStop {
                pos: (f64::from(s.pos_100k) / 100_000.0).clamp(0.0, 1.0),
                color: c,
                alpha: a,
            });
        }
    }
    out.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    out
}

pub(super) fn map_prst_dash_pair(raw: Option<&str>) -> (ShapeStrokeDash, Option<TextOutlineDash>) {
    let legacy = raw
        .and_then(ShapeStrokeDash::from_prst_str)
        .unwrap_or(ShapeStrokeDash::Solid);
    let ext = match raw.map(str::trim) {
        Some("lgDash") => Some(TextOutlineDash::LgDash),
        Some("lgDashDot") => Some(TextOutlineDash::LgDashDot),
        Some("lgDashDotDot") => Some(TextOutlineDash::LgDashDotDot),
        Some("sysDot") => Some(TextOutlineDash::SysDot),
        Some("sysDash") => Some(TextOutlineDash::SysDash),
        Some("sysDashDot") => Some(TextOutlineDash::SysDashDot),
        Some("sysDashDotDot") => Some(TextOutlineDash::SysDashDotDot),
        _ => None,
    };
    (legacy, ext)
}

pub(super) fn parse_custom_dash_pt(ln: &OoxmlElement, w_pt: f64) -> Option<(Vec<f32>, f32)> {
    let cd = find_child_local(ln, "custDash")?;
    let unit = w_pt.max(0.75);
    let mut segs = Vec::new();
    for ch in &cd.children {
        if segs.len() >= 32 {
            break;
        }
        let OoxmlNode::Element(ds) = ch else {
            continue;
        };
        if ds.local_name.as_ref() != "ds" {
            continue;
        }
        let d_frac = attr_str(ds, "d")
            .and_then(parse_pct_100k)
            .map_or(1.0, |v| (f64::from(v) / 100_000.0).max(0.05));
        let sp_frac = attr_str(ds, "sp")
            .and_then(parse_pct_100k)
            .map_or(1.0, |v| (f64::from(v) / 100_000.0).max(0.05));
        segs.push((d_frac * unit).clamp(0.25, 288.0) as f32);
        segs.push((sp_frac * unit).clamp(0.25, 288.0) as f32);
    }
    (!segs.is_empty()).then_some((segs, 0.0))
}

pub(super) fn apply_theme_line_to_appearance(
    app: &mut ShapeAppearance<'_>,
    fmt_ln: &ThemeFmtLine,
    theme: &ThemeCatalog,
    ph_color: Option<(RgbColor, f32)>,
) {
    let (sc, sa, sf) = convert_theme_fmt_fill(&fmt_ln.fill, theme, ph_color);
    app.stroke_color = sc;
    app.stroke_alpha = sa;
    app.stroke_fill = sf;
    let has_paint = sc.is_some() || app.stroke_fill.is_some();
    app.stroke_width_pt = if has_paint {
        let w = emu_i64_to_pt(fmt_ln.width_emu).clamp(0.0, 144.0);
        if w > 0.0 { w } else { 0.75 }
    } else {
        0.0
    };
    app.stroke_cap = match fmt_ln.cap {
        1 => TextOutlineCap::Round,
        2 => TextOutlineCap::Square,
        _ => TextOutlineCap::Butt,
    };
    app.stroke_compound = match fmt_ln.cmpd {
        1 => TextOutlineCompound::Double,
        2 => TextOutlineCompound::ThickThin,
        3 => TextOutlineCompound::ThinThick,
        4 => TextOutlineCompound::Triple,
        _ => TextOutlineCompound::Single,
    };
    app.stroke_join = match fmt_ln.join {
        0 => TextOutlineJoin::Round,
        1 => TextOutlineJoin::Bevel,
        _ => TextOutlineJoin::Miter {
            limit: (f64::from(fmt_ln.miter_lim_100k) / 100_000.0).clamp(1.0, 20.0) as f32,
        },
    };
    let (legacy_dash, ext_dash) = map_prst_dash_pair(fmt_ln.dash.as_deref());
    app.stroke_dash = legacy_dash;
    app.stroke_prst_dash = ext_dash;
    if !fmt_ln.custom_dash.is_empty() {
        let unit = app.stroke_width_pt.max(0.75);
        let mut segs = Vec::with_capacity(fmt_ln.custom_dash.len() * 2);
        for &(d, sp) in &fmt_ln.custom_dash {
            segs.push(((f64::from(d) / 100_000.0).max(0.05) * unit).clamp(0.25, 288.0) as f32);
            segs.push(((f64::from(sp) / 100_000.0).max(0.05) * unit).clamp(0.25, 288.0) as f32);
        }
        app.stroke_custom_dash = Some((segs, 0.0));
    }
}

pub(super) fn resolve_shape_appearance<'a>(
    sp_pr: &'a OoxmlElement,
    style_el: Option<&'a OoxmlElement>,
    part_id: &PartId,
    theme: &ThemeCatalog,
    grp_fill: Option<&GroupResolvedFill>,
) -> ShapeAppearance<'a> {
    let mut app = ShapeAppearance::default();
    resolve_shape_fill_props(sp_pr, style_el, part_id, theme, grp_fill, &mut app);
    resolve_shape_stroke_props(sp_pr, style_el, theme, &mut app);
    let base_fx = style_el
        .and_then(|st| find_child_local(st, "effectRef"))
        .and_then(|er| {
            let idx = attr_opt_i64(Some(er), "idx").filter(|&i| i > 0)?;
            let eff_style = theme.fmt_scheme().effect_by_idx(idx)?;
            let ph = resolve_color_rgba_ex(er, theme, None);
            let spec = shape_effects_from_fmt_style(eff_style, theme, ph);
            (!spec.is_empty()).then_some(spec)
        });
    app.effects = parse_dml_sp_effects(sp_pr, base_fx, theme);
    app
}

pub(super) fn resolve_shape_fill_props(
    sp_pr: &OoxmlElement,
    style_el: Option<&OoxmlElement>,
    part_id: &PartId,
    theme: &ThemeCatalog,
    grp_fill: Option<&GroupResolvedFill>,
    app: &mut ShapeAppearance<'_>,
) {
    if find_child_local(sp_pr, "noFill").is_some() {
        return;
    }
    if find_child_local(sp_pr, "grpFill").is_some() {
        if let Some(gf) = grp_fill {
            app.fill_color = gf.fill_color;
            app.fill_alpha = gf.fill_alpha;
            app.shape_fill = gf.shape_fill.clone();
        }
        return;
    }
    if let Some(sf) = find_child_local(sp_pr, "solidFill") {
        if let Some((c, a)) = resolve_color_rgba_ex(sf, theme, None) {
            app.fill_color = Some(c);
            app.fill_alpha = a;
        }
        return;
    }
    if let Some(gf) = find_child_local(sp_pr, "gradFill") {
        app.shape_fill = parse_grad_fill(gf, theme, None).map(Box::new);
        return;
    }
    if let Some(pf) = find_child_local(sp_pr, "pattFill") {
        app.shape_fill = parse_patt_fill(pf, theme, None).map(Box::new);
        return;
    }
    if let Some(bf) = find_child_local(sp_pr, "blipFill") {
        app.shape_fill = parse_sp_blip_fill(bf, part_id).map(Box::new);
        return;
    }
    if let Some(st) = style_el
        && let Some(fill_ref) = find_child_local(st, "fillRef")
        && let Some(idx) = attr_opt_i64(Some(fill_ref), "idx").filter(|&i| i > 0)
    {
        let ph = resolve_color_rgba_ex(fill_ref, theme, None);
        if let Some(fmt_fill) = theme.fmt_scheme().fill_by_idx(idx) {
            let (fc, fa, sf) = convert_theme_fmt_fill(fmt_fill, theme, ph);
            app.fill_color = fc;
            app.fill_alpha = fa;
            app.shape_fill = sf.map(Box::new);
        } else if let Some((c, a)) = ph {
            app.fill_color = Some(c);
            app.fill_alpha = a;
        }
    }
}

pub(super) fn resolve_shape_stroke_props<'a>(
    sp_pr: &'a OoxmlElement,
    style_el: Option<&'a OoxmlElement>,
    theme: &ThemeCatalog,
    app: &mut ShapeAppearance<'a>,
) {
    let mut ln_ref_fallback: Option<ShapeAppearance<'a>> = None;
    if let Some(st) = style_el
        && let Some(ln_ref) = find_child_local(st, "lnRef")
        && let Some(idx) = attr_opt_i64(Some(ln_ref), "idx").filter(|&i| i > 0)
    {
        let ph = resolve_color_rgba_ex(ln_ref, theme, None);
        let mut base = ShapeAppearance::default();
        if let Some(fmt_ln) = theme.fmt_scheme().line_by_idx(idx) {
            apply_theme_line_to_appearance(&mut base, fmt_ln, theme, ph);
        } else if let Some((c, a)) = ph {
            base.stroke_color = Some(c);
            base.stroke_alpha = a;
            base.stroke_width_pt = match idx {
                1 => 0.75,
                2 => 1.0,
                _ => 1.5,
            };
        }
        ln_ref_fallback = Some(base);
    }

    let Some(ln) = find_child_local(sp_pr, "ln") else {
        if let Some(fb) = ln_ref_fallback {
            copy_stroke_props(&fb, app);
        }
        return;
    };
    app.ln_el = Some(ln);
    let dash_val = find_child_local(ln, "prstDash").and_then(|d| attr_str(d, "val"));
    let (legacy_dash, ext_dash) = map_prst_dash_pair(dash_val);
    app.stroke_dash = legacy_dash;
    app.stroke_prst_dash = ext_dash;

    if find_child_local(ln, "noFill").is_some() {
        app.stroke_width_pt = 0.0;
        return;
    }

    let parsed_outline = parse_dml_ln_outline(ln, theme);
    let has_cap_attr = attr_str(ln, "cap").is_some();
    let has_cmpd_attr = attr_str(ln, "cmpd").is_some();
    let has_join_el = find_child_local(ln, "round").is_some()
        || find_child_local(ln, "bevel").is_some()
        || find_child_local(ln, "miter").is_some();
    let has_w_attr = attr_opt_i64(Some(ln), "w").is_some();

    app.stroke_cap = if has_cap_attr {
        parsed_outline.cap
    } else if let Some(fb) = &ln_ref_fallback {
        fb.stroke_cap
    } else {
        parsed_outline.cap
    };
    app.stroke_compound = if has_cmpd_attr {
        parsed_outline.compound
    } else if let Some(fb) = &ln_ref_fallback {
        fb.stroke_compound
    } else {
        parsed_outline.compound
    };
    app.stroke_join = if has_join_el {
        parsed_outline.join
    } else if let Some(fb) = &ln_ref_fallback {
        fb.stroke_join
    } else {
        parsed_outline.join
    };
    if dash_val.is_none()
        && let Some(fb) = &ln_ref_fallback
    {
        app.stroke_dash = fb.stroke_dash;
        app.stroke_prst_dash = fb.stroke_prst_dash;
    }

    let has_explicit_fill_child = find_child_local(ln, "solidFill").is_some()
        || find_child_local(ln, "gradFill").is_some()
        || find_child_local(ln, "pattFill").is_some();

    if let Some(pf) = find_child_local(ln, "pattFill")
        && let Some(fill) = parse_patt_fill(pf, theme, None)
    {
        app.stroke_fill = Some(fill);
    } else {
        match parsed_outline.fill {
            TextOutlineFill::None => {
                if !has_explicit_fill_child {
                    if let Some(fb) = &ln_ref_fallback
                        && (fb.stroke_color.is_some() || fb.stroke_fill.is_some())
                    {
                        app.stroke_color = fb.stroke_color;
                        app.stroke_alpha = fb.stroke_alpha;
                        app.stroke_fill = fb.stroke_fill.clone();
                    } else if has_w_attr
                        || dash_val.is_some()
                        || find_child_local(ln, "custDash").is_some()
                        || find_child_local(ln, "headEnd").is_some()
                        || find_child_local(ln, "tailEnd").is_some()
                    {
                        app.stroke_color = Some(
                            theme
                                .resolve_color("tx1")
                                .unwrap_or_else(|| RgbColor::new(0, 0, 0)),
                        );
                        app.stroke_alpha = 1.0;
                    }
                }
            }
            TextOutlineFill::Solid { color, alpha } => {
                app.stroke_color = Some(color);
                app.stroke_alpha = alpha;
            }
            TextOutlineFill::LinearGradient { angle_deg, stops } => {
                app.stroke_fill = Some(ShapeFill::LinearGradient { angle_deg, stops });
            }
            TextOutlineFill::RadialGradient {
                center_x,
                center_y,
                stops,
            } => {
                app.stroke_fill = Some(ShapeFill::RadialGradient {
                    center_x,
                    center_y,
                    stops,
                });
            }
        }
    }

    let has_stroke_paint = app.stroke_color.is_some() || app.stroke_fill.is_some();
    app.stroke_width_pt = if !has_stroke_paint {
        0.0
    } else if has_w_attr {
        f64::from(parsed_outline.width_pt).clamp(0.0, 144.0)
    } else {
        ln_ref_fallback.as_ref().map_or(0.75, |fb| {
            if fb.stroke_width_pt > 0.0 {
                fb.stroke_width_pt
            } else {
                0.75
            }
        })
    };
    app.stroke_custom_dash = parse_custom_dash_pt(ln, app.stroke_width_pt).or_else(|| {
        (dash_val.is_none())
            .then(|| {
                ln_ref_fallback
                    .as_ref()
                    .and_then(|fb| fb.stroke_custom_dash.clone())
            })
            .flatten()
    });
}

pub(super) fn copy_stroke_props(src: &ShapeAppearance<'_>, dst: &mut ShapeAppearance<'_>) {
    dst.stroke_color = src.stroke_color;
    dst.stroke_alpha = src.stroke_alpha;
    dst.stroke_fill = src.stroke_fill.clone();
    dst.stroke_width_pt = src.stroke_width_pt;
    dst.stroke_dash = src.stroke_dash;
    dst.stroke_prst_dash = src.stroke_prst_dash;
    dst.stroke_custom_dash = src.stroke_custom_dash.clone();
    dst.stroke_cap = src.stroke_cap;
    dst.stroke_join = src.stroke_join;
    dst.stroke_compound = src.stroke_compound;
}
