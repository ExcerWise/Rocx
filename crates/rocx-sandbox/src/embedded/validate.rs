use super::{
    Arc, BTreeMap, BTreeSet, BrushStrokeStyle, DiscoveryMode, DisplayCommand,
    EXECUTABLE_BLOCKLIST_EXTENSIONS, FontPartRef, FontRegistry, IPC_PREDECODE_HEADROOM_BYTES,
    ImportWarning, ImportWarningKind, MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS,
    MAX_EMBEDDED_FONT_BYTES, MAX_EMBEDDED_OBJECT_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_LAYER_BLUR_RADIUS_PT, MAX_PAINT_COORD_PT, MAX_PAINT_STROKE_WIDTH_PT,
    MAX_PATTERN_TILE_DIM_PT, MAX_PREDECODED_MEDIA_BYTES, MAX_RASTER_PIXELS, MAX_SVG_COMMANDS,
    MAX_SVG_STATE_DEPTH, OoxmlElement, OoxmlNode, OoxmlPackage, PASSTHROUGH_OFFICE_OLE_EXTENSIONS,
    PaintBrush, PaintGradientStop, PartId, PredecodedMediaCache, PredecodedMediaEntry,
    ProbedMediaInfo, REL_TYPE_AUDIO, REL_TYPE_IMAGE, REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT,
    REL_TYPE_PACKAGE, REL_TYPE_VIDEO, RasterImageData, SanitizedEmbeddedArtifacts, SvgStackKind,
    TargetMode, ValidatedEmbeddedFont, XmlNamespace, decode_raster_image_scaled, deobfuscate_odttf,
    has_executable_magic_bytes, kurbo, part_name_key, probe_raster_dimensions, probe_raster_dpi,
    probe_svg_dimensions, remove_part, scaled_raster_dimensions, translate_svg_intrinsic,
    validate_media_filename_and_bytes, validate_ole_filename_and_bytes,
};

pub(super) fn estimate_brush_bytes(brush: &PaintBrush) -> usize {
    match brush {
        PaintBrush::Solid(_) => 16,
        PaintBrush::LinearGradient { stops, .. } | PaintBrush::RadialGradient { stops, .. } => {
            96usize.saturating_add(stops.len().saturating_mul(16))
        }
        PaintBrush::Pattern { image, .. } => 96usize.saturating_add(image.rgba8.len()),
    }
}

pub(super) fn estimate_stroke_style_bytes(style: &BrushStrokeStyle) -> usize {
    let dash_bytes = style
        .custom_dash
        .as_ref()
        .map_or(0, |(intervals, _)| intervals.len().saturating_mul(4));
    64usize
        .saturating_add(estimate_brush_bytes(&style.brush))
        .saturating_add(dash_bytes)
}

pub(super) fn estimate_command_bytes(cmd: &DisplayCommand) -> usize {
    match cmd {
        DisplayCommand::DrawImage { image, .. } => image.rgba8.len().saturating_add(128),
        DisplayCommand::FillPath { path, .. }
        | DisplayCommand::StrokePath { path, .. }
        | DisplayCommand::StrokePathStyled { path, .. } => {
            128usize.saturating_add(path.elements().len().saturating_mul(24))
        }
        DisplayCommand::PushClipPath(clip) => {
            128usize.saturating_add(clip.path.elements().len().saturating_mul(24))
        }
        DisplayCommand::FillPathBrush(fill) => 128usize
            .saturating_add(fill.path.elements().len().saturating_mul(24))
            .saturating_add(estimate_brush_bytes(&fill.brush)),
        DisplayCommand::StrokePathBrush(stroke) => 128usize
            .saturating_add(stroke.path.elements().len().saturating_mul(24))
            .saturating_add(estimate_stroke_style_bytes(&stroke.style)),
        DisplayCommand::StrokeGlyphRun(run) => 128usize
            .saturating_add(run.glyphs.len().saturating_mul(16))
            .saturating_add(run.variations.len().saturating_mul(8))
            .saturating_add(estimate_stroke_style_bytes(&run.stroke)),
        DisplayCommand::DrawGlyphRun { glyphs, .. }
        | DisplayCommand::DrawGlyphRunStyled { glyphs, .. } => {
            128usize.saturating_add(glyphs.len().saturating_mul(16))
        }
        DisplayCommand::DrawGlyphRunVariable(run) => 128usize
            .saturating_add(run.glyphs.len().saturating_mul(16))
            .saturating_add(run.variations.len().saturating_mul(8)),
        DisplayCommand::FillRect { .. }
        | DisplayCommand::StrokeRect { .. }
        | DisplayCommand::PushClip(_)
        | DisplayCommand::PopClip
        | DisplayCommand::PushTransform(_)
        | DisplayCommand::PopTransform
        | DisplayCommand::PushOpacity(_)
        | DisplayCommand::PopOpacity
        | DisplayCommand::PushLayer { .. }
        | DisplayCommand::PopLayer
        | DisplayCommand::SpellSquiggle { .. } => 128,
    }
}

pub(super) fn estimate_predecoded_entry_bytes(entry: &PredecodedMediaEntry) -> usize {
    match entry {
        PredecodedMediaEntry::Raster { raster, .. } => raster.rgba8.len(),
        PredecodedMediaEntry::Svg { commands, .. } => commands
            .iter()
            .map(estimate_command_bytes)
            .fold(0usize, usize::saturating_add),
    }
}

pub(super) fn validate_svg_coord(v: f64) -> Result<(), String> {
    if v.is_finite() && v.abs() <= MAX_PAINT_COORD_PT {
        Ok(())
    } else {
        Err(format!("SVG coordinate {v} outside finite bounds"))
    }
}

pub(super) fn validate_svg_point(pt: kurbo::Point) -> Result<(), String> {
    validate_svg_coord(pt.x)?;
    validate_svg_coord(pt.y)
}

pub(super) fn validate_svg_rect(rect: kurbo::Rect) -> Result<(), String> {
    validate_svg_coord(rect.x0)?;
    validate_svg_coord(rect.y0)?;
    validate_svg_coord(rect.x1)?;
    validate_svg_coord(rect.y1)
}

pub(super) fn validate_svg_affine(affine: kurbo::Affine) -> Result<(), String> {
    for c in affine.as_coeffs() {
        validate_svg_coord(c)?;
    }
    Ok(())
}

pub(super) fn validate_svg_path(path: &kurbo::BezPath) -> Result<(), String> {
    for &el in path.elements() {
        match el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => validate_svg_point(p)?,
            kurbo::PathEl::QuadTo(c, p) => {
                validate_svg_point(c)?;
                validate_svg_point(p)?;
            }
            kurbo::PathEl::CurveTo(c1, c2, p) => {
                validate_svg_point(c1)?;
                validate_svg_point(c2)?;
                validate_svg_point(p)?;
            }
            kurbo::PathEl::ClosePath => {}
        }
    }
    Ok(())
}

pub(super) fn validate_svg_stroke_width(width_pt: f64) -> Result<(), String> {
    if width_pt.is_finite() && width_pt > 0.0 && width_pt <= MAX_PAINT_STROKE_WIDTH_PT {
        Ok(())
    } else {
        Err(format!("SVG stroke width {width_pt} out of bounds"))
    }
}

pub(super) fn validate_raster_data(image: &RasterImageData) -> Result<(), String> {
    if image.width_px == 0 || image.height_px == 0 {
        return Err("raster image must have non-zero dimensions".to_owned());
    }
    if image.width_px > MAX_IMAGE_DIMENSION_PX || image.height_px > MAX_IMAGE_DIMENSION_PX {
        return Err(format!(
            "raster image dimensions {}x{} exceed max edge {MAX_IMAGE_DIMENSION_PX}",
            image.width_px, image.height_px
        ));
    }
    let pixels = u64::from(image.width_px).saturating_mul(u64::from(image.height_px));
    if pixels > MAX_RASTER_PIXELS {
        return Err(format!(
            "raster pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
        ));
    }
    let expected = usize::try_from(pixels)
        .ok()
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| "raster buffer size overflow".to_owned())?;
    if image.rgba8.len() != expected {
        return Err(format!(
            "raster RGBA8 length {} != expected {expected}",
            image.rgba8.len()
        ));
    }
    Ok(())
}

pub(super) fn validate_brush_stops(stops: &[PaintGradientStop]) -> Result<(), String> {
    if stops.is_empty() || stops.len() > MAX_BRUSH_STOPS {
        return Err(format!(
            "SVG gradient stop count {} must be in 1..={MAX_BRUSH_STOPS}",
            stops.len()
        ));
    }
    for stop in stops {
        if !stop.offset.is_finite() || !(0.0..=1.0).contains(&stop.offset) {
            return Err(format!("invalid SVG gradient stop offset {}", stop.offset));
        }
    }
    Ok(())
}

pub(super) fn validate_svg_brush(brush: &PaintBrush) -> Result<(), String> {
    match brush {
        PaintBrush::Solid(_) => Ok(()),
        PaintBrush::LinearGradient {
            start,
            end,
            stops,
            transform,
            ..
        } => {
            validate_svg_point(*start)?;
            validate_svg_point(*end)?;
            validate_svg_affine(*transform)?;
            validate_brush_stops(stops)
        }
        PaintBrush::RadialGradient {
            center0,
            radius0,
            center1,
            radius1,
            stops,
            transform,
            ..
        } => {
            validate_svg_point(*center0)?;
            validate_svg_point(*center1)?;
            if !radius0.is_finite()
                || *radius0 < 0.0
                || f64::from(*radius0) > MAX_PAINT_COORD_PT
                || !radius1.is_finite()
                || *radius1 < 0.0
                || f64::from(*radius1) > MAX_PAINT_COORD_PT
            {
                return Err("SVG radial gradient radius out of bounds".to_owned());
            }
            validate_svg_affine(*transform)?;
            validate_brush_stops(stops)
        }
        PaintBrush::Pattern {
            image,
            tile_width_pt,
            tile_height_pt,
            opacity,
            transform,
        } => {
            validate_raster_data(image)?;
            if !tile_width_pt.is_finite()
                || *tile_width_pt <= 0.0
                || *tile_width_pt > MAX_PATTERN_TILE_DIM_PT
                || !tile_height_pt.is_finite()
                || *tile_height_pt <= 0.0
                || *tile_height_pt > MAX_PATTERN_TILE_DIM_PT
            {
                return Err(format!(
                    "SVG pattern tile dimensions {tile_width_pt}x{tile_height_pt} exceed cap"
                ));
            }
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err(format!("invalid SVG pattern opacity {opacity}"));
            }
            validate_svg_affine(*transform)
        }
    }
}

pub(super) fn validate_svg_stroke_style(style: &BrushStrokeStyle) -> Result<(), String> {
    validate_svg_stroke_width(f64::from(style.width_pt))?;
    if !style.miter_limit.is_finite()
        || style.miter_limit < 0.0
        || f64::from(style.miter_limit) > MAX_PAINT_COORD_PT
    {
        return Err(format!("invalid SVG miter_limit {}", style.miter_limit));
    }
    if let Some((intervals, offset)) = &style.custom_dash {
        if intervals.len() > MAX_CUSTOM_DASH_ELEMENTS {
            return Err(format!(
                "SVG custom dash count {} exceeds {MAX_CUSTOM_DASH_ELEMENTS}",
                intervals.len()
            ));
        }
        for &val in intervals {
            if !val.is_finite() || val < 0.0 || f64::from(val) > MAX_PAINT_STROKE_WIDTH_PT {
                return Err(format!("invalid SVG dash interval {val}"));
            }
        }
        validate_svg_coord(f64::from(*offset))?;
    }
    validate_svg_brush(&style.brush)
}

pub(super) fn push_svg_stack(
    stack: &mut Vec<SvgStackKind>,
    kind: SvgStackKind,
) -> Result<(), String> {
    if stack.len() >= MAX_SVG_STATE_DEPTH {
        return Err(format!(
            "predecoded SVG state depth exceeded {MAX_SVG_STATE_DEPTH}"
        ));
    }
    stack.push(kind);
    Ok(())
}

pub(super) fn pop_svg_stack(
    stack: &mut Vec<SvgStackKind>,
    expected: SvgStackKind,
) -> Result<(), String> {
    if stack.pop() != Some(expected) {
        return Err(format!("unbalanced SVG pop for {expected:?}"));
    }
    Ok(())
}

pub(super) fn validate_svg_command_step(
    cmd: &DisplayCommand,
    stack: &mut Vec<SvgStackKind>,
) -> Result<(), String> {
    match cmd {
        DisplayCommand::FillRect { rect, .. } => validate_svg_rect(*rect),
        DisplayCommand::StrokeRect { rect, width_pt, .. } => {
            validate_svg_rect(*rect)?;
            validate_svg_stroke_width(*width_pt)
        }
        DisplayCommand::FillPath { path, .. } => validate_svg_path(path),
        DisplayCommand::StrokePath { path, width_pt, .. } => {
            validate_svg_path(path)?;
            validate_svg_stroke_width(*width_pt)
        }
        DisplayCommand::StrokePathStyled { path, width_pt, .. } => {
            validate_svg_path(path)?;
            validate_svg_stroke_width(f64::from(*width_pt))
        }
        DisplayCommand::FillPathBrush(fill) => {
            validate_svg_path(&fill.path)?;
            validate_svg_brush(&fill.brush)
        }
        DisplayCommand::StrokePathBrush(stroke) => {
            validate_svg_path(&stroke.path)?;
            validate_svg_stroke_style(&stroke.style)
        }
        DisplayCommand::DrawImage {
            rect,
            image,
            opacity,
        } => {
            validate_svg_rect(*rect)?;
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err(format!("invalid SVG DrawImage opacity {opacity}"));
            }
            validate_raster_data(image)
        }
        DisplayCommand::PushClip(rect) => {
            validate_svg_rect(*rect)?;
            push_svg_stack(stack, SvgStackKind::Clip)
        }
        DisplayCommand::PushClipPath(clip) => {
            validate_svg_path(&clip.path)?;
            push_svg_stack(stack, SvgStackKind::Clip)
        }
        DisplayCommand::PopClip => pop_svg_stack(stack, SvgStackKind::Clip),
        DisplayCommand::PushTransform(affine) => {
            validate_svg_affine(*affine)?;
            push_svg_stack(stack, SvgStackKind::Transform)
        }
        DisplayCommand::PopTransform => pop_svg_stack(stack, SvgStackKind::Transform),
        DisplayCommand::PushOpacity(opacity) => {
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err(format!("invalid SVG opacity {opacity}"));
            }
            push_svg_stack(stack, SvgStackKind::Opacity)
        }
        DisplayCommand::PopOpacity => pop_svg_stack(stack, SvgStackKind::Opacity),
        DisplayCommand::PushLayer {
            opacity,
            blur_radius_pt,
            ..
        } => {
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err(format!("invalid SVG layer opacity {opacity}"));
            }
            if !blur_radius_pt.is_finite()
                || *blur_radius_pt < 0.0
                || *blur_radius_pt > MAX_LAYER_BLUR_RADIUS_PT
            {
                return Err(format!(
                    "SVG layer blur_radius_pt {blur_radius_pt} exceeds {MAX_LAYER_BLUR_RADIUS_PT}"
                ));
            }
            push_svg_stack(stack, SvgStackKind::Layer)
        }
        DisplayCommand::PopLayer => pop_svg_stack(stack, SvgStackKind::Layer),
        DisplayCommand::DrawGlyphRun { .. }
        | DisplayCommand::DrawGlyphRunStyled { .. }
        | DisplayCommand::DrawGlyphRunVariable(_)
        | DisplayCommand::StrokeGlyphRun(_)
        | DisplayCommand::SpellSquiggle { .. } => {
            Err("disallowed glyph or squiggle command in predecoded SVG".to_owned())
        }
    }
}

/// Validates that a predecoded SVG command list stays strictly bounded and stack-balanced.
pub(crate) fn validate_predecoded_svg_commands(commands: &[DisplayCommand]) -> Result<(), String> {
    if commands.len() > MAX_SVG_COMMANDS {
        return Err(format!(
            "predecoded SVG command count {} exceeds {MAX_SVG_COMMANDS}",
            commands.len()
        ));
    }
    let mut stack = Vec::new();
    for cmd in commands {
        validate_svg_command_step(cmd, &mut stack)?;
    }
    if !stack.is_empty() {
        return Err(format!(
            "unclosed {} push/pop scope(s) in predecoded SVG",
            stack.len()
        ));
    }
    Ok(())
}

/// Validates all worker-produced predecoded media cache entries across the IPC boundary.
pub(crate) fn validate_predecoded_media_cache(cache: &PredecodedMediaCache) -> Result<(), String> {
    let mut total_bytes = 0usize;
    for (part_id, entry) in cache {
        let entry_bytes = estimate_predecoded_entry_bytes(entry);
        total_bytes = total_bytes
            .checked_add(entry_bytes)
            .filter(|&sum| sum <= MAX_PREDECODED_MEDIA_BYTES)
            .ok_or_else(|| {
                format!(
                    "predecoded media cache exceeds {MAX_PREDECODED_MEDIA_BYTES} bytes at {part_id}"
                )
            })?;
        match entry {
            PredecodedMediaEntry::Raster { raster, dpi } => {
                validate_raster_data(raster)?;
                if let Some((dx, dy)) = dpi
                    && (!dx.is_finite() || *dx <= 0.0 || !dy.is_finite() || *dy <= 0.0)
                {
                    return Err(format!("invalid raster DPI ({dx}, {dy}) for {part_id}"));
                }
            }
            PredecodedMediaEntry::Svg {
                width_px,
                height_px,
                commands,
            } => {
                if !width_px.is_finite()
                    || *width_px <= 0.0
                    || *width_px > MAX_PAINT_COORD_PT
                    || !height_px.is_finite()
                    || *height_px <= 0.0
                    || *height_px > MAX_PAINT_COORD_PT
                {
                    return Err(format!(
                        "invalid predecoded SVG intrinsic dimensions {width_px}x{height_px} for {part_id}"
                    ));
                }
                validate_predecoded_svg_commands(commands)?;
            }
        }
    }
    Ok(())
}

const SMALL_RASTER_UNSCALED_BYTES: u64 = 65_536;

/// Adaptive display-cache downscale plan derived from a header-only pass over package rasters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RasterScalePlan {
    pub(super) scale: f64,
    pub(super) min_bytes_to_scale: u64,
}

impl RasterScalePlan {
    pub(super) const NATIVE: Self = Self {
        scale: 1.0,
        min_bytes_to_scale: u64::MAX,
    };

    pub(super) fn scale_for(self, width_px: u32, height_px: u32) -> f64 {
        if self.scale >= 0.999 {
            return 1.0;
        }
        let rgba_bytes = u64::from(width_px)
            .saturating_mul(u64::from(height_px))
            .saturating_mul(4);
        if rgba_bytes > self.min_bytes_to_scale {
            self.scale
        } else {
            1.0
        }
    }
}

pub(super) fn compute_raster_display_scale(
    pkg: &OoxmlPackage,
    font_refs: &BTreeMap<String, FontPartRef>,
    image_keys: &BTreeSet<String>,
    ole_keys: &BTreeSet<String>,
    av_keys: &BTreeSet<String>,
    predecode_budget: usize,
) -> RasterScalePlan {
    if predecode_budget == 0 {
        return RasterScalePlan::NATIVE;
    }
    let mut total_bytes = 0_u64;
    let mut small_bytes = 0_u64;
    let mut large_bytes = 0_u64;
    for (part_id, bytes) in pkg.raw_parts() {
        let key = part_name_key(part_id.as_str());
        if font_refs.contains_key(&key)
            || is_font_extension(part_id.as_str())
            || ole_keys.contains(&key)
            || is_ole_part_path(part_id.as_str())
            || av_keys.contains(&key)
            || is_av_extension(part_id.as_str())
        {
            continue;
        }
        let ct = pkg.content_types().resolve(part_id.as_str());
        if !(image_keys.contains(&key) || is_image_part(part_id, ct, bytes)) {
            continue;
        }
        if is_svg_part(part_id.as_str(), ct, bytes) {
            continue;
        }
        let Some((w, h)) = probe_raster_dimensions(bytes) else {
            continue;
        };
        let rgba_bytes = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
        total_bytes = total_bytes.saturating_add(rgba_bytes);
        if rgba_bytes <= SMALL_RASTER_UNSCALED_BYTES {
            small_bytes = small_bytes.saturating_add(rgba_bytes);
        } else {
            large_bytes = large_bytes.saturating_add(rgba_bytes);
        }
    }
    if total_bytes <= predecode_budget as u64 {
        return RasterScalePlan::NATIVE;
    }
    let target = (predecode_budget as f64) * 0.85;
    if large_bytes > 0 && (small_bytes as f64) < target * 0.5 {
        let scale = ((target - small_bytes as f64).max(1.0) / large_bytes as f64)
            .sqrt()
            .clamp(0.05, 1.0);
        RasterScalePlan {
            scale,
            min_bytes_to_scale: SMALL_RASTER_UNSCALED_BYTES,
        }
    } else {
        let scale = (target / total_bytes.max(1) as f64).sqrt().clamp(0.05, 1.0);
        RasterScalePlan {
            scale,
            min_bytes_to_scale: 0,
        }
    }
}

pub(super) fn effective_predecode_budget_bytes(raw_package_bytes: usize) -> usize {
    MAX_PREDECODED_MEDIA_BYTES.min(IPC_PREDECODE_HEADROOM_BYTES.saturating_sub(raw_package_bytes))
}

pub(super) fn try_insert_predecoded_with_budget(
    out: &mut SanitizedEmbeddedArtifacts,
    cached_bytes: &mut usize,
    budget_bytes: usize,
    part_id: &PartId,
    entry: PredecodedMediaEntry,
) -> bool {
    let entry_bytes = estimate_predecoded_entry_bytes(&entry);
    let next_total = cached_bytes.saturating_add(entry_bytes);
    if next_total <= budget_bytes {
        *cached_bytes = next_total;
        out.predecoded_media.insert(part_id.clone(), entry);
        true
    } else {
        false
    }
}

/// Validates and pre-decodes all embedded media, SVGs, fonts, and attachments inside the worker.
///
/// Corrupt or unsupported media parts emit non-fatal [`ImportWarning`]s rather than crashing or
/// leaking unverified bytes into the privileged parent process. Executable OLE/media payloads are
/// stripped from the package.
pub fn sanitize_embedded_elements(
    pkg: &mut OoxmlPackage,
    skip_embedded_media: bool,
    warnings: &mut Vec<ImportWarning>,
) -> SanitizedEmbeddedArtifacts {
    let mut out = SanitizedEmbeddedArtifacts::default();
    let font_refs = collect_font_table_refs(pkg);
    let (image_keys, ole_keys, av_keys) = classify_relationship_targets(pkg);

    if skip_embedded_media {
        strip_executable_parts(pkg, &ole_keys, &av_keys, warnings);
        if !pkg.raw_parts().is_empty() || !font_refs.is_empty() {
            warnings.push(ImportWarning {
                kind: ImportWarningKind::UnreadablePart,
                part: None,
                message: "Embedded images, vector graphics, and embedded fonts were skipped in safe recovery mode.".to_owned(),
            });
        }
        return out;
    }

    let mut font_validator = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut cached_media_bytes = 0usize;
    let mut skipped_predecode_count = 0usize;
    let mut ole_av_entries: Vec<(PartId, Vec<u8>, bool)> = Vec::new();
    for (part_id, bytes) in pkg.raw_parts() {
        let key = part_name_key(part_id.as_str());
        if font_refs.contains_key(&key) || is_font_extension(part_id.as_str()) {
            continue;
        }
        let is_ole = ole_keys.contains(&key) || is_ole_part_path(part_id.as_str());
        let is_av = !is_ole && (av_keys.contains(&key) || is_av_extension(part_id.as_str()));
        if is_ole || is_av {
            ole_av_entries.push((part_id.clone(), bytes.clone(), is_ole));
        }
    }

    for (part_id, bytes, is_ole) in ole_av_entries {
        if is_ole {
            validate_or_strip_ole(pkg, &part_id, &bytes, warnings);
        } else {
            validate_or_strip_av(pkg, &part_id, &bytes, warnings);
        }
    }

    let raw_package_bytes: usize = pkg
        .raw_parts()
        .values()
        .fold(0usize, |acc, b| acc.saturating_add(b.len()));
    let package_wire_bytes = crate::protocol::postcard_serialized_len(pkg)
        .unwrap_or(raw_package_bytes)
        .max(raw_package_bytes);
    let predecode_budget = effective_predecode_budget_bytes(package_wire_bytes);
    let scale_plan = compute_raster_display_scale(
        pkg,
        &font_refs,
        &image_keys,
        &ole_keys,
        &av_keys,
        predecode_budget,
    );

    for (part_id, bytes) in pkg.raw_parts() {
        let key = part_name_key(part_id.as_str());
        let ct = pkg
            .content_types()
            .resolve(part_id.as_str())
            .map(str::to_owned);

        if let Some(font_ref) = font_refs.get(&key) {
            sanitize_embedded_font(
                part_id,
                bytes,
                font_ref.family.as_deref(),
                font_ref.font_key.as_deref(),
                &mut font_validator,
                &mut out,
                warnings,
            );
            continue;
        }
        if is_font_extension(part_id.as_str()) {
            sanitize_embedded_font(
                part_id,
                bytes,
                None,
                None,
                &mut font_validator,
                &mut out,
                warnings,
            );
            continue;
        }
        if ole_keys.contains(&key)
            || is_ole_part_path(part_id.as_str())
            || av_keys.contains(&key)
            || is_av_extension(part_id.as_str())
        {
            continue;
        }
        if image_keys.contains(&key) || is_image_part(part_id, ct.as_deref(), bytes) {
            sanitize_image_or_svg_with_plan(
                part_id,
                ct.as_deref(),
                bytes,
                &mut out,
                &mut cached_media_bytes,
                predecode_budget,
                scale_plan,
                &mut skipped_predecode_count,
                warnings,
            );
        }
    }

    if skipped_predecode_count > 0 {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: None,
            message: format!(
                "Skipped pre-decoding {skipped_predecode_count} embedded media part(s) after reaching the {} MiB display cache limit; assets remain preserved in the package.",
                predecode_budget / (1024 * 1024)
            ),
        });
    }

    out
}

pub(super) fn strip_executable_parts(
    pkg: &mut OoxmlPackage,
    ole_keys: &BTreeSet<String>,
    av_keys: &BTreeSet<String>,
    warnings: &mut Vec<ImportWarning>,
) {
    let raw_snapshot: Vec<(PartId, Vec<u8>)> = pkg
        .raw_parts()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (part_id, bytes) in raw_snapshot {
        let key = part_name_key(part_id.as_str());
        if ole_keys.contains(&key) || is_ole_part_path(part_id.as_str()) {
            validate_or_strip_ole(pkg, &part_id, &bytes, warnings);
        } else if av_keys.contains(&key) || is_av_extension(part_id.as_str()) {
            validate_or_strip_av(pkg, &part_id, &bytes, warnings);
        }
    }
}

#[cfg(test)]
pub(super) fn sanitize_image_or_svg(
    part_id: &PartId,
    content_type: Option<&str>,
    bytes: &[u8],
    out: &mut SanitizedEmbeddedArtifacts,
    cached_media_bytes: &mut usize,
    warnings: &mut Vec<ImportWarning>,
) {
    let mut skipped_predecode_count = 0usize;
    sanitize_image_or_svg_with_budget(
        part_id,
        content_type,
        bytes,
        out,
        cached_media_bytes,
        MAX_PREDECODED_MEDIA_BYTES,
        &mut skipped_predecode_count,
        warnings,
    );
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn sanitize_image_or_svg_with_budget(
    part_id: &PartId,
    content_type: Option<&str>,
    bytes: &[u8],
    out: &mut SanitizedEmbeddedArtifacts,
    cached_media_bytes: &mut usize,
    predecode_budget: usize,
    skipped_predecode_count: &mut usize,
    warnings: &mut Vec<ImportWarning>,
) {
    sanitize_image_or_svg_with_plan(
        part_id,
        content_type,
        bytes,
        out,
        cached_media_bytes,
        predecode_budget,
        RasterScalePlan::NATIVE,
        skipped_predecode_count,
        warnings,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sanitize_image_or_svg_with_plan(
    part_id: &PartId,
    content_type: Option<&str>,
    bytes: &[u8],
    out: &mut SanitizedEmbeddedArtifacts,
    cached_media_bytes: &mut usize,
    predecode_budget: usize,
    scale_plan: RasterScalePlan,
    skipped_predecode_count: &mut usize,
    warnings: &mut Vec<ImportWarning>,
) {
    if is_svg_part(part_id.as_str(), content_type, bytes) {
        let Some(probed) = probe_svg_dimensions(bytes) else {
            warnings.push(ImportWarning {
                kind: ImportWarningKind::UnreadablePart,
                part: Some(part_id.as_str().to_owned()),
                message:
                    "Embedded SVG failed offline validation and was replaced with a placeholder."
                        .to_owned(),
            });
            return;
        };
        match translate_svg_intrinsic(bytes) {
            Ok((width_px, height_px, commands)) => {
                if let Err(reason) = validate_predecoded_svg_commands(&commands) {
                    warnings.push(ImportWarning {
                        kind: ImportWarningKind::UnreadablePart,
                        part: Some(part_id.as_str().to_owned()),
                        message: format!(
                            "Embedded SVG failed predecoded command validation: {reason}"
                        ),
                    });
                    return;
                }
                out.preprobed_media.insert(
                    part_id.clone(),
                    ProbedMediaInfo::Svg {
                        width_pt: probed.width_pt,
                        height_pt: probed.height_pt,
                        external_refs_stripped: probed.rejected_external_refs,
                    },
                );
                if !try_insert_predecoded_with_budget(
                    out,
                    cached_media_bytes,
                    predecode_budget,
                    part_id,
                    PredecodedMediaEntry::Svg {
                        width_px,
                        height_px,
                        commands: Arc::from(commands),
                    },
                ) {
                    *skipped_predecode_count = skipped_predecode_count.saturating_add(1);
                }
                if probed.rejected_external_refs > 0 {
                    warnings.push(ImportWarning {
                        kind: ImportWarningKind::Repair,
                        part: Some(part_id.as_str().to_owned()),
                        message: format!(
                            "Blocked {} external URI reference(s) in embedded SVG.",
                            probed.rejected_external_refs
                        ),
                    });
                }
            }
            Err(err) => {
                warnings.push(ImportWarning {
                    kind: ImportWarningKind::UnreadablePart,
                    part: Some(part_id.as_str().to_owned()),
                    message: format!("Embedded SVG could not be translated safely: {err}"),
                });
            }
        }
        return;
    }

    let probed_dims = probe_raster_dimensions(bytes);
    let scale = if let Some((orig_w, orig_h)) = probed_dims {
        let scale = scale_plan.scale_for(orig_w, orig_h);
        let (tw, th) = scaled_raster_dimensions(orig_w, orig_h, scale);
        let est_bytes = usize::try_from(
            u64::from(tw)
                .saturating_mul(u64::from(th))
                .saturating_mul(4),
        )
        .unwrap_or(usize::MAX);
        if cached_media_bytes.saturating_add(est_bytes) > predecode_budget {
            let dpi = Some(probe_raster_dpi(bytes));
            out.preprobed_media.insert(
                part_id.clone(),
                ProbedMediaInfo::Raster {
                    width_px: orig_w,
                    height_px: orig_h,
                    dpi,
                },
            );
            *skipped_predecode_count = skipped_predecode_count.saturating_add(1);
            return;
        }
        scale
    } else {
        1.0
    };

    match decode_raster_image_scaled(bytes, scale) {
        Ok(raster) => {
            let dpi = Some(probe_raster_dpi(bytes));
            let (orig_w, orig_h) = probed_dims.unwrap_or((raster.width_px, raster.height_px));
            out.preprobed_media.insert(
                part_id.clone(),
                ProbedMediaInfo::Raster {
                    width_px: orig_w,
                    height_px: orig_h,
                    dpi,
                },
            );
            if !try_insert_predecoded_with_budget(
                out,
                cached_media_bytes,
                predecode_budget,
                part_id,
                PredecodedMediaEntry::Raster {
                    raster: Arc::new(raster),
                    dpi,
                },
            ) {
                *skipped_predecode_count = skipped_predecode_count.saturating_add(1);
            }
        }
        Err(err) => {
            warnings.push(ImportWarning {
                kind: ImportWarningKind::UnreadablePart,
                part: Some(part_id.as_str().to_owned()),
                message: format!("Embedded image could not be decoded safely: {err}"),
            });
        }
    }
}

pub(super) fn sanitize_embedded_font(
    part_id: &PartId,
    bytes: &[u8],
    family: Option<&str>,
    font_key: Option<&str>,
    validator: &mut FontRegistry,
    out: &mut SanitizedEmbeddedArtifacts,
    warnings: &mut Vec<ImportWarning>,
) {
    if bytes.len() > MAX_EMBEDDED_FONT_BYTES {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!(
                "Embedded font exceeds {MAX_EMBEDDED_FONT_BYTES} bytes and was ignored."
            ),
        });
        return;
    }

    let restored = if let Some(guid) = font_key {
        match deobfuscate_odttf(guid, bytes) {
            Ok(plain) => plain,
            Err(err) => {
                warnings.push(ImportWarning {
                    kind: ImportWarningKind::UnreadablePart,
                    part: Some(part_id.as_str().to_owned()),
                    message: format!("Embedded ODTTF font failed validation: {err}"),
                });
                return;
            }
        }
    } else if ends_with_ignore_ascii_case(part_id.as_str(), ".odttf") {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: "Embedded ODTTF font is missing w:fontKey GUID and was ignored.".to_owned(),
        });
        return;
    } else {
        bytes.to_vec()
    };

    if let Err(err) = validator.register_font_bytes(family, restored.clone(), 0) {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!("Embedded font SFNT validation failed: {err}"),
        });
        return;
    }

    out.validated_embedded_fonts.insert(
        part_id.clone(),
        ValidatedEmbeddedFont {
            family_name: family.map(ToOwned::to_owned),
            sfnt_bytes: restored,
        },
    );
}

pub(super) fn ole_extension_passthrough_reason(leaf: &str, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some("Embedded object payload is empty.".to_owned());
    }
    if bytes.len() > MAX_EMBEDDED_OBJECT_BYTES {
        return Some(format!(
            "Embedded object ({} bytes) exceeds {MAX_EMBEDDED_OBJECT_BYTES} byte limit.",
            bytes.len()
        ));
    }
    if has_executable_magic_bytes(bytes) {
        return Some(
            "Executable binary or script signature detected in embedded object.".to_owned(),
        );
    }
    let ext = leaf
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if EXECUTABLE_BLOCKLIST_EXTENSIONS.contains(&ext.as_str()) {
        return Some(format!(
            "executable or script extension `.{ext}` is blocked by security policy"
        ));
    }
    if PASSTHROUGH_OFFICE_OLE_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    validate_ole_filename_and_bytes(leaf, bytes)
        .err()
        .map(|e| e.to_string())
}

pub(super) fn validate_or_strip_ole(
    pkg: &mut OoxmlPackage,
    part_id: &PartId,
    bytes: &[u8],
    warnings: &mut Vec<ImportWarning>,
) {
    let leaf = part_id
        .as_str()
        .rsplit_once('/')
        .map_or(part_id.as_str(), |(_, f)| f);
    let invalid_reason = ole_extension_passthrough_reason(leaf, bytes);

    if let Some(reason) = invalid_reason {
        let _ = remove_part(pkg, part_id);
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!("Stripped unsafe embedded object `{leaf}`: {reason}"),
        });
    }
}

pub(super) fn validate_or_strip_av(
    pkg: &mut OoxmlPackage,
    part_id: &PartId,
    bytes: &[u8],
    warnings: &mut Vec<ImportWarning>,
) {
    let leaf = part_id
        .as_str()
        .rsplit_once('/')
        .map_or(part_id.as_str(), |(_, f)| f);
    if let Err(err) = validate_media_filename_and_bytes(leaf, bytes) {
        let _ = remove_part(pkg, part_id);
        warnings.push(ImportWarning {
            kind: ImportWarningKind::UnreadablePart,
            part: Some(part_id.as_str().to_owned()),
            message: format!("Stripped unsafe embedded audio/video `{leaf}`: {err}"),
        });
    }
}

pub(super) fn classify_relationship_targets(
    pkg: &OoxmlPackage,
) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let mut images = BTreeSet::new();
    let mut ole = BTreeSet::new();
    let mut av = BTreeSet::new();
    for rel in pkg.relationships().all() {
        if rel.target_mode != TargetMode::Internal {
            continue;
        }
        let Some(target) = &rel.resolved_target else {
            continue;
        };
        let key = part_name_key(target.as_str());
        if rel.rel_type == REL_TYPE_IMAGE {
            images.insert(key);
        } else if rel.rel_type == REL_TYPE_OLE_OBJECT || rel.rel_type == REL_TYPE_PACKAGE {
            ole.insert(key);
        } else if rel.rel_type == REL_TYPE_AUDIO
            || rel.rel_type == REL_TYPE_VIDEO
            || rel.rel_type == REL_TYPE_MEDIA
        {
            av.insert(key);
        }
    }
    (images, ole, av)
}

pub(super) fn collect_font_table_refs(pkg: &OoxmlPackage) -> BTreeMap<String, FontPartRef> {
    let mut refs = BTreeMap::new();
    let Ok(font_table_id) = PartId::new("word/fontTable.xml") else {
        return refs;
    };
    let Some(part) = pkg.part(&font_table_id) else {
        return refs;
    };
    for node in &part.root.children {
        let OoxmlNode::Element(font_el) = node else {
            continue;
        };
        if !font_el.is_wml("font") {
            continue;
        }
        let family = font_el.wml_attr("name").map(ToOwned::to_owned);
        collect_font_embeds_for_entry(pkg, &font_table_id, font_el, family.as_deref(), &mut refs);
    }
    refs
}

pub(super) fn collect_font_embeds_for_entry(
    pkg: &OoxmlPackage,
    font_table_id: &PartId,
    font_el: &OoxmlElement,
    family: Option<&str>,
    out: &mut BTreeMap<String, FontPartRef>,
) {
    const EMBED_TAGS: &[&str] = &[
        "embedRegular",
        "embedBold",
        "embedItalic",
        "embedBoldItalic",
    ];
    for child in &font_el.children {
        let OoxmlNode::Element(embed_el) = child else {
            continue;
        };
        if embed_el.namespace != XmlNamespace::Wml
            || !EMBED_TAGS.contains(&embed_el.local_name.as_ref())
        {
            continue;
        }
        let Some(rid) = embed_el.attr(&XmlNamespace::Rels, "id") else {
            continue;
        };
        let Some(rel) = pkg.relationships().find_by_id(Some(font_table_id), rid) else {
            continue;
        };
        if rel.target_mode != TargetMode::Internal {
            continue;
        }
        let Some(target) = &rel.resolved_target else {
            continue;
        };
        out.insert(
            part_name_key(target.as_str()),
            FontPartRef {
                family: family.map(ToOwned::to_owned),
                font_key: embed_el.wml_attr("fontKey").map(ToOwned::to_owned),
            },
        );
    }
}

fn ends_with_ignore_ascii_case(haystack: &str, suffix: &str) -> bool {
    haystack
        .len()
        .checked_sub(suffix.len())
        .and_then(|start| haystack.get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

pub(super) fn is_font_extension(path: &str) -> bool {
    [".odttf", ".ttf", ".otf", ".ttc"]
        .iter()
        .any(|ext| ends_with_ignore_ascii_case(path, ext))
}

pub(super) fn is_ole_part_path(path: &str) -> bool {
    part_name_key(path).starts_with("word/embeddings/")
}

pub(super) fn is_av_extension(path: &str) -> bool {
    [".mp4", ".webm", ".mp3", ".wav", ".ogg"]
        .iter()
        .any(|ext| ends_with_ignore_ascii_case(path, ext))
}

pub(super) fn is_image_part(part_id: &PartId, content_type: Option<&str>, bytes: &[u8]) -> bool {
    if content_type.is_some_and(|ct| starts_with_ignore_ascii_case(ct, "image/")) {
        return true;
    }
    const IMAGE_EXTS: &[&str] = &[
        ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp", ".tif", ".tiff", ".jxl", ".svg", ".wmf",
        ".emf",
    ];
    if IMAGE_EXTS
        .iter()
        .any(|ext| ends_with_ignore_ascii_case(part_id.as_str(), ext))
    {
        return true;
    }
    let is_tiff = bytes.starts_with(&[0x49, 0x49, 0x2A, 0x00])
        || bytes.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
        || bytes.starts_with(&[0x49, 0x49, 0x2B, 0x00])
        || bytes.starts_with(&[0x4D, 0x4D, 0x00, 0x2B]);
    let is_wmf = bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A])
        || (bytes.len() >= 18
            && (bytes[0..2] == [1, 0] || bytes[0..2] == [2, 0])
            && bytes[2..4] == [9, 0]
            && (bytes[4..6] == [0x00, 0x01] || bytes[4..6] == [0x00, 0x03]));
    let is_emf = bytes.len() >= 44 && bytes[0..4] == [1, 0, 0, 0] && bytes[40..44] == *b" EMF";
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xFF\xD8\xFF")
        || bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
        || is_tiff
        || is_wmf
        || is_emf
}

pub(super) fn is_svg_part(path: &str, content_type: Option<&str>, bytes: &[u8]) -> bool {
    if content_type.is_some_and(|ct| ct.eq_ignore_ascii_case("image/svg+xml")) {
        return true;
    }
    if ends_with_ignore_ascii_case(path, ".svg") {
        return true;
    }
    let prefix = &bytes[..bytes.len().min(512)];
    prefix.windows(4).any(|w| w == b"<svg")
}
