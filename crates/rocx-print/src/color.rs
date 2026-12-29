use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_contracts::PrintColorMode;
use rocx_paint_ir::kurbo::Shape as _;
use rocx_paint_ir::{
    BrushFillPath, BrushStrokePath, BrushStrokeStyle, DisplayCommand, PageDisplayList, PaintBrush,
    PaintGradientStop, RasterImageData, Rgba8, StrokedGlyphRun, VariableGlyphRun, kurbo,
};

const THIN_RULE_MAX_EXTENT_PT: f64 = 3.0;
const SMALL_VECTOR_MARK_MAX_PT: f64 = 18.0;
const DARK_RECT_MARK_MAX_PT: f64 = 36.0;
const DARK_NEUTRAL_MAX_LUMA: u8 = 80;
const DARK_NEUTRAL_MAX_CHROMA: u8 = 32;

type RasterCache = BTreeMap<u64, Vec<(Arc<RasterImageData>, Arc<RasterImageData>)>>;

/// Converts an `sRGB` triple to integer ITU-R BT.709 luminance `(2126*R + 7152*G + 722*B) / 10000`.
#[inline]
const fn bt709_luminance(r: u8, g: u8, b: u8) -> u8 {
    let lum = (2126 * (r as u32) + 7152 * (g as u32) + 722 * (b as u32)) / 10_000;
    lum as u8
}

#[inline]
const fn to_grayscale_rgba(color: Rgba8) -> Rgba8 {
    let y = bt709_luminance(color.r, color.g, color.b);
    Rgba8::rgba(y, y, y, color.a)
}

#[inline]
const fn to_black_text_rgba(color: Rgba8) -> Rgba8 {
    if color.a == 0 {
        color
    } else {
        Rgba8::rgb(0, 0, 0)
    }
}

#[inline]
const fn is_opaque_or_translucent_white(color: Rgba8) -> bool {
    color.a > 0 && color.r == u8::MAX && color.g == u8::MAX && color.b == u8::MAX
}

#[inline]
fn is_thin_rect_rule(rect: kurbo::Rect) -> bool {
    rect.width().abs() <= THIN_RULE_MAX_EXTENT_PT || rect.height().abs() <= THIN_RULE_MAX_EXTENT_PT
}

#[inline]
const fn is_dark_neutral_foreground(color: Rgba8) -> bool {
    if color.a == 0 {
        return false;
    }
    let max_c = if color.r >= color.g && color.r >= color.b {
        color.r
    } else if color.g >= color.b {
        color.g
    } else {
        color.b
    };
    let min_c = if color.r <= color.g && color.r <= color.b {
        color.r
    } else if color.g <= color.b {
        color.g
    } else {
        color.b
    };
    bt709_luminance(color.r, color.g, color.b) <= DARK_NEUTRAL_MAX_LUMA
        && (max_c - min_c) <= DARK_NEUTRAL_MAX_CHROMA
}

#[inline]
fn is_small_vector_mark(path: &kurbo::BezPath) -> bool {
    let bbox = path.bounding_box();
    bbox.width().abs() <= SMALL_VECTOR_MARK_MAX_PT
        && bbox.height().abs() <= SMALL_VECTOR_MARK_MAX_PT
}

/// Transforms `pages` according to `mode`:
/// - `Color`: returns cloned slice unchanged (exact bit-identity).
/// - `Grayscale`: converts every vector `Rgba8` and `RasterImageData` pixel via integer ITU-R BT.709 luminance.
/// - `BlackTextOnly`: converts glyph runs to opaque black (`a == 0` preserved), suppresses decorative
///   colored fills/shading (retaining white paper & thin borders in grayscale), and converts images to grayscale.
#[must_use]
pub fn apply_print_color_mode(
    pages: &[PageDisplayList],
    mode: PrintColorMode,
) -> Vec<PageDisplayList> {
    if mode == PrintColorMode::Color || pages.is_empty() {
        return pages.to_vec();
    }

    let mut image_cache: RasterCache = BTreeMap::new();
    let mut out = Vec::with_capacity(pages.len());

    for page in pages {
        let mut commands = Vec::with_capacity(page.commands.len());
        for cmd in &page.commands {
            let transformed = match mode {
                PrintColorMode::Color => Some(cmd.clone()),
                PrintColorMode::Grayscale => Some(transform_grayscale(cmd, &mut image_cache)),
                PrintColorMode::BlackTextOnly => transform_black_text_only(cmd, &mut image_cache),
            };
            if let Some(next_cmd) = transformed {
                commands.push(next_cmd);
            }
        }
        out.push(PageDisplayList {
            page_index: page.page_index,
            width_pt: page.width_pt,
            height_pt: page.height_pt,
            commands,
            paper_tray_id: page.paper_tray_id,
        });
    }

    out
}

fn transform_grayscale(cmd: &DisplayCommand, cache: &mut RasterCache) -> DisplayCommand {
    match cmd {
        DisplayCommand::FillRect { rect, color } => DisplayCommand::FillRect {
            rect: *rect,
            color: to_grayscale_rgba(*color),
        },
        DisplayCommand::StrokeRect {
            rect,
            color,
            width_pt,
        } => DisplayCommand::StrokeRect {
            rect: *rect,
            color: to_grayscale_rgba(*color),
            width_pt: *width_pt,
        },
        DisplayCommand::FillPath { path, color } => DisplayCommand::FillPath {
            path: path.clone(),
            color: to_grayscale_rgba(*color),
        },
        DisplayCommand::StrokePath {
            path,
            color,
            width_pt,
        } => DisplayCommand::StrokePath {
            path: path.clone(),
            color: to_grayscale_rgba(*color),
            width_pt: *width_pt,
        },
        DisplayCommand::StrokePathStyled {
            path,
            color,
            width_pt,
            dash,
        } => DisplayCommand::StrokePathStyled {
            path: path.clone(),
            color: to_grayscale_rgba(*color),
            width_pt: *width_pt,
            dash: *dash,
        },
        DisplayCommand::SpellSquiggle {
            start_x,
            end_x,
            baseline_y,
            color,
        } => DisplayCommand::SpellSquiggle {
            start_x: *start_x,
            end_x: *end_x,
            baseline_y: *baseline_y,
            color: to_grayscale_rgba(*color),
        },
        DisplayCommand::DrawGlyphRun {
            font_key,
            size_pt,
            color,
            glyphs,
        } => DisplayCommand::DrawGlyphRun {
            font_key: *font_key,
            size_pt: *size_pt,
            color: to_grayscale_rgba(*color),
            glyphs: glyphs.clone(),
        },
        DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt,
            color,
            synthesis_flags,
            glyphs,
        } => DisplayCommand::DrawGlyphRunStyled {
            font_key: *font_key,
            size_pt: *size_pt,
            color: to_grayscale_rgba(*color),
            synthesis_flags: *synthesis_flags,
            glyphs: glyphs.clone(),
        },
        DisplayCommand::DrawGlyphRunVariable(run) => {
            DisplayCommand::DrawGlyphRunVariable(Box::new(VariableGlyphRun {
                font_key: run.font_key,
                size_pt: run.size_pt,
                color: to_grayscale_rgba(run.color),
                synthesis_flags: run.synthesis_flags,
                variations: run.variations.clone(),
                glyphs: run.glyphs.clone(),
            }))
        }
        DisplayCommand::DrawImage {
            rect,
            image,
            opacity,
        } => DisplayCommand::DrawImage {
            rect: *rect,
            image: convert_raster_grayscale(image, cache),
            opacity: *opacity,
        },
        DisplayCommand::FillPathBrush(fill) => {
            DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: fill.path.clone(),
                fill_rule: fill.fill_rule,
                brush: convert_brush_grayscale(&fill.brush, cache),
            }))
        }
        DisplayCommand::StrokePathBrush(stroke) => {
            DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
                path: stroke.path.clone(),
                style: convert_stroke_style_grayscale(&stroke.style, cache),
            }))
        }
        DisplayCommand::StrokeGlyphRun(run) => {
            DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
                font_key: run.font_key,
                size_pt: run.size_pt,
                synthesis_flags: run.synthesis_flags,
                variations: run.variations.clone(),
                glyphs: run.glyphs.clone(),
                stroke: convert_stroke_style_grayscale(&run.stroke, cache),
            }))
        }
        DisplayCommand::PushClip(_)
        | DisplayCommand::PushClipPath(_)
        | DisplayCommand::PopClip
        | DisplayCommand::PushTransform(_)
        | DisplayCommand::PopTransform
        | DisplayCommand::PushOpacity(_)
        | DisplayCommand::PopOpacity
        | DisplayCommand::PushLayer { .. }
        | DisplayCommand::PopLayer => cmd.clone(),
    }
}

fn convert_brush_grayscale(brush: &PaintBrush, cache: &mut RasterCache) -> PaintBrush {
    match brush {
        PaintBrush::Solid(color) => PaintBrush::Solid(to_grayscale_rgba(*color)),
        PaintBrush::LinearGradient {
            start,
            end,
            spread,
            stops,
            transform,
        } => PaintBrush::LinearGradient {
            start: *start,
            end: *end,
            spread: *spread,
            stops: stops
                .iter()
                .map(|s| PaintGradientStop {
                    offset: s.offset,
                    color: to_grayscale_rgba(s.color),
                })
                .collect(),
            transform: *transform,
        },
        PaintBrush::RadialGradient {
            center0,
            radius0,
            center1,
            radius1,
            spread,
            stops,
            transform,
        } => PaintBrush::RadialGradient {
            center0: *center0,
            radius0: *radius0,
            center1: *center1,
            radius1: *radius1,
            spread: *spread,
            stops: stops
                .iter()
                .map(|s| PaintGradientStop {
                    offset: s.offset,
                    color: to_grayscale_rgba(s.color),
                })
                .collect(),
            transform: *transform,
        },
        PaintBrush::Pattern {
            image,
            tile_width_pt,
            tile_height_pt,
            opacity,
            transform,
        } => PaintBrush::Pattern {
            image: convert_raster_grayscale(image, cache),
            tile_width_pt: *tile_width_pt,
            tile_height_pt: *tile_height_pt,
            opacity: *opacity,
            transform: *transform,
        },
    }
}

fn convert_stroke_style_grayscale(
    style: &BrushStrokeStyle,
    cache: &mut RasterCache,
) -> BrushStrokeStyle {
    BrushStrokeStyle {
        brush: convert_brush_grayscale(&style.brush, cache),
        width_pt: style.width_pt,
        miter_limit: style.miter_limit,
        cap: style.cap,
        join: style.join,
        dash: style.dash,
        custom_dash: style.custom_dash.clone(),
    }
}

fn brush_to_black_text(brush: &PaintBrush) -> PaintBrush {
    match brush {
        PaintBrush::Solid(color) => PaintBrush::Solid(to_black_text_rgba(*color)),
        PaintBrush::LinearGradient { stops, .. } | PaintBrush::RadialGradient { stops, .. } => {
            if stops.iter().all(|s| s.color.a == 0) {
                PaintBrush::Solid(Rgba8::TRANSPARENT)
            } else {
                PaintBrush::Solid(Rgba8::BLACK)
            }
        }
        PaintBrush::Pattern { opacity, .. } => {
            if !opacity.is_finite() || *opacity <= 0.0 {
                PaintBrush::Solid(Rgba8::TRANSPARENT)
            } else {
                PaintBrush::Solid(Rgba8::BLACK)
            }
        }
    }
}

fn transform_black_text_fill_brush(fill: &BrushFillPath) -> Option<DisplayCommand> {
    match &fill.brush {
        PaintBrush::Solid(color) => {
            if is_opaque_or_translucent_white(*color) {
                Some(DisplayCommand::FillPathBrush(Box::new(fill.clone())))
            } else if is_dark_neutral_foreground(*color) || is_small_vector_mark(&fill.path) {
                Some(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                    path: fill.path.clone(),
                    fill_rule: fill.fill_rule,
                    brush: PaintBrush::Solid(to_black_text_rgba(*color)),
                })))
            } else {
                None
            }
        }
        PaintBrush::LinearGradient { stops, .. } | PaintBrush::RadialGradient { stops, .. } => {
            if !stops.is_empty()
                && stops
                    .iter()
                    .all(|s| is_opaque_or_translucent_white(s.color))
            {
                Some(DisplayCommand::FillPathBrush(Box::new(fill.clone())))
            } else if is_small_vector_mark(&fill.path) {
                Some(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                    path: fill.path.clone(),
                    fill_rule: fill.fill_rule,
                    brush: brush_to_black_text(&fill.brush),
                })))
            } else {
                None
            }
        }
        PaintBrush::Pattern { .. } => is_small_vector_mark(&fill.path).then(|| {
            DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: fill.path.clone(),
                fill_rule: fill.fill_rule,
                brush: brush_to_black_text(&fill.brush),
            }))
        }),
    }
}

fn transform_black_text_only(
    cmd: &DisplayCommand,
    cache: &mut RasterCache,
) -> Option<DisplayCommand> {
    match cmd {
        DisplayCommand::FillRect { rect, color } => transform_black_text_fill_rect(*rect, *color),
        DisplayCommand::FillPath { path, color } => {
            if is_opaque_or_translucent_white(*color) {
                Some(DisplayCommand::FillPath {
                    path: path.clone(),
                    color: *color,
                })
            } else if is_dark_neutral_foreground(*color) || is_small_vector_mark(path) {
                Some(DisplayCommand::FillPath {
                    path: path.clone(),
                    color: to_black_text_rgba(*color),
                })
            } else {
                None
            }
        }
        DisplayCommand::DrawGlyphRun {
            font_key,
            size_pt,
            color,
            glyphs,
        } => Some(DisplayCommand::DrawGlyphRun {
            font_key: *font_key,
            size_pt: *size_pt,
            color: to_black_text_rgba(*color),
            glyphs: glyphs.clone(),
        }),
        DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt,
            color,
            synthesis_flags,
            glyphs,
        } => Some(DisplayCommand::DrawGlyphRunStyled {
            font_key: *font_key,
            size_pt: *size_pt,
            color: to_black_text_rgba(*color),
            synthesis_flags: *synthesis_flags,
            glyphs: glyphs.clone(),
        }),
        DisplayCommand::DrawGlyphRunVariable(run) => Some(DisplayCommand::DrawGlyphRunVariable(
            Box::new(VariableGlyphRun {
                font_key: run.font_key,
                size_pt: run.size_pt,
                color: to_black_text_rgba(run.color),
                synthesis_flags: run.synthesis_flags,
                variations: run.variations.clone(),
                glyphs: run.glyphs.clone(),
            }),
        )),
        DisplayCommand::FillPathBrush(fill) => transform_black_text_fill_brush(fill),
        DisplayCommand::StrokeGlyphRun(run) => {
            let mut style = run.stroke.clone();
            style.brush = brush_to_black_text(&style.brush);
            Some(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
                font_key: run.font_key,
                size_pt: run.size_pt,
                synthesis_flags: run.synthesis_flags,
                variations: run.variations.clone(),
                glyphs: run.glyphs.clone(),
                stroke: style,
            })))
        }
        DisplayCommand::StrokeRect { .. }
        | DisplayCommand::StrokePath { .. }
        | DisplayCommand::StrokePathStyled { .. }
        | DisplayCommand::StrokePathBrush(_)
        | DisplayCommand::SpellSquiggle { .. }
        | DisplayCommand::DrawImage { .. }
        | DisplayCommand::PushClip(_)
        | DisplayCommand::PushClipPath(_)
        | DisplayCommand::PopClip
        | DisplayCommand::PushTransform(_)
        | DisplayCommand::PopTransform
        | DisplayCommand::PushOpacity(_)
        | DisplayCommand::PopOpacity
        | DisplayCommand::PushLayer { .. }
        | DisplayCommand::PopLayer => Some(transform_grayscale(cmd, cache)),
    }
}

fn transform_black_text_fill_rect(rect: kurbo::Rect, color: Rgba8) -> Option<DisplayCommand> {
    if color.a == 0 {
        return None;
    }
    if is_opaque_or_translucent_white(color) {
        return Some(DisplayCommand::FillRect { rect, color });
    }
    if is_thin_rect_rule(rect) {
        return Some(DisplayCommand::FillRect {
            rect,
            color: to_grayscale_rgba(color),
        });
    }
    if is_dark_neutral_foreground(color)
        && rect.width().abs() <= DARK_RECT_MARK_MAX_PT
        && rect.height().abs() <= DARK_RECT_MARK_MAX_PT
    {
        return Some(DisplayCommand::FillRect {
            rect,
            color: to_black_text_rgba(color),
        });
    }
    None
}

fn convert_raster_grayscale(
    image: &Arc<RasterImageData>,
    cache: &mut RasterCache,
) -> Arc<RasterImageData> {
    if let Some(entries) = cache.get(&image.id) {
        for (src, gray) in entries {
            if Arc::ptr_eq(src, image) || src.as_ref() == image.as_ref() {
                return Arc::clone(gray);
            }
        }
    }

    let mut rgba8 = Vec::with_capacity(image.rgba8.len());
    let (chunks, remainder) = image.rgba8.as_chunks::<4>();
    for px in chunks {
        let y = bt709_luminance(px[0], px[1], px[2]);
        rgba8.extend_from_slice(&[y, y, y, px[3]]);
    }
    rgba8.extend_from_slice(remainder);

    let mut id = fnv1a_raster_id(image.width_px, image.height_px, &rgba8);
    if id == image.id {
        id ^= 1;
    }

    let converted = Arc::new(RasterImageData {
        id,
        width_px: image.width_px,
        height_px: image.height_px,
        rgba8: Arc::from(rgba8),
    });
    cache
        .entry(image.id)
        .or_default()
        .push((Arc::clone(image), Arc::clone(&converted)));
    converted
}

fn fnv1a_raster_id(width_px: u32, height_px: u32, rgba8: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for byte in b"ROCX_PRINT_GRAY_V1"
        .iter()
        .chain(width_px.to_le_bytes().iter())
        .chain(height_px.to_le_bytes().iter())
        .chain(rgba8.iter())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

#[cfg(test)]
mod tests;
