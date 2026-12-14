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
        DisplayCommand::FillPathBrush(fill) => DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: fill.path.clone(),
            fill_rule: fill.fill_rule,
            brush: convert_brush_grayscale(&fill.brush, cache),
        })),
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
            if !stops.is_empty() && stops.iter().all(|s| is_opaque_or_translucent_white(s.color)) {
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
mod tests {
    use std::sync::Arc;

    use rocx_contracts::PrintColorMode;
    use rocx_paint_ir::kurbo::Shape as _;
    use rocx_paint_ir::{
        DisplayCommand, PageDisplayList, PositionedGlyph, RasterImageData, Rgba8, StrokeDash,
        VariableGlyphRun, kurbo,
    };

    use super::apply_print_color_mode;

    #[test]
    fn print_color_mode_converts_vectors_and_raster_images_via_bt709() {
        let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        // 0: White paper backdrop
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
            color: Rgba8::WHITE,
        });
        // 1: Decorative colored fill (200, 100, 50, 200) -> luma (2126*200 + 7152*100 + 722*50)/10000 = 117
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(72.0, 72.0, 240.0, 144.0),
            color: Rgba8::rgba(200, 100, 50, 200),
        });
        // 2: Thin border rect
        page.push(DisplayCommand::StrokeRect {
            rect: kurbo::Rect::new(72.0, 72.0, 240.0, 144.0),
            color: Rgba8::rgb(40, 120, 220),
            width_pt: 1.0,
        });
        // 3: Colored FillPath
        let mut path = kurbo::BezPath::new();
        path.move_to((100.0, 200.0));
        path.line_to((200.0, 200.0));
        path.line_to((150.0, 260.0));
        path.close_path();
        page.push(DisplayCommand::FillPath {
            path: path.clone(),
            color: Rgba8::rgb(10, 180, 90),
        });
        // 4: Styled path stroke
        page.push(DisplayCommand::StrokePathStyled {
            path,
            color: Rgba8::rgb(0, 128, 255),
            width_pt: 1.0,
            dash: StrokeDash::Dashed,
        });
        // 5: Colored glyph run
        page.push(DisplayCommand::DrawGlyphRun {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::rgb(180, 40, 20),
            glyphs: vec![PositionedGlyph {
                glyph_id: 42,
                x: 80.0,
                y: 110.0,
            }],
        });
        // 6: Styled semi-transparent glyph run
        page.push(DisplayCommand::DrawGlyphRunStyled {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::rgba(20, 80, 200, 150),
            synthesis_flags: 1,
            glyphs: vec![PositionedGlyph {
                glyph_id: 43,
                x: 90.0,
                y: 110.0,
            }],
        });
        // 7: Transparent glyph run (a == 0 preserved in BlackTextOnly)
        page.push(DisplayCommand::DrawGlyphRun {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::rgba(200, 50, 50, 0),
            glyphs: vec![PositionedGlyph {
                glyph_id: 44,
                x: 100.0,
                y: 110.0,
            }],
        });
        // 8: Variable glyph run
        page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: 1,
                size_pt: 12.0,
                color: Rgba8::rgb(100, 150, 200),
                synthesis_flags: 0,
                variations: vec![],
                glyphs: vec![PositionedGlyph {
                    glyph_id: 45,
                    x: 110.0,
                    y: 110.0,
                }],
            },
        )));
        // 9: Raster image (red opaque + green half-alpha)
        let orig_img = Arc::new(RasterImageData {
            id: 77,
            width_px: 2,
            height_px: 1,
            rgba8: Arc::from(vec![255, 0, 0, 255, 0, 255, 0, 128]),
        });
        page.push(DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(72.0, 300.0, 172.0, 350.0),
            image: Arc::clone(&orig_img),
            opacity: 1.0,
        });

        let pages = [page];

        // 1. Color mode is exact bit-identity.
        let color_out = apply_print_color_mode(&pages, PrintColorMode::Color);
        assert_eq!(color_out, pages);
        assert_eq!(color_out[0].content_hash(), pages[0].content_hash());

        // 2. Grayscale converts vectors & images via BT.709 integer luminance, preserving alpha.
        let gray_out = apply_print_color_mode(&pages, PrintColorMode::Grayscale);
        assert_eq!(gray_out.len(), 1);
        match &gray_out[0].commands[1] {
            DisplayCommand::FillRect { color, .. } => {
                assert_eq!(*color, Rgba8::rgba(117, 117, 117, 200));
            }
            other => panic!("expected FillRect, got {other:?}"),
        }
        match &gray_out[0].commands[5] {
            DisplayCommand::DrawGlyphRun { color, .. } => {
                // (2126*180 + 7152*40 + 722*20) / 10000 = 683200 / 10000 = 68
                assert_eq!(*color, Rgba8::rgb(68, 68, 68));
            }
            other => panic!("expected DrawGlyphRun, got {other:?}"),
        }
        match &gray_out[0].commands[9] {
            DisplayCommand::DrawImage { image, .. } => {
                assert_ne!(image.id, orig_img.id);
                assert_eq!(image.rgba8.as_ref(), &[54, 54, 54, 255, 182, 182, 182, 128]);
            }
            other => panic!("expected DrawImage, got {other:?}"),
        }

        // 3. BlackTextOnly forces glyphs to #000000 (preserving a==0), drops colored fills,
        //    retains white paper and grayscale borders/images.
        let black_out = apply_print_color_mode(&pages, PrintColorMode::BlackTextOnly);
        assert_eq!(black_out.len(), 1);
        assert!(matches!(
            black_out[0].commands.first(),
            Some(DisplayCommand::FillRect { color, .. }) if *color == Rgba8::WHITE
        ));
        assert!(
            !black_out[0].commands.iter().any(|cmd| matches!(
                cmd,
                DisplayCommand::FillRect { color, .. } | DisplayCommand::FillPath { color, .. }
                if *color != Rgba8::WHITE
            )),
            "BlackTextOnly must suppress decorative colored fills/shading"
        );
        assert!(
            black_out[0].commands.iter().any(|cmd| matches!(
                cmd,
                DisplayCommand::StrokeRect { color, .. }
                    if color.r == color.g && color.g == color.b
            )),
            "BlackTextOnly must retain borders in grayscale"
        );
        let glyph_colors: Vec<Rgba8> = black_out[0]
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. } => Some(*color),
                DisplayCommand::DrawGlyphRunVariable(run) => Some(run.color),
                _ => None,
            })
            .collect();
        assert_eq!(glyph_colors.len(), 4);
        assert_eq!(glyph_colors[0], Rgba8::rgb(0, 0, 0));
        assert_eq!(glyph_colors[1], Rgba8::rgb(0, 0, 0));
        assert_eq!(glyph_colors[2].a, 0);
        assert_eq!(glyph_colors[3], Rgba8::rgb(0, 0, 0));
        let img_cmd = black_out[0]
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DisplayCommand::DrawImage { image, .. } => Some(image),
                _ => None,
            })
            .expect("image retained");
        assert_eq!(
            img_cmd.rgba8.as_ref(),
            &[54, 54, 54, 255, 182, 182, 182, 128]
        );
    }

    #[test]
    fn grayscale_caches_shared_images_preserves_state_and_handles_empty_input() {
        assert!(apply_print_color_mode(&[], PrintColorMode::Grayscale).is_empty());

        let shared = Arc::new(RasterImageData {
            id: 42,
            width_px: 1,
            height_px: 1,
            rgba8: Arc::from(vec![0, 0, 255, 200]),
        });
        let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        page.push(DisplayCommand::PushClip(kurbo::Rect::new(
            0.0, 0.0, 300.0, 300.0,
        )));
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(10.0, 50.0, 200.0, 51.0),
            color: Rgba8::rgb(0, 0, 255),
        });
        page.push(DisplayCommand::StrokePath {
            path: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0).to_path(0.1),
            color: Rgba8::rgb(10, 20, 30),
            width_pt: 1.0,
        });
        page.push(DisplayCommand::SpellSquiggle {
            start_x: 10.0,
            end_x: 40.0,
            baseline_y: 20.0,
            color: Rgba8::rgb(255, 0, 0),
        });
        page.push(DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(10.0, 60.0, 20.0, 70.0),
            image: Arc::clone(&shared),
            opacity: 1.0,
        });
        page.push(DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(30.0, 60.0, 40.0, 70.0),
            image: shared,
            opacity: 0.8,
        });
        page.push(DisplayCommand::PopClip);

        let gray = apply_print_color_mode(std::slice::from_ref(&page), PrintColorMode::Grayscale);
        let imgs: Vec<&Arc<RasterImageData>> = gray[0]
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DisplayCommand::DrawImage { image, .. } => Some(image),
                _ => None,
            })
            .collect();
        assert_eq!(imgs.len(), 2);
        assert!(Arc::ptr_eq(imgs[0], imgs[1]));
        // (722 * 255) / 10000 = 184110 / 10000 = 18
        assert_eq!(imgs[0].rgba8.as_ref(), &[18, 18, 18, 200]);

        let black = apply_print_color_mode(&[page], PrintColorMode::BlackTextOnly);
        // Thin 1pt horizontal rule retained in grayscale.
        assert!(black[0].commands.iter().any(|cmd| matches!(
            cmd,
            DisplayCommand::FillRect { color, .. } if *color == Rgba8::rgb(18, 18, 18)
        )));
    }

    #[test]
    fn black_text_only_preserves_bullets_small_marks_and_dark_squares_while_dropping_shading() {
        let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
            color: Rgba8::WHITE,
        });
        // Large decorative yellow shading rect -> suppressed.
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(72.0, 72.0, 300.0, 180.0),
            color: Rgba8::rgb(255, 240, 150),
        });
        // Large colored FillPath -> suppressed.
        let mut big_path = kurbo::BezPath::new();
        big_path.move_to((100.0, 200.0));
        big_path.line_to((220.0, 200.0));
        big_path.line_to((160.0, 280.0));
        big_path.close_path();
        page.push(DisplayCommand::FillPath {
            path: big_path,
            color: Rgba8::rgb(20, 160, 220),
        });
        // Black bullet FillPath (6x6 pt) -> retained as black.
        page.push(DisplayCommand::FillPath {
            path: kurbo::Circle::new((80.0, 100.0), 3.0).to_path(0.1),
            color: Rgba8::rgb(20, 20, 20),
        });
        // Small colored bullet FillPath (8x8 pt) -> retained as black.
        page.push(DisplayCommand::FillPath {
            path: kurbo::Circle::new((80.0, 120.0), 4.0).to_path(0.1),
            color: Rgba8::rgb(0, 112, 192),
        });
        // Dark QR/checkbox square FillRect (10x10 pt) -> retained as black.
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(90.0, 140.0, 100.0, 150.0),
            color: Rgba8::rgb(15, 15, 15),
        });
        // Thin 1pt rule -> retained in grayscale.
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(72.0, 160.0, 200.0, 161.0),
            color: Rgba8::rgb(0, 0, 255),
        });

        let black = apply_print_color_mode(&[page], PrintColorMode::BlackTextOnly);
        let cmds = &black[0].commands;
        assert_eq!(
            cmds.iter()
                .filter(|c| matches!(c, DisplayCommand::FillPath { color, .. } if *color == Rgba8::rgb(0, 0, 0)))
                .count(),
            2,
            "both small bullet FillPaths must be preserved in black while large colored FillPath is dropped"
        );
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { rect, color }
                if rect.width() == 10.0 && *color == Rgba8::rgb(0, 0, 0)
        )));
        assert!(!cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { rect, .. } if rect.width() == 228.0
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { rect, color }
                if (rect.height() - 1.0).abs() < 0.01 && *color == Rgba8::rgb(18, 18, 18)
        )));
    }

    #[test]
    fn color_modes_handle_brush_fills_strokes_layers_clips_and_stroked_glyphs() {
        use rocx_paint_ir::{
            BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
            LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeJoin,
            StrokedGlyphRun,
        };

        let mut big_path = kurbo::BezPath::new();
        big_path.move_to((20.0, 20.0));
        big_path.line_to((220.0, 20.0));
        big_path.line_to((220.0, 140.0));
        big_path.line_to((20.0, 140.0));
        big_path.close_path();

        let pat_img = Arc::new(RasterImageData {
            id: 71,
            width_px: 1,
            height_px: 1,
            rgba8: Arc::from(vec![255_u8, 0, 0, 255]),
        });

        let mut page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: big_path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })));
        page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Multiply,
            opacity: 0.9,
            blur_radius_pt: 2.0,
        });
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: big_path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(20.0, 0.0),
                end: kurbo::Point::new(220.0, 0.0),
                spread: BrushSpread::Pad,
                stops: vec![PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(255, 0, 0),
                }],
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: kurbo::Circle::new((50.0, 50.0), 4.0).to_path(0.1),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::RadialGradient {
                center0: kurbo::Point::new(50.0, 50.0),
                radius0: 0.0,
                center1: kurbo::Point::new(50.0, 50.0),
                radius1: 4.0,
                spread: BrushSpread::Pad,
                stops: vec![PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(0, 128, 255),
                }],
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: big_path,
            style: BrushStrokeStyle {
                brush: PaintBrush::Pattern {
                    image: pat_img,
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
                custom_dash: None,
            },
        })));
        page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: 1,
            size_pt: 18.0,
            synthesis_flags: 0,
            variations: Vec::new(),
            glyphs: vec![PositionedGlyph {
                glyph_id: 65,
                x: 40.0,
                y: 80.0,
            }],
            stroke: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::rgb(10, 120, 220)),
                width_pt: 1.5,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        })));
        page.push(DisplayCommand::PopLayer);
        page.push(DisplayCommand::PopClip);

        let gray = apply_print_color_mode(std::slice::from_ref(&page), PrintColorMode::Grayscale);
        assert!(matches!(
            &gray[0].commands[2],
            DisplayCommand::FillPathBrush(f)
                if matches!(&f.brush, PaintBrush::LinearGradient { stops, .. } if stops[0].color == Rgba8::rgb(54, 54, 54))
        ));
        assert!(matches!(
            &gray[0].commands[4],
            DisplayCommand::StrokePathBrush(s)
                if matches!(&s.style.brush, PaintBrush::Pattern { image, .. } if image.rgba8.as_ref() == [54, 54, 54, 255])
        ));
        assert!(matches!(
            &gray[0].commands[5],
            DisplayCommand::StrokeGlyphRun(r)
                if matches!(r.stroke.brush, PaintBrush::Solid(c) if c.r == c.g && c.g == c.b)
        ));

        let black = apply_print_color_mode(&[page], PrintColorMode::BlackTextOnly);
        // Large gradient FillPathBrush was suppressed; small mark & StrokeGlyphRun kept as solid black.
        assert_eq!(black[0].commands.len(), 7);
        assert!(matches!(
            &black[0].commands[2],
            DisplayCommand::FillPathBrush(f)
                if matches!(f.brush, PaintBrush::Solid(Rgba8::BLACK))
        ));
        assert!(matches!(
            &black[0].commands[4],
            DisplayCommand::StrokeGlyphRun(r)
                if matches!(r.stroke.brush, PaintBrush::Solid(Rgba8::BLACK))
        ));
    }
}
