//! Deterministic SmartArt (`dgm:`) vector synthesis for all 6 layouts and 6 theme palettes.

use std::sync::Arc;

use kurbo::{Affine, BezPath, Point, Rect, RoundedRect, Shape};
use rocx_contracts::{
    ImageEffectsSpec, NodeId, PartId, ShapeStrokeDash, SmartArtColorPalette, SmartArtLayoutKind,
};
use rocx_fonts::{FontFallbackSpec, ShapingOptions, TextMeasurer};
use rocx_store::{OoxmlPackage, SmartArtNode, SmartArtSpec, read_smartart_spec};
use unicode_script::Script;

use crate::cascade::{UnderlineStyle, VerticalAlign};
use crate::model::{
    DrawingStyleExtras, GlyphPositionSlot, PositionedRun, PositionedRunExtras, PositionedRunKind,
    ShapeFill, shift_drawing_style_extras,
};
use crate::text_effects::{LegacyTextEffects, TextWarpSpec};
use crate::theme::{RgbColor, ThemeCatalog, apply_theme_tint_shade};

/// Embedded image metadata for a `<pic:pic>` child inside a composite `<wpg:wgp>` / `<wpc:wpc>` drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagramShapeImage {
    /// Relationship identifier (`r:embed`) referencing the image media part.
    pub embed_rel_id: Arc<str>,
    /// Source crop fractions (`a:srcRect`).
    pub crop: crate::drawing::CropRectFraction,
    /// Opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Clockwise rotation in degrees.
    pub rotation_deg: f64,
    /// Horizontal flip (`a:xfrm/@flipH`).
    pub flip_h: bool,
    /// Vertical flip (`a:xfrm/@flipV`).
    pub flip_v: bool,
    /// Optional DrawingML image effects.
    pub image_effects: Option<ImageEffectsSpec>,
    /// Optional unrotated image bounds when `DiagramShapeBox::rect` holds a rotated vector AABB.
    pub unrotated_image_rect: Option<Rect>,
}

/// One synthesized vector node or connector shape inside a SmartArt [`crate::model::DrawingBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct DiagramShapeBox {
    /// Bounding rectangle in page points.
    pub rect: Rect,
    /// Optional vector geometry path in page points (`None` paints `rect`).
    pub vector_path: Option<BezPath>,
    /// Optional solid fill color.
    pub fill_color: Option<RgbColor>,
    /// Optional solid stroke color.
    pub stroke_color: Option<RgbColor>,
    /// Stroke width in points.
    pub stroke_width_pt: f64,
    /// Stroke dash pattern (`Solid` by default).
    pub stroke_dash: ShapeStrokeDash,
    /// Fitted text runs positioned inside this shape.
    pub runs: Vec<PositionedRun>,
    /// Optional embedded picture payload for composite `<pic:pic>` children.
    pub image: Option<Box<DiagramShapeImage>>,
    /// Optional non-solid gradient, pattern, or bitmap fill.
    pub shape_fill: Option<Box<ShapeFill>>,
    /// Optional DrawingML WordArt text warp (`a:bodyPr/a:prstTxWarp`).
    pub text_warp: Option<Arc<TextWarpSpec>>,
    /// Optional extended DrawingML styling, subpaths, arrowheads, strokes, effects, and textbox blocks.
    pub style_extras: Option<Arc<DrawingStyleExtras>>,
}

/// Shifts a slice of [`DiagramShapeBox`]es by `(dx, dy)` in page points.
pub(crate) fn shift_diagram_shapes(shapes: &mut [DiagramShapeBox], dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    let tr = Affine::translate((dx, dy));
    for shape in shapes {
        shape.rect = Rect::new(
            shape.rect.x0 + dx,
            shape.rect.y0 + dy,
            shape.rect.x1 + dx,
            shape.rect.y1 + dy,
        );
        if let Some(vp) = &mut shape.vector_path {
            vp.apply_affine(tr);
        }
        for run in &mut shape.runs {
            run.x_pt += dx;
            run.baseline_y_pt += dy;
            for g in Arc::make_mut(&mut run.glyphs) {
                g.x_pt += dx as f32;
                g.y_pt += dy as f32;
            }
        }
        if let Some(img) = &mut shape.image
            && let Some(ir) = &mut img.unrotated_image_rect
        {
            *ir = Rect::new(ir.x0 + dx, ir.y0 + dy, ir.x1 + dx, ir.y1 + dy);
        }
        if let Some(ex) = &mut shape.style_extras {
            shift_drawing_style_extras(Arc::make_mut(ex), dx, dy);
        }
    }
}

#[derive(Clone, Copy)]
struct PaletteColors {
    fills: [RgbColor; 6],
    strokes: [RgbColor; 6],
    connector: RgbColor,
    stroke_width_pt: f64,
}

fn theme_accent_or(theme: &ThemeCatalog, token: &str, fallback: RgbColor) -> RgbColor {
    theme.resolve_color(token).unwrap_or(fallback)
}

fn darken_for_stroke(fill: RgbColor) -> RgbColor {
    apply_theme_tint_shade(fill, None, Some("80000"))
}

fn resolve_palette_colors(palette: SmartArtColorPalette, theme: &ThemeCatalog) -> PaletteColors {
    let a1 = theme_accent_or(theme, "accent1", RgbColor::new(0x44, 0x72, 0xC4));
    let a2 = theme_accent_or(theme, "accent2", RgbColor::new(0xED, 0x7D, 0x31));
    let a3 = theme_accent_or(theme, "accent3", RgbColor::new(0x70, 0xAD, 0x47));
    let a4 = theme_accent_or(theme, "accent4", RgbColor::new(0xFF, 0xC0, 0x00));
    let a5 = theme_accent_or(theme, "accent5", RgbColor::new(0x5B, 0x9B, 0xD5));
    let a6 = theme_accent_or(theme, "accent6", RgbColor::new(0xA5, 0xA5, 0xA5));

    match palette {
        SmartArtColorPalette::Accent1 => {
            let fills = [
                a1,
                apply_theme_tint_shade(a1, Some("CCCCCC"), None),
                apply_theme_tint_shade(a1, None, Some("D9000")),
                apply_theme_tint_shade(a1, Some("99999"), None),
                apply_theme_tint_shade(a1, None, Some("B3000")),
                apply_theme_tint_shade(a1, Some("66666"), None),
            ];
            PaletteColors {
                fills,
                strokes: fills.map(darken_for_stroke),
                connector: darken_for_stroke(a1),
                stroke_width_pt: 1.0,
            }
        }
        SmartArtColorPalette::Colorful => {
            let fills = [a1, a2, a3, a4, a5, a6];
            PaletteColors {
                fills,
                strokes: fills.map(darken_for_stroke),
                connector: RgbColor::new(0x4B, 0x55, 0x63),
                stroke_width_pt: 1.0,
            }
        }
        SmartArtColorPalette::Accent2 => {
            let fills = [
                a2,
                apply_theme_tint_shade(a2, Some("CCCCCC"), None),
                apply_theme_tint_shade(a2, None, Some("D9000")),
                apply_theme_tint_shade(a2, Some("99999"), None),
                apply_theme_tint_shade(a2, None, Some("B3000")),
                apply_theme_tint_shade(a2, Some("66666"), None),
            ];
            PaletteColors {
                fills,
                strokes: fills.map(darken_for_stroke),
                connector: darken_for_stroke(a2),
                stroke_width_pt: 1.0,
            }
        }
        SmartArtColorPalette::Accent3 => {
            let fills = [
                a3,
                apply_theme_tint_shade(a3, Some("CCCCCC"), None),
                apply_theme_tint_shade(a3, None, Some("D9000")),
                apply_theme_tint_shade(a3, Some("99999"), None),
                apply_theme_tint_shade(a3, None, Some("B3000")),
                apply_theme_tint_shade(a3, Some("66666"), None),
            ];
            PaletteColors {
                fills,
                strokes: fills.map(darken_for_stroke),
                connector: darken_for_stroke(a3),
                stroke_width_pt: 1.0,
            }
        }
        SmartArtColorPalette::Monochrome => {
            let fills = [
                RgbColor::new(0x37, 0x41, 0x51),
                RgbColor::new(0x4B, 0x55, 0x63),
                RgbColor::new(0x6B, 0x72, 0x80),
                RgbColor::new(0x9C, 0xA3, 0xAF),
                RgbColor::new(0xD1, 0xD5, 0xDB),
                RgbColor::new(0xE5, 0xE7, 0xEB),
            ];
            PaletteColors {
                fills,
                strokes: [RgbColor::new(0x1F, 0x29, 0x37); 6],
                connector: RgbColor::new(0x37, 0x41, 0x51),
                stroke_width_pt: 1.0,
            }
        }
        SmartArtColorPalette::HighContrast => PaletteColors {
            fills: [
                RgbColor::new(0x11, 0x18, 0x27),
                RgbColor::new(0x1E, 0x3A, 0x8A),
                RgbColor::new(0x0F, 0x17, 0x2A),
                RgbColor::new(0x31, 0x2E, 0x81),
                RgbColor::new(0x14, 0x53, 0x2D),
                RgbColor::new(0x11, 0x18, 0x27),
            ],
            strokes: [RgbColor::new(0xFA, 0xCC, 0x15); 6],
            connector: RgbColor::new(0x11, 0x18, 0x27),
            stroke_width_pt: 1.75,
        },
    }
}

fn contrasting_text_color(fill: RgbColor) -> RgbColor {
    let lum = 0.2126 * f64::from(fill.r) + 0.7152 * f64::from(fill.g) + 0.0722 * f64::from(fill.b);
    if lum > 152.0 {
        RgbColor::new(0x11, 0x18, 0x27)
    } else {
        RgbColor::new(0xFF, 0xFF, 0xFF)
    }
}

struct SynthCtx<'a> {
    part_id: &'a PartId,
    drawing_id: NodeId,
    measurer: Option<&'a dyn TextMeasurer>,
    colors: PaletteColors,
}

impl SynthCtx<'_> {
    fn style_for(&self, index: usize) -> (RgbColor, RgbColor, RgbColor) {
        let fill = self.colors.fills[index % 6];
        let stroke = self.colors.strokes[index % 6];
        let text = contrasting_text_color(fill);
        (fill, stroke, text)
    }
}

pub(crate) fn shape_text_line(
    measurer: &dyn TextMeasurer,
    text: &str,
    font_size_pt: f64,
    bold: bool,
) -> Option<rocx_fonts::ShapedRun> {
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        east_asia: None,
        cs: Some("Calibri"),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt,
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold,
        italic: false,
        small_caps: false,
        ..ShapingOptions::default()
    };
    measurer
        .shape_text(text, &spec, false, Script::Common, &opts)
        .ok()
}

fn build_positioned_line(
    ctx: &SynthCtx<'_>,
    text: &str,
    shaped: &rocx_fonts::ShapedRun,
    pos: (f64, f64),
    font_size_pt: f32,
    color: RgbColor,
) -> PositionedRun {
    let (x_pt, baseline_y_pt) = pos;
    let mut pen_x = 0.0_f64;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: (x_pt + pen_x + g.x_offset_pt) as f32,
            y_pt: (baseline_y_pt + g.y_offset_pt) as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    let width = if glyphs.is_empty() {
        shaped.width_pt
    } else {
        pen_x
    };
    let ascent = shaped.ascent_pt.max(0.7 * f64::from(font_size_pt));
    let descent = shaped.descent_pt.max(0.18 * f64::from(font_size_pt));
    PositionedRun {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.drawing_id,
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt,
        baseline_y_pt,
        width_pt: width,
        ascent_pt: ascent,
        descent_pt: descent,
        font_key: shaped.font_key,
        font_size_pt,
        synthesis: shaped.synthesis,
        color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(
            None,
            (!text.is_empty()).then(|| Arc::new(text.to_owned())),
            None,
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    }
}

fn wrap_label_lines(
    measurer: &dyn TextMeasurer,
    text: &str,
    max_w: f64,
    font_size_pt: f64,
) -> Vec<(String, rocx_fonts::ShapedRun)> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut current = String::new();
        for word in trimmed.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_owned()
            } else {
                format!("{current} {word}")
            };
            let fits = shape_text_line(measurer, &candidate, font_size_pt, true)
                .is_some_and(|s| s.width_pt <= max_w);
            if fits || current.is_empty() {
                current = candidate;
            } else if let Some(shaped) = shape_text_line(measurer, &current, font_size_pt, true) {
                out.push((current, shaped));
                current = word.to_owned();
                if out.len() >= 3 {
                    break;
                }
            }
        }
        if !current.is_empty()
            && out.len() < 3
            && let Some(shaped) = shape_text_line(measurer, &current, font_size_pt, true)
        {
            out.push((current, shaped));
        }
        if out.len() >= 3 {
            break;
        }
    }
    out
}

fn fit_label_runs(
    ctx: &SynthCtx<'_>,
    label: &str,
    box_rect: Rect,
    color: RgbColor,
) -> Vec<PositionedRun> {
    let Some(measurer) = ctx.measurer else {
        return Vec::new();
    };
    let clean = label.trim();
    if clean.is_empty() || box_rect.width() <= 8.0 || box_rect.height() <= 8.0 {
        return Vec::new();
    }
    let avail_w = (box_rect.width() - 8.0).max(4.0);
    let avail_h = (box_rect.height() - 6.0).max(4.0);
    let mut size_pt = (avail_h * 0.34).clamp(6.0, 12.0);

    let mut chosen = wrap_label_lines(measurer, clean, avail_w, size_pt);
    while size_pt > 6.0
        && (chosen.iter().any(|(_, s)| s.width_pt > avail_w)
            || (chosen.len() as f64) * (size_pt * 1.25) > avail_h)
    {
        size_pt = (size_pt - 1.0).max(6.0);
        chosen = wrap_label_lines(measurer, clean, avail_w, size_pt);
    }

    if chosen.is_empty() {
        return Vec::new();
    }
    let line_h = size_pt * 1.22;
    let total_h = (chosen.len() as f64) * line_h;
    let start_y = box_rect.center().y - 0.5 * total_h + size_pt * 0.82;
    let cx = box_rect.center().x;

    chosen
        .into_iter()
        .enumerate()
        .map(|(i, (line_text, shaped))| {
            let line_w = shaped.width_pt;
            let x_pt = cx - 0.5 * line_w;
            let baseline_y_pt = start_y + (i as f64) * line_h;
            build_positioned_line(ctx, &line_text, &shaped, (x_pt, baseline_y_pt), size_pt as f32, color)
        })
        .collect()
}

fn format_node_with_children(node: &SmartArtNode) -> String {
    if node.children.is_empty() {
        return node.label.clone();
    }
    let sub: Vec<&str> = node
        .children
        .iter()
        .take(2)
        .map(|c| c.label.as_str())
        .collect();
    format!("{}\n{}", node.label, sub.join(" · "))
}

fn rounded_card_box(
    ctx: &SynthCtx<'_>,
    rect: Rect,
    radius: f64,
    color_idx: usize,
    label: &str,
) -> DiagramShapeBox {
    let (fill, stroke, text_color) = ctx.style_for(color_idx);
    let r = radius.min(0.45 * rect.width().min(rect.height())).max(0.0);
    let path = RoundedRect::from_rect(rect, r).to_path(0.25);
    let runs = fit_label_runs(ctx, label, rect, text_color);
    DiagramShapeBox {
        rect,
        vector_path: Some(path),
        fill_color: Some(fill),
        stroke_color: Some(stroke),
        stroke_width_pt: ctx.colors.stroke_width_pt,
        stroke_dash: ShapeStrokeDash::Solid,
        runs,
        image: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    }
}

fn build_arrow_shapes(from: Point, to: Point, color: RgbColor) -> Vec<DiagramShapeBox> {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = (dx * dx + dy * dy).sqrt();
    if !len.is_finite() || len <= 2.0 {
        return Vec::new();
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (len * 0.35).clamp(4.0, 8.0);
    let head_half_w = head_len * 0.55;
    let shaft_end = Point::new(to.x - ux * head_len * 0.75, to.y - uy * head_len * 0.75);

    let mut shaft = BezPath::new();
    shaft.move_to(from);
    shaft.line_to(shaft_end);

    let base = Point::new(to.x - ux * head_len, to.y - uy * head_len);
    let px = -uy * head_half_w;
    let py = ux * head_half_w;
    let mut head = BezPath::new();
    head.move_to(to);
    head.line_to(Point::new(base.x + px, base.y + py));
    head.line_to(Point::new(base.x - px, base.y - py));
    head.close_path();

    vec![
        DiagramShapeBox {
            rect: shaft.bounding_box(),
            vector_path: Some(shaft),
            fill_color: None,
            stroke_color: Some(color),
            stroke_width_pt: 1.5,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        },
        DiagramShapeBox {
            rect: head.bounding_box(),
            vector_path: Some(head),
            fill_color: Some(color),
            stroke_color: None,
            stroke_width_pt: 0.0,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        },
    ]
}

fn synthesize_block_list(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = if n <= 2 {
        n
    } else if bounds.width() >= bounds.height() * 1.15 {
        ((n as f64).sqrt().ceil() as usize).clamp(2, 4)
    } else {
        ((n as f64).sqrt().ceil() as usize).clamp(1, 3)
    };
    let rows = n.div_ceil(cols);
    let gap = 8.0_f64.min(bounds.width().min(bounds.height()) * 0.08);
    let cell_w = ((bounds.width() - gap * ((cols - 1) as f64)) / (cols as f64)).max(4.0);
    let cell_h = ((bounds.height() - gap * ((rows - 1) as f64)) / (rows as f64)).max(4.0);

    let mut out = Vec::with_capacity(n);
    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = bounds.x0 + (c as f64) * (cell_w + gap);
        let y0 = bounds.y0 + (r as f64) * (cell_h + gap);
        let card = Rect::new(x0, y0, x0 + cell_w, y0 + cell_h);
        out.push(rounded_card_box(
            ctx,
            card,
            6.0,
            idx,
            &format_node_with_children(node),
        ));
    }
    out
}

fn synthesize_process(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = n.clamp(1, 5);
    let rows = n.div_ceil(cols);
    let gap_x = (bounds.width() * 0.04).clamp(10.0, 22.0);
    let gap_y = 10.0;
    let box_w = ((bounds.width() - gap_x * ((cols - 1) as f64)) / (cols as f64)).max(6.0);
    let box_h = ((bounds.height() - gap_y * ((rows - 1) as f64)) / (rows as f64))
        .min(bounds.height() * 0.72)
        .max(6.0);
    let row_y_offset = if rows == 1 {
        0.5 * (bounds.height() - box_h)
    } else {
        0.0
    };

    let mut out = Vec::new();
    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = bounds.x0 + (c as f64) * (box_w + gap_x);
        let y0 = bounds.y0 + row_y_offset + (r as f64) * (box_h + gap_y);
        let card = Rect::new(x0, y0, x0 + box_w, y0 + box_h);
        out.push(rounded_card_box(
            ctx,
            card,
            6.0,
            idx,
            &format_node_with_children(node),
        ));
        if idx + 1 < n && c + 1 < cols {
            let from = Point::new(card.x1 + 2.0, card.center().y);
            let to = Point::new(card.x1 + gap_x - 2.0, card.center().y);
            out.extend(build_arrow_shapes(from, to, ctx.colors.connector));
        }
    }
    out
}

fn synthesize_cycle(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let center = bounds.center();
    if n == 1 {
        let w = (bounds.width() * 0.45).max(12.0);
        let h = (bounds.height() * 0.36).max(12.0);
        let card = Rect::new(
            center.x - 0.5 * w,
            center.y - 0.5 * h,
            center.x + 0.5 * w,
            center.y + 0.5 * h,
        );
        return vec![rounded_card_box(
            ctx,
            card,
            h * 0.5,
            0,
            &format_node_with_children(&nodes[0]),
        )];
    }

    let node_w = (bounds.width() * 0.28).clamp(16.0, 96.0);
    let node_h = (bounds.height() * 0.22).clamp(14.0, 48.0);
    let rx = (0.5 * bounds.width() - 0.5 * node_w - 4.0).max(8.0);
    let ry = (0.5 * bounds.height() - 0.5 * node_h - 4.0).max(8.0);

    let mut rects = Vec::with_capacity(n);
    for i in 0..n {
        let theta =
            -std::f64::consts::FRAC_PI_2 + (i as f64) * (2.0 * std::f64::consts::PI / (n as f64));
        let cx = center.x + rx * theta.cos();
        let cy = center.y + ry * theta.sin();
        rects.push(Rect::new(
            cx - 0.5 * node_w,
            cy - 0.5 * node_h,
            cx + 0.5 * node_w,
            cy + 0.5 * node_h,
        ));
    }

    let mut out = Vec::new();
    for i in 0..n {
        let a = rects[i].center();
        let b = rects[(i + 1) % n].center();
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist > node_w.min(node_h) {
            let inset = (node_w.min(node_h) * 0.52).min(dist * 0.35);
            let ux = dx / dist;
            let uy = dy / dist;
            let from = Point::new(a.x + ux * inset, a.y + uy * inset);
            let to = Point::new(b.x - ux * inset, b.y - uy * inset);
            out.extend(build_arrow_shapes(from, to, ctx.colors.connector));
        }
    }
    for (idx, (node, rect)) in nodes.iter().zip(rects).enumerate() {
        out.push(rounded_card_box(
            ctx,
            rect,
            8.0,
            idx,
            &format_node_with_children(node),
        ));
    }
    out
}

struct HierLayoutNode<'a> {
    node: &'a SmartArtNode,
    depth: usize,
    weight: f64,
    rect: Rect,
    children: Vec<HierLayoutNode<'a>>,
}

fn build_hier_tree<'a>(
    node: &'a SmartArtNode,
    depth: usize,
    max_depth: &mut usize,
) -> HierLayoutNode<'a> {
    *max_depth = (*max_depth).max(depth);
    let children: Vec<HierLayoutNode<'a>> = if depth < 6 {
        node.children
            .iter()
            .map(|c| build_hier_tree(c, depth + 1, max_depth))
            .collect()
    } else {
        Vec::new()
    };
    let weight = if children.is_empty() {
        1.0
    } else {
        children.iter().map(|c| c.weight).sum::<f64>().max(1.0)
    };
    HierLayoutNode {
        node,
        depth,
        weight,
        rect: Rect::ZERO,
        children,
    }
}

fn assign_hier_rects(
    tree: &mut HierLayoutNode<'_>,
    x0: f64,
    span_w: f64,
    bounds: Rect,
    level_h: f64,
    gap_y: f64,
) {
    let level_idx = tree.depth.saturating_sub(1);
    let y0 = bounds.y0 + (level_idx as f64) * (level_h + gap_y);
    let card_w = (span_w - 6.0).clamp(10.0, span_w.max(10.0));
    let cx = x0 + 0.5 * span_w;
    tree.rect = Rect::new(cx - 0.5 * card_w, y0, cx + 0.5 * card_w, y0 + level_h);

    let total_w = tree.weight.max(1.0);
    let mut cursor_x = x0;
    for child in &mut tree.children {
        let child_span = span_w * (child.weight / total_w);
        assign_hier_rects(child, cursor_x, child_span, bounds, level_h, gap_y);
        cursor_x += child_span;
    }
}

fn collect_hier_shapes(
    tree: &HierLayoutNode<'_>,
    ctx: &SynthCtx<'_>,
    connectors: &mut Vec<DiagramShapeBox>,
    cards: &mut Vec<DiagramShapeBox>,
) {
    let parent_bot = Point::new(tree.rect.center().x, tree.rect.y1);
    for child in &tree.children {
        let child_top = Point::new(child.rect.center().x, child.rect.y0);
        let mid_y = 0.5 * (parent_bot.y + child_top.y);
        let mut elbow = BezPath::new();
        elbow.move_to(parent_bot);
        elbow.line_to(Point::new(parent_bot.x, mid_y));
        elbow.line_to(Point::new(child_top.x, mid_y));
        elbow.line_to(child_top);
        connectors.push(DiagramShapeBox {
            rect: elbow.bounding_box(),
            vector_path: Some(elbow),
            fill_color: None,
            stroke_color: Some(ctx.colors.connector),
            stroke_width_pt: 1.25,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
        collect_hier_shapes(child, ctx, connectors, cards);
    }
    cards.push(rounded_card_box(
        ctx,
        tree.rect,
        5.0,
        tree.depth.saturating_sub(1),
        &tree.node.label,
    ));
}

fn synthesize_hierarchy(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let mut max_depth = 1usize;
    let mut forest: Vec<HierLayoutNode<'_>> = nodes
        .iter()
        .map(|n| build_hier_tree(n, 1, &mut max_depth))
        .collect();
    let total_weight: f64 = forest.iter().map(|t| t.weight).sum::<f64>().max(1.0);
    let gap_y = (bounds.height() * 0.06).clamp(8.0, 20.0);
    let level_h =
        ((bounds.height() - gap_y * ((max_depth - 1) as f64)) / (max_depth as f64)).max(8.0);

    let mut cursor_x = bounds.x0;
    for tree in &mut forest {
        let span_w = bounds.width() * (tree.weight / total_weight);
        assign_hier_rects(tree, cursor_x, span_w, bounds, level_h, gap_y);
        cursor_x += span_w;
    }

    let mut connectors = Vec::new();
    let mut cards = Vec::new();
    for tree in &forest {
        collect_hier_shapes(tree, ctx, &mut connectors, &mut cards);
    }
    connectors.extend(cards);
    connectors
}

fn synthesize_matrix(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = 2usize;
    let rows = n.div_ceil(cols).max(2);
    let gap = 8.0_f64.min(bounds.width().min(bounds.height()) * 0.08);
    let cell_w = ((bounds.width() - gap * ((cols - 1) as f64)) / (cols as f64)).max(6.0);
    let cell_h = ((bounds.height() - gap * ((rows - 1) as f64)) / (rows as f64)).max(6.0);

    let mut out = Vec::new();
    // Subtle cross-axis divider inside the 2x2 matrix.
    let mut h_axis = BezPath::new();
    h_axis.move_to(Point::new(bounds.x0, bounds.center().y));
    h_axis.line_to(Point::new(bounds.x1, bounds.center().y));
    let mut v_axis = BezPath::new();
    v_axis.move_to(Point::new(bounds.center().x, bounds.y0));
    v_axis.line_to(Point::new(bounds.center().x, bounds.y1));
    for axis in [h_axis, v_axis] {
        out.push(DiagramShapeBox {
            rect: axis.bounding_box(),
            vector_path: Some(axis),
            fill_color: None,
            stroke_color: Some(ctx.colors.connector),
            stroke_width_pt: 0.75,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = bounds.x0 + (c as f64) * (cell_w + gap);
        let y0 = bounds.y0 + (r as f64) * (cell_h + gap);
        let card = Rect::new(x0, y0, x0 + cell_w, y0 + cell_h);
        out.push(rounded_card_box(
            ctx,
            card,
            5.0,
            idx,
            &format_node_with_children(node),
        ));
    }
    out
}

fn synthesize_pyramid(
    nodes: &[SmartArtNode],
    bounds: Rect,
    ctx: &SynthCtx<'_>,
) -> Vec<DiagramShapeBox> {
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let gap_y = (bounds.height() * 0.025).clamp(2.0, 6.0);
    let total_gap = gap_y * ((n - 1) as f64);
    let band_h = ((bounds.height() - total_gap) / (n as f64)).max(4.0);
    let cx = bounds.center().x;
    let base_half_w = 0.5 * bounds.width();

    let mut out = Vec::with_capacity(n);
    for (idx, node) in nodes.iter().enumerate() {
        let top_frac = (idx as f64) / (n as f64);
        let bot_frac = ((idx + 1) as f64) / (n as f64);
        let y0 = bounds.y0 + (idx as f64) * (band_h + gap_y);
        let y1 = y0 + band_h;
        let top_hw = base_half_w * top_frac;
        let bot_hw = base_half_w * bot_frac;

        let mut trap = BezPath::new();
        if idx == 0 && top_hw <= 0.5 {
            trap.move_to(Point::new(cx, y0));
            trap.line_to(Point::new(cx + bot_hw, y1));
            trap.line_to(Point::new(cx - bot_hw, y1));
            trap.close_path();
        } else {
            trap.move_to(Point::new(cx - top_hw, y0));
            trap.line_to(Point::new(cx + top_hw, y0));
            trap.line_to(Point::new(cx + bot_hw, y1));
            trap.line_to(Point::new(cx - bot_hw, y1));
            trap.close_path();
        }
        let (fill, stroke, text_color) = ctx.style_for(idx);
        let text_half_w = ((top_hw + bot_hw) * 0.45).max(8.0);
        let text_rect = Rect::new(cx - text_half_w, y0, cx + text_half_w, y1);
        let runs = fit_label_runs(ctx, &format_node_with_children(node), text_rect, text_color);
        out.push(DiagramShapeBox {
            rect: trap.bounding_box(),
            vector_path: Some(trap),
            fill_color: Some(fill),
            stroke_color: Some(stroke),
            stroke_width_pt: ctx.colors.stroke_width_pt,
            stroke_dash: ShapeStrokeDash::Solid,
            runs,
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }
    out
}

/// Synthesizes deterministic vector [`DiagramShapeBox`]es for any [`SmartArtSpec`] within `bounds`.
#[must_use]
pub fn synthesize_smartart_shapes(
    spec: &SmartArtSpec,
    bounds: Rect,
    theme: &ThemeCatalog,
    measurer: Option<&dyn TextMeasurer>,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Vec<DiagramShapeBox> {
    if !bounds.x0.is_finite()
        || !bounds.y0.is_finite()
        || !bounds.x1.is_finite()
        || !bounds.y1.is_finite()
        || bounds.width() <= 1.0
        || bounds.height() <= 1.0
        || spec.nodes.is_empty()
    {
        return Vec::new();
    }
    let pad = 6.0_f64.min(0.1 * bounds.width().min(bounds.height()));
    let inner = Rect::new(
        bounds.x0 + pad,
        bounds.y0 + pad,
        (bounds.x1 - pad).max(bounds.x0 + pad + 1.0),
        (bounds.y1 - pad).max(bounds.y0 + pad + 1.0),
    );
    let ctx = SynthCtx {
        part_id,
        drawing_id,
        measurer,
        colors: resolve_palette_colors(spec.palette, theme),
    };
    match spec.layout {
        SmartArtLayoutKind::BasicBlockList => synthesize_block_list(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::BasicProcess => synthesize_process(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::BasicCycle => synthesize_cycle(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::Hierarchy => synthesize_hierarchy(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::BasicMatrix => synthesize_matrix(&spec.nodes, inner, &ctx),
        SmartArtLayoutKind::BasicPyramid => synthesize_pyramid(&spec.nodes, inner, &ctx),
    }
}

/// Resolves and synthesizes SmartArt shapes directly from an OPC package `<w:drawing>` node.
pub(crate) fn resolve_smartart_diagram_shapes(
    pkg: Option<&OoxmlPackage>,
    part_id: &PartId,
    drawing_id: NodeId,
    local_rect: Rect,
    theme: &ThemeCatalog,
    measurer: Option<&dyn TextMeasurer>,
) -> Arc<[DiagramShapeBox]> {
    let Some(package) = pkg else {
        return Arc::from([]);
    };
    let Some(spec) = read_smartart_spec(package, part_id, drawing_id) else {
        return Arc::from([]);
    };
    Arc::from(synthesize_smartart_shapes(
        &spec, local_rect, theme, measurer, part_id, drawing_id,
    ))
}
