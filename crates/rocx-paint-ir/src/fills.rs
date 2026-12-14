#![forbid(unsafe_code)]

//! Deterministic CPU rasterizers for gradients, OOXML/VML pattern fills, and
//! page background bitmaps. Outputs bounded [`RasterImageData`] payloads so
//! desktop (`rocx-render`), print (`rocx-print`), and PDF (`rocx-io`) stay
//! bit-identical without expanding `DisplayCommand`.

use std::sync::Arc;

use kurbo::{Affine, PathEl, Point, Rect, Shape as _};
use rocx_layout::{GradientStop, RgbColor, ShadingPattern, ShadingPatternSpec};

use crate::{
    BrushSpread, MAX_BRUSH_STOPS, PaintBrush, PaintGradientStop, RasterImageData, Rgba8,
};

const MAX_FILL_RASTER_DIM_PX: u32 = 1024;
const FILL_PIXELS_PER_PT: f64 = 2.0;

fn fnv1a_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x0100_0000_01b3;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h
}

fn fill_id_hash(tag: u8, w_px: u32, h_px: u32, extra: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    h = fnv1a_bytes(h, &[tag]);
    h = fnv1a_bytes(h, &w_px.to_le_bytes());
    h = fnv1a_bytes(h, &h_px.to_le_bytes());
    h = fnv1a_bytes(h, extra);
    if h == 0 { 1 } else { h }
}

pub(crate) fn target_raster_dims(width_pt: f64, height_pt: f64) -> Option<(u32, u32)> {
    if !width_pt.is_finite() || !height_pt.is_finite() || width_pt <= 0.1 || height_pt <= 0.1 {
        return None;
    }
    let scale = (FILL_PIXELS_PER_PT)
        .min(f64::from(MAX_FILL_RASTER_DIM_PX) / width_pt)
        .min(f64::from(MAX_FILL_RASTER_DIM_PX) / height_pt);
    let w_px = ((width_pt * scale).round() as u32).clamp(2, MAX_FILL_RASTER_DIM_PX);
    let h_px = ((height_pt * scale).round() as u32).clamp(2, MAX_FILL_RASTER_DIM_PX);
    Some((w_px, h_px))
}

#[inline]
fn to_rgba8(rgb: RgbColor, alpha: f32) -> [u8; 4] {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    [rgb.r, rgb.g, rgb.b, a]
}

fn convert_gradient_stops(stops: &[GradientStop]) -> Vec<PaintGradientStop> {
    let mut converted: Vec<PaintGradientStop> = stops
        .iter()
        .take(MAX_BRUSH_STOPS)
        .filter(|st| st.pos.is_finite() && st.alpha.is_finite())
        .map(|st| {
            let rgba = to_rgba8(st.color, st.alpha);
            PaintGradientStop {
                offset: (st.pos as f32).clamp(0.0, 1.0),
                color: Rgba8::rgba(rgba[0], rgba[1], rgba[2], rgba[3]),
            }
        })
        .collect();
    converted.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    converted
}

pub(crate) fn build_linear_gradient_brush(
    rect: Rect,
    angle_deg: f64,
    vml_angle: bool,
    stops: &[GradientStop],
) -> Option<PaintBrush> {
    if !rect.width().is_finite()
        || !rect.height().is_finite()
        || rect.width() <= 0.0
        || rect.height() <= 0.0
        || !angle_deg.is_finite()
    {
        return None;
    }
    let converted = convert_gradient_stops(stops);
    if converted.is_empty() {
        return None;
    }
    let rad = angle_deg.to_radians();
    let (dx, dy) = if vml_angle {
        (-rad.sin(), rad.cos())
    } else {
        (rad.cos(), rad.sin())
    };
    let half_span = (0.5 * (rect.width() * dx.abs() + rect.height() * dy.abs())).max(1e-6);
    let cx = 0.5 * (rect.x0 + rect.x1);
    let cy = 0.5 * (rect.y0 + rect.y1);
    let start = Point::new(cx - dx * half_span, cy - dy * half_span);
    let end = Point::new(cx + dx * half_span, cy + dy * half_span);
    Some(PaintBrush::LinearGradient {
        start,
        end,
        spread: BrushSpread::Pad,
        stops: converted,
        transform: Affine::IDENTITY,
    })
}

pub(crate) fn build_radial_gradient_brush(
    rect: Rect,
    center_x: f64,
    center_y: f64,
    stops: &[GradientStop],
) -> Option<PaintBrush> {
    if !rect.width().is_finite()
        || !rect.height().is_finite()
        || rect.width() <= 0.0
        || rect.height() <= 0.0
        || !center_x.is_finite()
        || !center_y.is_finite()
    {
        return None;
    }
    let converted = convert_gradient_stops(stops);
    if converted.is_empty() {
        return None;
    }
    let cx = center_x.clamp(0.0, 1.0);
    let cy = center_y.clamp(0.0, 1.0);
    let corner_dist = |x: f64, y: f64| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    let max_r = corner_dist(0.0, 0.0)
        .max(corner_dist(1.0, 0.0))
        .max(corner_dist(0.0, 1.0))
        .max(corner_dist(1.0, 1.0))
        .max(1e-6);
    let px = rect.x0 + cx * rect.width();
    let py = rect.y0 + cy * rect.height();
    let transform =
        Affine::translate((px, py)) * Affine::scale_non_uniform(rect.width(), rect.height());
    Some(PaintBrush::RadialGradient {
        center0: Point::ZERO,
        radius0: 0.0,
        center1: Point::ZERO,
        radius1: max_r as f32,
        spread: BrushSpread::Pad,
        stops: converted,
        transform,
    })
}

pub(crate) fn build_ooxml_pattern_brush(
    preset: &str,
    fg: Rgba8,
    bg: Rgba8,
    origin: Point,
) -> PaintBrush {
    let mut extra = Vec::with_capacity(preset.len() + 8);
    extra.extend_from_slice(preset.as_bytes());
    extra.extend_from_slice(&[fg.r, fg.g, fg.b, fg.a, bg.r, bg.g, bg.b, bg.a]);
    let id = fill_id_hash(0x25, 8, 8, &extra);

    let tile_rows = pattern_tile_8x8(preset);
    let mut rgba = vec![0_u8; 8 * 8 * 4];
    for (py, &row_bits) in tile_rows.iter().enumerate() {
        for px in 0..8usize {
            let bit = (row_bits >> (7 - px)) & 1;
            let c = if bit != 0 { fg } else { bg };
            let dst = (py * 8 + px) * 4;
            rgba[dst..dst + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }
    let image = Arc::new(RasterImageData {
        id,
        width_px: 8,
        height_px: 8,
        rgba8: Arc::from(rgba),
    });
    PaintBrush::Pattern {
        image,
        tile_width_pt: 4.0,
        tile_height_pt: 4.0,
        opacity: 1.0,
        transform: Affine::translate((origin.x, origin.y)),
    }
}

pub(crate) fn build_wml_shading_pattern_brush(
    spec: ShadingPatternSpec,
    fg: Rgba8,
    bg: Rgba8,
    origin: Point,
) -> PaintBrush {
    build_ooxml_pattern_brush(wml_shading_preset(spec.pattern), fg, bg, origin)
}

pub(crate) fn build_vml_pattern_brush(
    tile: &RasterImageData,
    fg: Rgba8,
    bg: Rgba8,
    origin: Point,
) -> Option<PaintBrush> {
    let tw = tile.width_px.max(1) as usize;
    let th = tile.height_px.max(1) as usize;
    if tile.width_px == 0 || tile.height_px == 0 || tile.rgba8.len() < tw * th * 4 {
        return None;
    }
    let remapped = remap_vml_tile_pixels(tile, tw * th, fg, bg)?;
    let mut extra = Vec::with_capacity(16);
    extra.extend_from_slice(&tile.id.to_le_bytes());
    extra.extend_from_slice(&[fg.r, fg.g, fg.b, fg.a, bg.r, bg.g, bg.b, bg.a]);
    let id = fill_id_hash(0x23, tile.width_px, tile.height_px, &extra);
    let image = Arc::new(RasterImageData {
        id,
        width_px: tile.width_px,
        height_px: tile.height_px,
        rgba8: Arc::from(remapped),
    });
    Some(PaintBrush::Pattern {
        image,
        tile_width_pt: f64::from(tile.width_px) * 0.75,
        tile_height_pt: f64::from(tile.height_px) * 0.75,
        opacity: 1.0,
        transform: Affine::translate((origin.x, origin.y)),
    })
}

pub(crate) fn build_tile_image_brush(
    tile: &Arc<RasterImageData>,
    opacity: f32,
    origin: Point,
) -> Option<PaintBrush> {
    let tw = tile.width_px as usize;
    let th = tile.height_px as usize;
    if tile.width_px == 0
        || tile.height_px == 0
        || tile.rgba8.len() != tw.saturating_mul(th).saturating_mul(4)
    {
        return None;
    }
    let alpha = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        return None;
    };
    Some(PaintBrush::Pattern {
        image: Arc::clone(tile),
        tile_width_pt: f64::from(tile.width_px) * 0.5,
        tile_height_pt: f64::from(tile.height_px) * 0.5,
        opacity: alpha,
        transform: Affine::translate((origin.x, origin.y)),
    })
}

fn remap_vml_tile_pixels(
    tile: &RasterImageData,
    pixel_count: usize,
    fg: Rgba8,
    bg: Rgba8,
) -> Option<Vec<u8>> {
    // Word VML `type="pattern"` treats white/light bits (1) as foreground (`fillcolor`)
    // and black/dark bits (0) as background (`color2`).
    let mut remapped_tile = vec![0_u8; pixel_count * 4];
    let mut has_fg = false;
    let mut has_bg = false;
    for i in 0..pixel_count {
        let p = &tile.rgba8[i * 4..i * 4 + 4];
        let luma = (u16::from(p[0]) * 77 + u16::from(p[1]) * 150 + u16::from(p[2]) * 29) >> 8;
        let is_fg = luma >= 128 && p[3] >= 128;
        if is_fg {
            has_fg = true;
            remapped_tile[i * 4..i * 4 + 4].copy_from_slice(&[fg.r, fg.g, fg.b, fg.a]);
        } else {
            has_bg = true;
            remapped_tile[i * 4..i * 4 + 4].copy_from_slice(&[bg.r, bg.g, bg.b, bg.a]);
        }
    }
    (has_fg || has_bg).then_some(remapped_tile)
}

const fn wml_shading_preset(pattern: ShadingPattern) -> &'static str {
    match pattern {
        ShadingPattern::HorzStripe => "horz",
        ShadingPattern::VertStripe => "vert",
        ShadingPattern::DiagStripe => "upDiag",
        ShadingPattern::ReverseDiagStripe => "dnDiag",
        ShadingPattern::HorzCross => "cross",
        ShadingPattern::DiagCross => "diagCross",
        ShadingPattern::ThinHorzStripe => "ltHorz",
        ShadingPattern::ThinVertStripe => "ltVert",
        ShadingPattern::ThinDiagStripe => "ltUpDiag",
        ShadingPattern::ThinReverseDiagStripe => "ltDnDiag",
        ShadingPattern::ThinHorzCross => "smGrid",
        ShadingPattern::ThinDiagCross => "openDmnd",
    }
}

fn sample_stops(stops: &[GradientStop], t_raw: f64) -> [u8; 4] {
    if stops.is_empty() {
        return [0, 0, 0, 255];
    }
    let t = t_raw.clamp(0.0, 1.0);
    if t <= stops[0].pos || stops.len() == 1 {
        return to_rgba8(stops[0].color, stops[0].alpha);
    }
    let last = &stops[stops.len() - 1];
    if t >= last.pos {
        return to_rgba8(last.color, last.alpha);
    }
    for win in stops.windows(2) {
        let a = &win[0];
        let b = &win[1];
        if t <= b.pos {
            let span = (b.pos - a.pos).max(1e-9);
            let f = ((t - a.pos) / span).clamp(0.0, 1.0);
            let lerp = |u: u8, v: u8| -> u8 {
                (f64::from(u) * (1.0 - f) + f64::from(v) * f)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            let alpha = f64::from(a.alpha) * (1.0 - f) + f64::from(b.alpha) * f;
            return [
                lerp(a.color.r, b.color.r),
                lerp(a.color.g, b.color.g),
                lerp(a.color.b, b.color.b),
                (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
            ];
        }
    }
    to_rgba8(last.color, last.alpha)
}

fn local_clip_mask_contains(mask: Option<&kurbo::BezPath>, rect: Rect, u: f64, v: f64) -> bool {
    let Some(path) = mask else {
        return true;
    };
    let pt = Point::new(rect.x0 + u * rect.width(), rect.y0 + v * rect.height());
    path.winding(pt) != 0
}

fn hash_stops(extra: &mut Vec<u8>, stops: &[GradientStop]) {
    for st in stops {
        extra.extend_from_slice(&st.pos.to_bits().to_le_bytes());
        extra.extend_from_slice(&[st.color.r, st.color.g, st.color.b]);
        extra.extend_from_slice(&st.alpha.to_bits().to_le_bytes());
    }
}

fn hash_opt_path(extra: &mut Vec<u8>, path: Option<&kurbo::BezPath>) {
    let Some(p) = path else {
        extra.push(0);
        return;
    };
    extra.push(1);
    for el in p.elements() {
        match *el {
            PathEl::MoveTo(pt) => {
                extra.push(1);
                extra.extend_from_slice(&pt.x.to_bits().to_le_bytes());
                extra.extend_from_slice(&pt.y.to_bits().to_le_bytes());
            }
            PathEl::LineTo(pt) => {
                extra.push(2);
                extra.extend_from_slice(&pt.x.to_bits().to_le_bytes());
                extra.extend_from_slice(&pt.y.to_bits().to_le_bytes());
            }
            PathEl::QuadTo(p1, p2) => {
                extra.push(3);
                extra.extend_from_slice(&p1.x.to_bits().to_le_bytes());
                extra.extend_from_slice(&p1.y.to_bits().to_le_bytes());
                extra.extend_from_slice(&p2.x.to_bits().to_le_bytes());
                extra.extend_from_slice(&p2.y.to_bits().to_le_bytes());
            }
            PathEl::CurveTo(p1, p2, p3) => {
                extra.push(4);
                extra.extend_from_slice(&p1.x.to_bits().to_le_bytes());
                extra.extend_from_slice(&p1.y.to_bits().to_le_bytes());
                extra.extend_from_slice(&p2.x.to_bits().to_le_bytes());
                extra.extend_from_slice(&p2.y.to_bits().to_le_bytes());
                extra.extend_from_slice(&p3.x.to_bits().to_le_bytes());
                extra.extend_from_slice(&p3.y.to_bits().to_le_bytes());
            }
            PathEl::ClosePath => extra.push(5),
        }
    }
}

#[allow(dead_code)]
pub(crate) fn rasterize_linear_gradient(
    rect: Rect,
    angle_deg: f64,
    vml_angle: bool,
    stops: &[GradientStop],
    clip_mask: Option<&kurbo::BezPath>,
) -> Option<Arc<RasterImageData>> {
    let (w_px, h_px) = target_raster_dims(rect.width(), rect.height())?;
    let rad = angle_deg.to_radians();
    let (dx, dy) = if vml_angle {
        (-rad.sin(), rad.cos())
    } else {
        (rad.cos(), rad.sin())
    };
    let half_span = (0.5 * (dx.abs() + dy.abs())).max(1e-6);

    let mut extra = Vec::with_capacity(64);
    extra.push(u8::from(vml_angle));
    extra.extend_from_slice(&angle_deg.to_bits().to_le_bytes());
    hash_stops(&mut extra, stops);
    hash_opt_path(&mut extra, clip_mask);
    let id = fill_id_hash(0x11, w_px, h_px, &extra);

    let mut rgba = vec![0_u8; (w_px as usize) * (h_px as usize) * 4];
    for py in 0..h_px {
        let v = (f64::from(py) + 0.5) / f64::from(h_px);
        for px in 0..w_px {
            let u = (f64::from(px) + 0.5) / f64::from(w_px);
            let idx = ((py as usize) * (w_px as usize) + (px as usize)) * 4;
            if !local_clip_mask_contains(clip_mask, rect, u, v) {
                continue;
            }
            let proj = (u - 0.5) * dx + (v - 0.5) * dy;
            let t = 0.5 + proj / (2.0 * half_span);
            let c = sample_stops(stops, t);
            rgba[idx..idx + 4].copy_from_slice(&c);
        }
    }

    Some(Arc::new(RasterImageData {
        id,
        width_px: w_px,
        height_px: h_px,
        rgba8: Arc::from(rgba),
    }))
}

#[allow(dead_code)]
pub(crate) fn rasterize_radial_gradient(
    rect: Rect,
    center_x: f64,
    center_y: f64,
    stops: &[GradientStop],
    clip_mask: Option<&kurbo::BezPath>,
) -> Option<Arc<RasterImageData>> {
    let (w_px, h_px) = target_raster_dims(rect.width(), rect.height())?;
    let cx = center_x.clamp(0.0, 1.0);
    let cy = center_y.clamp(0.0, 1.0);
    let corner_dist = |x: f64, y: f64| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    let max_r = corner_dist(0.0, 0.0)
        .max(corner_dist(1.0, 0.0))
        .max(corner_dist(0.0, 1.0))
        .max(corner_dist(1.0, 1.0))
        .max(1e-6);

    let mut extra = Vec::with_capacity(64);
    extra.extend_from_slice(&cx.to_bits().to_le_bytes());
    extra.extend_from_slice(&cy.to_bits().to_le_bytes());
    hash_stops(&mut extra, stops);
    hash_opt_path(&mut extra, clip_mask);
    let id = fill_id_hash(0x12, w_px, h_px, &extra);

    let mut rgba = vec![0_u8; (w_px as usize) * (h_px as usize) * 4];
    for py in 0..h_px {
        let v = (f64::from(py) + 0.5) / f64::from(h_px);
        for px in 0..w_px {
            let u = (f64::from(px) + 0.5) / f64::from(w_px);
            let idx = ((py as usize) * (w_px as usize) + (px as usize)) * 4;
            if !local_clip_mask_contains(clip_mask, rect, u, v) {
                continue;
            }
            let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() / max_r;
            let c = sample_stops(stops, d);
            rgba[idx..idx + 4].copy_from_slice(&c);
        }
    }

    Some(Arc::new(RasterImageData {
        id,
        width_px: w_px,
        height_px: h_px,
        rgba8: Arc::from(rgba),
    }))
}

#[allow(dead_code)]
pub(crate) fn rasterize_vml_pattern_page(
    page_w_pt: f64,
    page_h_pt: f64,
    tile: &RasterImageData,
    fg: Rgba8,
    bg: Rgba8,
) -> Option<Arc<RasterImageData>> {
    let (w_px, h_px) = target_raster_dims(page_w_pt, page_h_pt)?;
    let tw = tile.width_px.max(1) as usize;
    let th = tile.height_px.max(1) as usize;
    if tile.rgba8.len() < tw * th * 4 {
        return None;
    }

    let mut extra = Vec::with_capacity(24);
    extra.extend_from_slice(&tile.id.to_le_bytes());
    extra.extend_from_slice(&[fg.r, fg.g, fg.b, fg.a, bg.r, bg.g, bg.b, bg.a]);
    let id = fill_id_hash(0x13, w_px, h_px, &extra);

    let remapped_tile = remap_vml_tile_pixels(tile, tw * th, fg, bg)?;

    // Word scales 96-DPI VML pattern bitmaps (1 tile pixel = 0.75 pt), which at 2 px/pt is ~1.5x.
    let mut rgba = vec![0_u8; (w_px as usize) * (h_px as usize) * 4];
    for py in 0..(h_px as usize) {
        let ty = ((py * 2) / 3) % th;
        for px in 0..(w_px as usize) {
            let tx = ((px * 2) / 3) % tw;
            let src = (ty * tw + tx) * 4;
            let dst = (py * (w_px as usize) + px) * 4;
            rgba[dst..dst + 4].copy_from_slice(&remapped_tile[src..src + 4]);
        }
    }

    Some(Arc::new(RasterImageData {
        id,
        width_px: w_px,
        height_px: h_px,
        rgba8: Arc::from(rgba),
    }))
}

#[allow(dead_code)]
pub(crate) fn rasterize_tile_image(
    rect: Rect,
    tile: &RasterImageData,
    opacity: f32,
    clip_mask: Option<&kurbo::BezPath>,
) -> Option<Arc<RasterImageData>> {
    let (w_px, h_px) = target_raster_dims(rect.width(), rect.height())?;
    let tw = tile.width_px.max(1) as usize;
    let th = tile.height_px.max(1) as usize;
    if tile.rgba8.len() < tw * th * 4 {
        return None;
    }
    let alpha_scale = opacity.clamp(0.0, 1.0);
    let mut extra = Vec::with_capacity(32);
    extra.extend_from_slice(&tile.id.to_le_bytes());
    extra.extend_from_slice(&alpha_scale.to_bits().to_le_bytes());
    hash_opt_path(&mut extra, clip_mask);
    let id = fill_id_hash(0x14, w_px, h_px, &extra);

    let mut rgba = vec![0_u8; (w_px as usize) * (h_px as usize) * 4];
    for py in 0..h_px {
        let v = (f64::from(py) + 0.5) / f64::from(h_px);
        let ty = (py as usize) % th;
        for px in 0..w_px {
            let u = (f64::from(px) + 0.5) / f64::from(w_px);
            let dst = ((py as usize) * (w_px as usize) + (px as usize)) * 4;
            if !local_clip_mask_contains(clip_mask, rect, u, v) {
                continue;
            }
            let src = (ty * tw + ((px as usize) % tw)) * 4;
            rgba[dst] = tile.rgba8[src];
            rgba[dst + 1] = tile.rgba8[src + 1];
            rgba[dst + 2] = tile.rgba8[src + 2];
            rgba[dst + 3] = (f32::from(tile.rgba8[src + 3]) * alpha_scale).round() as u8;
        }
    }

    Some(Arc::new(RasterImageData {
        id,
        width_px: w_px,
        height_px: h_px,
        rgba8: Arc::from(rgba),
    }))
}

#[allow(dead_code)]
pub(crate) fn rasterize_wml_shading_pattern(
    rect: Rect,
    spec: ShadingPatternSpec,
    fg: Rgba8,
    bg: Rgba8,
) -> Option<Arc<RasterImageData>> {
    rasterize_ooxml_pattern(rect, wml_shading_preset(spec.pattern), fg, bg, None)
}

#[allow(dead_code)]
pub(crate) fn rasterize_ooxml_pattern(
    rect: Rect,
    preset: &str,
    fg: Rgba8,
    bg: Rgba8,
    clip_mask: Option<&kurbo::BezPath>,
) -> Option<Arc<RasterImageData>> {
    let (w_px, h_px) = target_raster_dims(rect.width(), rect.height())?;
    let mut extra = Vec::with_capacity(64);
    extra.extend_from_slice(preset.as_bytes());
    extra.extend_from_slice(&[fg.r, fg.g, fg.b, fg.a, bg.r, bg.g, bg.b, bg.a]);
    hash_opt_path(&mut extra, clip_mask);
    let id = fill_id_hash(0x15, w_px, h_px, &extra);

    let tile_rows = pattern_tile_8x8(preset);
    let mut rgba = vec![0_u8; (w_px as usize) * (h_px as usize) * 4];
    for py in 0..h_px {
        let v = (f64::from(py) + 0.5) / f64::from(h_px);
        let row_bits = tile_rows[(py as usize) & 7];
        for px in 0..w_px {
            let u = (f64::from(px) + 0.5) / f64::from(w_px);
            let dst = ((py as usize) * (w_px as usize) + (px as usize)) * 4;
            if !local_clip_mask_contains(clip_mask, rect, u, v) {
                continue;
            }
            let bit = (row_bits >> (7 - ((px as usize) & 7))) & 1;
            let c = if bit != 0 { fg } else { bg };
            rgba[dst..dst + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }

    Some(Arc::new(RasterImageData {
        id,
        width_px: w_px,
        height_px: h_px,
        rgba8: Arc::from(rgba),
    }))
}

/// All 54 standard ECMA-376 `ST_PresetPatternVal` DrawingML fill pattern identifiers.
pub const PRESET_PATTERN_NAMES: [&str; 54] = [
    "pct5", "pct10", "pct20", "pct25", "pct30", "pct40", "pct50", "pct60", "pct70", "pct75",
    "pct80", "pct90", "horz", "vert", "ltHorz", "ltVert", "dkHorz", "dkVert", "narHorz",
    "narVert", "dashHorz", "dashVert", "cross", "dnDiag", "upDiag", "ltDnDiag", "ltUpDiag",
    "dkDnDiag", "dkUpDiag", "wdDnDiag", "wdUpDiag", "dashDnDiag", "dashUpDiag", "diagCross",
    "smCheck", "lgCheck", "smGrid", "lgGrid", "dotGrid", "smConfetti", "lgConfetti", "horzBrick",
    "diagBrick", "solidDmnd", "openDmnd", "dotDmnd", "plaid", "sphere", "weave", "divot",
    "shingle", "wave", "trellis", "zigZag",
];

/// Returns `true` when `preset` is one of the 54 standard ECMA-376 `ST_PresetPatternVal` tokens.
#[must_use]
pub(crate) fn is_supported_preset_pattern(preset: &str) -> bool {
    PRESET_PATTERN_NAMES.contains(&preset)
}

fn pattern_tile_8x8(preset: &str) -> [u8; 8] {
    match preset {
        "pct5" => [0x80, 0x00, 0x08, 0x00, 0x80, 0x00, 0x08, 0x00],
        "pct10" => [0x88, 0x00, 0x22, 0x00, 0x88, 0x00, 0x22, 0x00],
        "pct20" => [0x88, 0x00, 0xAA, 0x00, 0x88, 0x00, 0xAA, 0x00],
        "pct25" => [0xAA, 0x00, 0xAA, 0x00, 0xAA, 0x00, 0xAA, 0x00],
        "pct30" => [0xAA, 0x44, 0xAA, 0x00, 0xAA, 0x11, 0xAA, 0x00],
        "pct40" => [0xAA, 0x44, 0xAA, 0x11, 0xAA, 0x44, 0xAA, 0x11],
        "pct50" => [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
        "pct60" => [0xDD, 0x55, 0xBB, 0x55, 0xDD, 0x55, 0xBB, 0x55],
        "pct70" => [0xEE, 0x55, 0xFF, 0x55, 0xBB, 0x55, 0xFF, 0x55],
        "pct75" => [0xFF, 0x55, 0xFF, 0x55, 0xFF, 0x55, 0xFF, 0x55],
        "pct80" => [0xFF, 0x77, 0xFF, 0x55, 0xFF, 0xDD, 0xFF, 0x55],
        "pct90" => [0xFF, 0xDD, 0xFF, 0x77, 0xFF, 0xDD, 0xFF, 0x77],
        "ltHorz" => [0xFF, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00],
        "narHorz" => [0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00],
        "horz" => [0xFF, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00],
        "dkHorz" => [0xFF, 0xFF, 0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0x00],
        "dashHorz" => [0xF0, 0x00, 0x00, 0x00, 0x0F, 0x00, 0x00, 0x00],
        "ltVert" => [0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88],
        "narVert" => [0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA],
        "vert" => [0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC],
        "dkVert" => [0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE],
        "dashVert" => [0x80, 0x80, 0x80, 0x80, 0x08, 0x08, 0x08, 0x08],
        "ltDnDiag" => [0x80, 0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x01],
        "wdDnDiag" => [0x88, 0x44, 0x22, 0x11, 0x88, 0x44, 0x22, 0x11],
        "dnDiag" => [0xC0, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x03, 0x81],
        "dkDnDiag" => [0xE0, 0x70, 0x38, 0x1C, 0x0E, 0x07, 0x83, 0xC1],
        "dashDnDiag" => [0x80, 0x40, 0x20, 0x00, 0x08, 0x04, 0x02, 0x00],
        "ltUpDiag" => [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80],
        "wdUpDiag" => [0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88],
        "upDiag" => [0x81, 0x03, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0],
        "dkUpDiag" => [0xC1, 0x83, 0x07, 0x0E, 0x1C, 0x38, 0x70, 0xE0],
        "dashUpDiag" => [0x01, 0x02, 0x04, 0x00, 0x10, 0x20, 0x40, 0x00],
        "cross" => [0x18, 0x18, 0xFF, 0xFF, 0x18, 0x18, 0x18, 0x18],
        "smGrid" => [0xFF, 0x88, 0x88, 0x88, 0xFF, 0x88, 0x88, 0x88],
        "lgGrid" => [0xFF, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80],
        "diagCross" => [0x81, 0x42, 0x24, 0x18, 0x18, 0x24, 0x42, 0x81],
        "trellis" => [0xFF, 0xBB, 0xFF, 0xEE, 0xFF, 0xBB, 0xFF, 0xEE],
        "smCheck" => [0xCC, 0xCC, 0x33, 0x33, 0xCC, 0xCC, 0x33, 0x33],
        "lgCheck" => [0xF0, 0xF0, 0xF0, 0xF0, 0x0F, 0x0F, 0x0F, 0x0F],
        "dotGrid" => [0xAA, 0x80, 0x80, 0x80, 0xAA, 0x80, 0x80, 0x80],
        "smConfetti" => [0x80, 0x10, 0x02, 0x40, 0x08, 0x01, 0x20, 0x04],
        "lgConfetti" => [0x60, 0x62, 0x06, 0x0C, 0xCC, 0xC0, 0x30, 0x31],
        "horzBrick" => [0xFF, 0x80, 0x80, 0x80, 0xFF, 0x08, 0x08, 0x08],
        "diagBrick" => [0x81, 0x40, 0x20, 0x18, 0x18, 0x04, 0x02, 0x81],
        "solidDmnd" => [0x10, 0x38, 0x7C, 0xFE, 0x7C, 0x38, 0x10, 0x00],
        "openDmnd" => [0x10, 0x28, 0x44, 0x82, 0x44, 0x28, 0x10, 0x00],
        "dotDmnd" => [0x10, 0x00, 0x44, 0x00, 0x82, 0x00, 0x44, 0x00],
        "plaid" => [0xF0, 0xF0, 0xF0, 0xF0, 0xAA, 0x55, 0xAA, 0x55],
        "sphere" => [0x1C, 0x36, 0x77, 0x7F, 0x7F, 0x3E, 0x1C, 0x00],
        "weave" => [0x88, 0x54, 0x22, 0x54, 0x88, 0x15, 0x22, 0x45],
        "divot" => [0x00, 0x40, 0x20, 0x40, 0x00, 0x04, 0x08, 0x04],
        "shingle" => [0xFF, 0x80, 0x40, 0x20, 0xFF, 0x08, 0x04, 0x02],
        "wave" => [0x00, 0x30, 0x48, 0x86, 0x00, 0x30, 0x48, 0x86],
        "zigZag" => [0x18, 0x24, 0x42, 0x81, 0x18, 0x24, 0x42, 0x81],
        _ => [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kurbo::{Point, Rect};
    use rocx_layout::{GradientStop, RgbColor, ShadingPattern, ShadingPatternSpec};

    use super::{
        build_linear_gradient_brush, build_ooxml_pattern_brush, build_radial_gradient_brush,
        build_tile_image_brush, build_vml_pattern_brush, build_wml_shading_pattern_brush,
        rasterize_linear_gradient, rasterize_ooxml_pattern, rasterize_radial_gradient,
        rasterize_tile_image, rasterize_vml_pattern_page, rasterize_wml_shading_pattern,
    };
    use crate::{PaintBrush, RasterImageData, Rgba8};

    #[test]
    fn native_brush_builders_eliminate_raster_caps_and_preserve_stops() {
        let big_rect = Rect::new(0.0, 0.0, 2400.0, 1600.0);
        let stops = [
            GradientStop {
                pos: 1.0,
                color: RgbColor::new(0, 0, 255),
                alpha: 0.5,
            },
            GradientStop {
                pos: 0.0,
                color: RgbColor::new(255, 0, 0),
                alpha: 1.0,
            },
        ];

        let lin = build_linear_gradient_brush(big_rect, 0.0, false, &stops).expect("linear");
        match lin {
            PaintBrush::LinearGradient {
                start, end, stops, ..
            } => {
                assert_eq!(start, Point::new(0.0, 800.0));
                assert_eq!(end, Point::new(2400.0, 800.0));
                assert_eq!(stops[0].color, Rgba8::rgb(255, 0, 0));
                assert_eq!(stops[1].color, Rgba8::rgba(0, 0, 255, 128));
            }
            other => panic!("expected linear gradient, got {other:?}"),
        }

        let rad = build_radial_gradient_brush(big_rect, 0.5, 0.5, &stops).expect("radial");
        assert!(matches!(rad, PaintBrush::RadialGradient { .. }));

        let pat = build_wml_shading_pattern_brush(
            ShadingPatternSpec {
                pattern: ShadingPattern::HorzStripe,
                fg_color: RgbColor::new(255, 0, 0),
            },
            Rgba8::rgb(255, 0, 0),
            Rgba8::rgb(0, 0, 255),
            Point::new(10.0, 20.0),
        );
        match pat {
            PaintBrush::Pattern {
                image,
                tile_width_pt,
                tile_height_pt,
                ..
            } => {
                assert_eq!((image.width_px, image.height_px), (8, 8));
                assert_eq!((tile_width_pt, tile_height_pt), (4.0, 4.0));
            }
            other => panic!("expected pattern brush, got {other:?}"),
        }

        let tile = Arc::new(RasterImageData {
            id: 77,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from([255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255]),
        });
        let vml_pat = build_vml_pattern_brush(
            &tile,
            Rgba8::rgb(200, 10, 10),
            Rgba8::rgb(10, 200, 10),
            Point::ZERO,
        )
        .expect("vml pattern");
        assert!(matches!(vml_pat, PaintBrush::Pattern { .. }));

        let img_pat = build_tile_image_brush(&tile, 0.75, Point::new(5.0, 6.0)).expect("tile");
        assert!(matches!(img_pat, PaintBrush::Pattern { opacity, .. } if (opacity - 0.75).abs() < 1e-6));

        // Legacy raster fallback helpers remain deterministic and bounded.
        assert!(rasterize_linear_gradient(big_rect, 45.0, false, &stops, None).is_some());
        assert!(rasterize_radial_gradient(big_rect, 0.5, 0.5, &stops, None).is_some());
        assert!(rasterize_ooxml_pattern(big_rect, "horz", Rgba8::BLACK, Rgba8::WHITE, None).is_some());
        assert!(
            rasterize_wml_shading_pattern(
                big_rect,
                ShadingPatternSpec {
                    pattern: ShadingPattern::DiagCross,
                    fg_color: RgbColor::new(0, 0, 0),
                },
                Rgba8::BLACK,
                Rgba8::WHITE,
            )
            .is_some()
        );
        assert!(rasterize_vml_pattern_page(612.0, 792.0, &tile, Rgba8::BLACK, Rgba8::WHITE).is_some());
        assert!(rasterize_tile_image(big_rect, &tile, 1.0, None).is_some());
        let _ = build_ooxml_pattern_brush("pct50", Rgba8::BLACK, Rgba8::WHITE, Point::ZERO);
    }

    #[test]
    fn all_54_preset_patterns_are_distinct_and_non_empty() {
        use std::collections::BTreeSet;

        assert_eq!(super::PRESET_PATTERN_NAMES.len(), 54);
        let mut tiles = BTreeSet::new();
        for name in super::PRESET_PATTERN_NAMES {
            assert!(super::is_supported_preset_pattern(name));
            let tile = super::pattern_tile_8x8(name);
            assert_ne!(tile, [0_u8; 8], "pattern `{name}` tile must not be blank");
            assert!(
                tiles.insert(tile),
                "pattern `{name}` collided with another preset tile: {tile:?}"
            );
            let brush = build_ooxml_pattern_brush(name, Rgba8::BLACK, Rgba8::WHITE, Point::ZERO);
            assert!(matches!(brush, PaintBrush::Pattern { .. }));
        }
        assert_eq!(tiles.len(), 54);
        assert!(!super::is_supported_preset_pattern("notARealPattern"));
    }
}
