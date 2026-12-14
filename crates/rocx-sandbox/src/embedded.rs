//! Worker-side sanitization and pre-decoding of embedded images, SVGs, fonts, OLE, and media.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, PartId};
use rocx_fonts::{DiscoveryMode, FontRegistry, MAX_EMBEDDED_FONT_BYTES, deobfuscate_odttf};
use rocx_layout::{MediaProbeMap, ProbedMediaInfo, probe_raster_dpi, probe_svg_dimensions};
use rocx_paint_ir::{
    BrushStrokeStyle, DisplayCommand, MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS,
    MAX_IMAGE_DIMENSION_PX, MAX_LAYER_BLUR_RADIUS_PT, MAX_PAINT_COORD_PT,
    MAX_PAINT_STROKE_WIDTH_PT, MAX_PATTERN_TILE_DIM_PT, MAX_RASTER_PIXELS, PaintBrush,
    PaintGradientStop, PredecodedMediaCache, PredecodedMediaEntry, RasterImageData,
    decode_raster_image, kurbo, translate_svg_intrinsic,
};
use rocx_store::{
    EXECUTABLE_BLOCKLIST_EXTENSIONS, MAX_EMBEDDED_OBJECT_BYTES, OoxmlElement, OoxmlNode,
    OoxmlPackage, REL_TYPE_AUDIO, REL_TYPE_IMAGE, REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT,
    REL_TYPE_PACKAGE, REL_TYPE_VIDEO, TargetMode, XmlNamespace, has_executable_magic_bytes,
    part_name_key, remove_part, validate_media_filename_and_bytes, validate_ole_filename_and_bytes,
};

use crate::protocol::ValidatedEmbeddedFont;

const MAX_PREDECODED_MEDIA_BYTES: usize = 128 * 1024 * 1024;
const MAX_SVG_STATE_DEPTH: usize = 256;
const MAX_SVG_COMMANDS: usize = 100_000;

fn estimate_brush_bytes(brush: &PaintBrush) -> usize {
    match brush {
        PaintBrush::Solid(_) => 16,
        PaintBrush::LinearGradient { stops, .. } | PaintBrush::RadialGradient { stops, .. } => {
            96usize.saturating_add(stops.len().saturating_mul(16))
        }
        PaintBrush::Pattern { image, .. } => 96usize.saturating_add(image.rgba8.len()),
    }
}

fn estimate_stroke_style_bytes(style: &BrushStrokeStyle) -> usize {
    let dash_bytes = style
        .custom_dash
        .as_ref()
        .map_or(0, |(intervals, _)| intervals.len().saturating_mul(4));
    64usize
        .saturating_add(estimate_brush_bytes(&style.brush))
        .saturating_add(dash_bytes)
}

fn estimate_command_bytes(cmd: &DisplayCommand) -> usize {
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

fn estimate_predecoded_entry_bytes(entry: &PredecodedMediaEntry) -> usize {
    match entry {
        PredecodedMediaEntry::Raster { raster, .. } => raster.rgba8.len(),
        PredecodedMediaEntry::Svg { commands, .. } => commands
            .iter()
            .map(estimate_command_bytes)
            .fold(0usize, usize::saturating_add),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SvgStackKind {
    Clip,
    Transform,
    Opacity,
    Layer,
}

fn validate_svg_coord(v: f64) -> Result<(), String> {
    if v.is_finite() && v.abs() <= MAX_PAINT_COORD_PT {
        Ok(())
    } else {
        Err(format!("SVG coordinate {v} outside finite bounds"))
    }
}

fn validate_svg_point(pt: kurbo::Point) -> Result<(), String> {
    validate_svg_coord(pt.x)?;
    validate_svg_coord(pt.y)
}

fn validate_svg_rect(rect: kurbo::Rect) -> Result<(), String> {
    validate_svg_coord(rect.x0)?;
    validate_svg_coord(rect.y0)?;
    validate_svg_coord(rect.x1)?;
    validate_svg_coord(rect.y1)
}

fn validate_svg_affine(affine: kurbo::Affine) -> Result<(), String> {
    for c in affine.as_coeffs() {
        validate_svg_coord(c)?;
    }
    Ok(())
}

fn validate_svg_path(path: &kurbo::BezPath) -> Result<(), String> {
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

fn validate_svg_stroke_width(width_pt: f64) -> Result<(), String> {
    if width_pt.is_finite() && width_pt > 0.0 && width_pt <= MAX_PAINT_STROKE_WIDTH_PT {
        Ok(())
    } else {
        Err(format!("SVG stroke width {width_pt} out of bounds"))
    }
}

fn validate_raster_data(image: &RasterImageData) -> Result<(), String> {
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

fn validate_brush_stops(stops: &[PaintGradientStop]) -> Result<(), String> {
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

fn validate_svg_brush(brush: &PaintBrush) -> Result<(), String> {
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

fn validate_svg_stroke_style(style: &BrushStrokeStyle) -> Result<(), String> {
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

fn push_svg_stack(stack: &mut Vec<SvgStackKind>, kind: SvgStackKind) -> Result<(), String> {
    if stack.len() >= MAX_SVG_STATE_DEPTH {
        return Err(format!(
            "predecoded SVG state depth exceeded {MAX_SVG_STATE_DEPTH}"
        ));
    }
    stack.push(kind);
    Ok(())
}

fn pop_svg_stack(stack: &mut Vec<SvgStackKind>, expected: SvgStackKind) -> Result<(), String> {
    if stack.pop() != Some(expected) {
        return Err(format!("unbalanced SVG pop for {expected:?}"));
    }
    Ok(())
}

fn validate_svg_command_step(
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

fn try_insert_predecoded(
    out: &mut SanitizedEmbeddedArtifacts,
    cached_bytes: &mut usize,
    part_id: &PartId,
    entry: PredecodedMediaEntry,
) {
    let entry_bytes = estimate_predecoded_entry_bytes(&entry);
    let next_total = cached_bytes.saturating_add(entry_bytes);
    if next_total <= MAX_PREDECODED_MEDIA_BYTES {
        *cached_bytes = next_total;
        out.predecoded_media.insert(part_id.clone(), entry);
    }
}

/// Sanitized embedded artifacts produced inside the isolated sandbox worker.
#[derive(Debug, Default)]
pub struct SanitizedEmbeddedArtifacts {
    /// Pre-decoded raster images and pre-translated SVG display commands.
    pub predecoded_media: PredecodedMediaCache,
    /// Pre-probed natural dimensions for layout.
    pub preprobed_media: MediaProbeMap,
    /// De-obfuscated and SFNT-validated embedded font faces.
    pub validated_embedded_fonts: BTreeMap<PartId, ValidatedEmbeddedFont>,
}

struct FontPartRef {
    family: Option<String>,
    font_key: Option<String>,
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
            sanitize_image_or_svg(
                part_id,
                ct.as_deref(),
                bytes,
                &mut out,
                &mut cached_media_bytes,
                warnings,
            );
        }
    }

    out
}

fn strip_executable_parts(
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

fn sanitize_image_or_svg(
    part_id: &PartId,
    content_type: Option<&str>,
    bytes: &[u8],
    out: &mut SanitizedEmbeddedArtifacts,
    cached_media_bytes: &mut usize,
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
                try_insert_predecoded(
                    out,
                    cached_media_bytes,
                    part_id,
                    PredecodedMediaEntry::Svg {
                        width_px,
                        height_px,
                        commands: Arc::from(commands),
                    },
                );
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

    match decode_raster_image(bytes) {
        Ok(raster) => {
            let dpi = Some(probe_raster_dpi(bytes));
            out.preprobed_media.insert(
                part_id.clone(),
                ProbedMediaInfo::Raster {
                    width_px: raster.width_px,
                    height_px: raster.height_px,
                    dpi,
                },
            );
            try_insert_predecoded(
                out,
                cached_media_bytes,
                part_id,
                PredecodedMediaEntry::Raster {
                    raster: Arc::new(raster),
                    dpi,
                },
            );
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

fn sanitize_embedded_font(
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
    } else if part_id.as_str().to_ascii_lowercase().ends_with(".odttf") {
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

const PASSTHROUGH_OFFICE_OLE_EXTENSIONS: &[&str] = &[
    "bin", "doc", "docm", "dot", "dotx", "dotm", "xls", "xlsb", "xlsm", "xlt", "xltx", "xltm",
    "ppt", "pptm", "pps", "ppsx", "ppsm", "pot", "potx", "potm", "sldx", "sldm", "vsd", "vsdx",
    "msg", "ods", "odp", "emf", "wmf",
];

fn ole_extension_passthrough_reason(leaf: &str, bytes: &[u8]) -> Option<String> {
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
        return Some("Executable binary or script signature detected in embedded object.".to_owned());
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

fn validate_or_strip_ole(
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

fn validate_or_strip_av(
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

fn classify_relationship_targets(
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

fn collect_font_table_refs(pkg: &OoxmlPackage) -> BTreeMap<String, FontPartRef> {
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

fn collect_font_embeds_for_entry(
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

fn is_font_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".odttf")
        || lower.ends_with(".ttf")
        || lower.ends_with(".otf")
        || lower.ends_with(".ttc")
}

fn is_ole_part_path(path: &str) -> bool {
    part_name_key(path).starts_with("word/embeddings/")
}

fn is_av_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".mp4")
        || lower.ends_with(".webm")
        || lower.ends_with(".mp3")
        || lower.ends_with(".wav")
        || lower.ends_with(".ogg")
}

fn is_image_part(part_id: &PartId, content_type: Option<&str>, bytes: &[u8]) -> bool {
    if let Some(ct) = content_type
        && ct.to_ascii_lowercase().starts_with("image/")
    {
        return true;
    }
    let lower = part_id.as_str().to_ascii_lowercase();
    if lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".bmp")
        || lower.ends_with(".webp")
        || lower.ends_with(".tif")
        || lower.ends_with(".tiff")
        || lower.ends_with(".jxl")
        || lower.ends_with(".svg")
        || lower.ends_with(".wmf")
        || lower.ends_with(".emf")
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
    let is_emf = bytes.len() >= 44
        && bytes[0..4] == [1, 0, 0, 0]
        && bytes[40..44] == *b" EMF";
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

fn is_svg_part(path: &str, content_type: Option<&str>, bytes: &[u8]) -> bool {
    if content_type.is_some_and(|ct| ct.eq_ignore_ascii_case("image/svg+xml")) {
        return true;
    }
    if path.to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    prefix.contains("<svg")
}

#[cfg(test)]
mod tests {
    use rocx_contracts::PartId;

    use super::is_image_part;

    #[test]
    fn is_image_part_recognizes_jxl_extensions_mime_and_magic() {
        let jxl_part = PartId::new("word/media/pic1.jxl").expect("part id");
        let bin_part = PartId::new("word/media/pic1.bin").expect("part id");

        assert!(is_image_part(&jxl_part, None, &[]));
        assert!(is_image_part(&bin_part, Some("image/jxl"), &[]));
        assert!(is_image_part(&bin_part, None, &[0xFF, 0x0A, 0x01]));
        assert!(is_image_part(
            &bin_part,
            None,
            &[
                0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
            ]
        ));
        assert!(!is_image_part(&bin_part, None, b"NOTJXL"));
    }

    #[test]
    fn preserves_inert_office_ole_extensions_and_blocks_executables() {
        for ext in [
            "xls", "xlsb", "xlsm", "doc", "docm", "ppt", "pptm", "sldx", "sldm", "bin",
        ] {
            let name = format!("Microsoft_Office_1.{ext}");
            assert!(
                super::ole_extension_passthrough_reason(&name, b"PK\x03\x04inert").is_none(),
                "expected .{ext} to pass through"
            );
        }

        assert!(super::ole_extension_passthrough_reason("payload.exe", b"inert").is_some());
        assert!(super::ole_extension_passthrough_reason("script.ps1", b"inert").is_some());
        assert!(super::ole_extension_passthrough_reason("chart.xlsm", b"MZ\x90\x00").is_some());
        assert!(super::ole_extension_passthrough_reason("ole.bin", b"\x7fELF").is_some());
        assert!(super::ole_extension_passthrough_reason("shebang.xls", b"#!/bin/sh").is_some());
        assert!(super::ole_extension_passthrough_reason("empty.xls", b"").is_some());
    }

    #[test]
    fn predecoded_media_cache_tracks_raster_and_svg_bytes_and_enforces_cap() {
        use std::sync::Arc;
        use rocx_paint_ir::{DisplayCommand, PredecodedMediaEntry, RasterImageData, kurbo};

        let small_raster = Arc::new(RasterImageData {
            id: 1,
            width_px: 4,
            height_px: 4,
            rgba8: Arc::from(vec![0u8; 64]),
        });
        let svg_entry = PredecodedMediaEntry::Svg {
            width_px: 100.0,
            height_px: 100.0,
            commands: Arc::from(vec![
                DisplayCommand::PopOpacity,
                DisplayCommand::DrawImage {
                    rect: kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
                    image: Arc::clone(&small_raster),
                    opacity: 1.0,
                },
            ]),
        };
        assert_eq!(super::estimate_predecoded_entry_bytes(&svg_entry), 128 + 128 + 64);

        let large_chunk = Arc::new(RasterImageData {
            id: 2,
            width_px: 1,
            height_px: 1,
            rgba8: Arc::from(vec![0u8; super::MAX_PREDECODED_MEDIA_BYTES - 32]),
        });
        let mut artifacts = super::SanitizedEmbeddedArtifacts::default();
        let mut used = 0usize;
        let p1 = PartId::new("word/media/image1.png").expect("p1");
        let p2 = PartId::new("word/media/image2.svg").expect("p2");

        super::try_insert_predecoded(
            &mut artifacts,
            &mut used,
            &p1,
            PredecodedMediaEntry::Raster {
                raster: large_chunk,
                dpi: None,
            },
        );
        assert!(artifacts.predecoded_media.contains_key(&p1));

        // Adding the SVG (64 + 256 = 320 bytes) would exceed MAX_PREDECODED_MEDIA_BYTES.
        super::try_insert_predecoded(&mut artifacts, &mut used, &p2, svg_entry);
        assert!(!artifacts.predecoded_media.contains_key(&p2));
    }

    #[test]
    fn estimate_and_validate_predecoded_svg_enforce_bounds_and_reject_hostile_commands() {
        use std::sync::Arc;

        use rocx_paint_ir::{
            BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
            DisplayCommand, LayerBlendMode, MAX_BRUSH_STOPS, MAX_LAYER_BLUR_RADIUS_PT,
            MAX_PATTERN_TILE_DIM_PT, PaintBrush, PaintFillRule, PaintGradientStop, PositionedGlyph,
            PredecodedMediaCache, PredecodedMediaEntry, RasterImageData, Rgba8, StrokeCap,
            StrokeDash, StrokeJoin, StrokedGlyphRun, kurbo,
        };

        let tile_img = Arc::new(RasterImageData {
            id: 7,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from(vec![255_u8; 16]),
        });
        let mut rect_path = kurbo::BezPath::new();
        rect_path.move_to((0.0, 0.0));
        rect_path.line_to((40.0, 0.0));
        rect_path.line_to((40.0, 40.0));
        rect_path.close_path();

        let valid_cmds = vec![
            DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::EvenOdd,
            })),
            DisplayCommand::PushLayer {
                blend_mode: LayerBlendMode::Multiply,
                opacity: 0.75,
                blur_radius_pt: 8.0,
            },
            DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::NonZero,
                brush: PaintBrush::LinearGradient {
                    start: kurbo::Point::new(0.0, 0.0),
                    end: kurbo::Point::new(40.0, 0.0),
                    spread: BrushSpread::Pad,
                    stops: vec![
                        PaintGradientStop {
                            offset: 0.0,
                            color: Rgba8::BLACK,
                        },
                        PaintGradientStop {
                            offset: 1.0,
                            color: Rgba8::WHITE,
                        },
                    ],
                    transform: kurbo::Affine::IDENTITY,
                },
            })),
            DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
                path: rect_path.clone(),
                style: BrushStrokeStyle {
                    brush: PaintBrush::Pattern {
                        image: Arc::clone(&tile_img),
                        tile_width_pt: 8.0,
                        tile_height_pt: 8.0,
                        opacity: 1.0,
                        transform: kurbo::Affine::IDENTITY,
                    },
                    width_pt: 2.0,
                    miter_limit: 4.0,
                    cap: StrokeCap::Round,
                    join: StrokeJoin::Round,
                    dash: StrokeDash::Solid,
                    custom_dash: Some((vec![3.0, 1.5], 0.0)),
                },
            })),
            DisplayCommand::PopLayer,
            DisplayCommand::PopClip,
        ];
        assert!(super::validate_predecoded_svg_commands(&valid_cmds).is_ok());

        let svg_entry = PredecodedMediaEntry::Svg {
            width_px: 40.0,
            height_px: 40.0,
            commands: Arc::from(valid_cmds),
        };
        let estimated = super::estimate_predecoded_entry_bytes(&svg_entry);
        assert!(estimated > 900);

        let mut valid_cache = PredecodedMediaCache::new();
        valid_cache.insert(PartId::new("word/media/ok.svg").expect("ok"), svg_entry);
        assert!(super::validate_predecoded_media_cache(&valid_cache).is_ok());

        // Reject excessive brush stops (> MAX_BRUSH_STOPS).
        let bad_stops = vec![
            PaintGradientStop {
                offset: 0.5,
                color: Rgba8::BLACK,
            };
            MAX_BRUSH_STOPS + 1
        ];
        assert!(super::validate_predecoded_svg_commands(&[
            DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::NonZero,
                brush: PaintBrush::LinearGradient {
                    start: kurbo::Point::new(0.0, 0.0),
                    end: kurbo::Point::new(10.0, 0.0),
                    spread: BrushSpread::Pad,
                    stops: bad_stops,
                    transform: kurbo::Affine::IDENTITY,
                },
            }))
        ])
        .is_err());

        // Reject excessive blur radius (> MAX_LAYER_BLUR_RADIUS_PT).
        assert!(super::validate_predecoded_svg_commands(&[
            DisplayCommand::PushLayer {
                blend_mode: LayerBlendMode::Normal,
                opacity: 1.0,
                blur_radius_pt: MAX_LAYER_BLUR_RADIUS_PT + 1.0,
            },
            DisplayCommand::PopLayer,
        ])
        .is_err());

        // Reject oversized pattern tile.
        assert!(super::validate_predecoded_svg_commands(&[
            DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::NonZero,
                brush: PaintBrush::Pattern {
                    image: tile_img,
                    tile_width_pt: MAX_PATTERN_TILE_DIM_PT + 1.0,
                    tile_height_pt: 8.0,
                    opacity: 1.0,
                    transform: kurbo::Affine::IDENTITY,
                },
            }))
        ])
        .is_err());

        // Reject extreme coordinates, unbalanced push/pop, and disallowed glyph/squiggle variants.
        let mut extreme = kurbo::BezPath::new();
        extreme.move_to((1e9, 0.0));
        assert!(super::validate_predecoded_svg_commands(&[DisplayCommand::FillPath {
            path: extreme,
            color: Rgba8::BLACK,
        }])
        .is_err());

        assert!(super::validate_predecoded_svg_commands(&[
            DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
                path: rect_path,
                fill_rule: PaintFillRule::NonZero,
            })),
        ])
        .is_err());

        assert!(super::validate_predecoded_svg_commands(&[
            DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
                font_key: 1,
                size_pt: 12.0,
                synthesis_flags: 0,
                variations: Vec::new(),
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 0.0,
                    y: 0.0,
                }],
                stroke: BrushStrokeStyle::default(),
            }))
        ])
        .is_err());

        assert!(super::validate_predecoded_svg_commands(&[
            DisplayCommand::SpellSquiggle {
                start_x: 0.0,
                end_x: 10.0,
                baseline_y: 5.0,
                color: Rgba8::BLACK,
            }
        ])
        .is_err());
    }

    fn minimal_rgba_tiff_4x4() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x49, 0x49, 0x2A, 0x00]); // II + 42
        out.extend_from_slice(&8_u32.to_le_bytes()); // IFD0 offset
        let bps_offset = 134_u32; // 8 + 2 + 10*12 + 4
        let px_offset = 142_u32; // bps_offset + 8
        out.extend_from_slice(&10_u16.to_le_bytes());
        let push_ifd = |buf: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val: u32| {
            buf.extend_from_slice(&tag.to_le_bytes());
            buf.extend_from_slice(&ty.to_le_bytes());
            buf.extend_from_slice(&count.to_le_bytes());
            buf.extend_from_slice(&val.to_le_bytes());
        };
        push_ifd(&mut out, 256, 4, 1, 4); // ImageWidth
        push_ifd(&mut out, 257, 4, 1, 4); // ImageLength
        push_ifd(&mut out, 258, 3, 4, bps_offset); // BitsPerSample
        push_ifd(&mut out, 259, 3, 1, 1); // Compression = None
        push_ifd(&mut out, 262, 3, 1, 2); // PhotometricInterpretation = RGB
        push_ifd(&mut out, 273, 4, 1, px_offset); // StripOffsets
        push_ifd(&mut out, 277, 3, 1, 4); // SamplesPerPixel
        push_ifd(&mut out, 278, 4, 1, 4); // RowsPerStrip
        push_ifd(&mut out, 279, 4, 1, 64); // StripByteCounts
        push_ifd(&mut out, 338, 3, 1, 2); // ExtraSamples = Unassociated alpha
        out.extend_from_slice(&0_u32.to_le_bytes()); // Next IFD = 0
        for _ in 0..4 {
            out.extend_from_slice(&8_u16.to_le_bytes());
        }
        for _ in 0..16 {
            out.extend_from_slice(&[20, 140, 220, 255]);
        }
        out
    }

    #[test]
    fn sanitize_handles_tiff_bounds_and_native_svg_brushes() {
        use rocx_paint_ir::{DisplayCommand, PredecodedMediaEntry};

        let part_tif = PartId::new("word/media/sample.tiff").expect("part");
        let part_bin = PartId::new("word/media/raw.bin").expect("part");
        assert!(is_image_part(&part_tif, None, &[]));
        assert!(is_image_part(&part_bin, Some("image/tiff"), &[]));
        assert!(is_image_part(&part_bin, None, &[0x49, 0x49, 0x2A, 0x00, 8, 0, 0, 0]));
        assert!(is_image_part(&part_bin, None, &[0x4D, 0x4D, 0x00, 0x2A, 0, 8, 0, 0]));

        let tiff_bytes = minimal_rgba_tiff_4x4();
        let mut out = super::SanitizedEmbeddedArtifacts::default();
        let mut cached = 0usize;
        let mut warnings = Vec::new();
        super::sanitize_image_or_svg(
            &part_tif,
            Some("image/tiff"),
            &tiff_bytes,
            &mut out,
            &mut cached,
            &mut warnings,
        );
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(matches!(
            out.predecoded_media.get(&part_tif),
            Some(PredecodedMediaEntry::Raster { raster, .. }) if raster.width_px == 4 && raster.height_px == 4
        ));

        // Truncated TIFF emits warning without panicking or populating cache.
        let mut bad_out = super::SanitizedEmbeddedArtifacts::default();
        let mut bad_cached = 0usize;
        let mut bad_warnings = Vec::new();
        super::sanitize_image_or_svg(
            &part_tif,
            Some("image/tiff"),
            &[0x49, 0x49, 0x2A, 0x00, 8, 0],
            &mut bad_out,
            &mut bad_cached,
            &mut bad_warnings,
        );
        assert_eq!(bad_warnings.len(), 1);
        assert!(bad_out.predecoded_media.is_empty());

        // SVG with linearGradient, radialGradient, pattern, and sibling clipPath passes IPC validation.
        let svg_part = PartId::new("word/media/rich.svg").expect("svg part");
        let rich_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80">
            <defs>
                <linearGradient id="lg" x1="0" y1="0" x2="80" y2="0" gradientUnits="userSpaceOnUse">
                    <stop offset="0%" stop-color="#ff0000"/>
                    <stop offset="100%" stop-color="#0000ff"/>
                </linearGradient>
                <radialGradient id="rg" cx="40" cy="40" r="20" gradientUnits="userSpaceOnUse">
                    <stop offset="0%" stop-color="#ffffff"/>
                    <stop offset="100%" stop-color="#00aa00"/>
                </radialGradient>
                <pattern id="pat" width="8" height="8" patternUnits="userSpaceOnUse">
                    <rect width="4" height="4" fill="#222222"/>
                </pattern>
                <clipPath id="cp">
                    <rect x="0" y="0" width="50" height="50"/>
                    <rect x="30" y="0" width="50" height="50"/>
                </clipPath>
            </defs>
            <g clip-path="url(#cp)">
                <rect x="0" y="0" width="80" height="40" fill="url(#lg)"/>
                <circle cx="40" cy="55" r="18" fill="url(#rg)" stroke="url(#lg)" stroke-width="2"/>
                <rect x="0" y="40" width="30" height="30" fill="url(#pat)"/>
            </g>
        </svg>"##;
        let mut svg_out = super::SanitizedEmbeddedArtifacts::default();
        let mut svg_cached = 0usize;
        let mut svg_warnings = Vec::new();
        super::sanitize_image_or_svg(
            &svg_part,
            Some("image/svg+xml"),
            rich_svg,
            &mut svg_out,
            &mut svg_cached,
            &mut svg_warnings,
        );
        assert!(svg_warnings.is_empty(), "unexpected svg warnings: {svg_warnings:?}");
        assert!(matches!(
            svg_out.predecoded_media.get(&svg_part),
            Some(PredecodedMediaEntry::Svg { commands, .. }) if commands.iter().any(|c| matches!(c, DisplayCommand::FillPathBrush(_)))
        ));
    }
}
