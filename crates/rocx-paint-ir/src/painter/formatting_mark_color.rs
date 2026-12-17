use super::{
    BlockBox, DARK_CANVAS_PAPER_RGBA, DisplayCommand, FormattingMarkBox, FormattingMarkKind,
    GRAMMAR_WARNING_RGBA, LineBox, MAX_BLOCK_DEPTH, MAX_BREAK_DASH_SEGMENTS, PageDisplayList,
    PageLayout, ParagraphBox, PositionedProofSpan, ProofSeverity, RgbColor, Rgba8,
    SPELL_ERROR_RGBA, STYLE_SUGGESTION_RGBA,
};

pub(super) fn finite_rect_x_span(rect: kurbo::Rect) -> Option<(f64, f64)> {
    if rect.x0.is_finite() && rect.x1.is_finite() && rect.x1 > rect.x0 + 1.0 {
        Some((rect.x0, rect.x1))
    } else {
        None
    }
}

pub(super) fn resolve_line_rule_span(line: &LineBox, para: &ParagraphBox) -> Option<(f64, f64)> {
    finite_rect_x_span(line.rect).or_else(|| finite_rect_x_span(para.content_rect))
}

pub(super) fn emit_formatting_mark_with_color(
    mark: &FormattingMarkBox,
    rule_span: Option<(f64, f64)>,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if !mark.x_pt.is_finite() || !mark.baseline_y_pt.is_finite() || !mark.font_size_pt.is_finite() {
        return;
    }
    let fs = mark.font_size_pt.clamp(6.0, 96.0);
    let stroke_w = (fs * 0.075).clamp(0.65, 2.2);
    match mark.kind {
        FormattingMarkKind::Space => emit_space_dot(mark, fs, mark_color, list),
        FormattingMarkKind::NonBreakingSpace => {
            emit_nbsp_circle(mark, fs, stroke_w, mark_color, list);
        }
        FormattingMarkKind::Tab => emit_tab_arrow(mark, fs, stroke_w, mark_color, list),
        FormattingMarkKind::LineBreak => {
            emit_line_break_arrow(
                mark.x_pt,
                mark.baseline_y_pt,
                fs,
                stroke_w,
                mark_color,
                list,
            );
        }
        FormattingMarkKind::ParagraphMark => {
            emit_pilcrow_mark(
                mark.x_pt,
                mark.baseline_y_pt,
                fs,
                stroke_w,
                mark_color,
                list,
            );
        }
        FormattingMarkKind::PageBreak => {
            emit_break_rule(rule_span, mark, fs, false, stroke_w, mark_color, list);
        }
        FormattingMarkKind::SectionBreak => {
            emit_break_rule(rule_span, mark, fs, true, stroke_w, mark_color, list);
        }
        FormattingMarkKind::BidiControl => {
            emit_bidi_control_tick(
                mark.x_pt,
                mark.baseline_y_pt,
                fs,
                stroke_w,
                mark_color,
                list,
            );
        }
    }
}

pub(super) fn circle_bez_path(cx: f64, cy: f64, r: f64) -> kurbo::BezPath {
    let k = 0.552_284_749_8 * r;
    let mut path = kurbo::BezPath::new();
    path.move_to((cx + r, cy));
    path.curve_to((cx + r, cy + k), (cx + k, cy + r), (cx, cy + r));
    path.curve_to((cx - k, cy + r), (cx - r, cy + k), (cx - r, cy));
    path.curve_to((cx - r, cy - k), (cx - k, cy - r), (cx, cy - r));
    path.curve_to((cx + k, cy - r), (cx + r, cy - k), (cx + r, cy));
    path.close_path();
    path
}

pub(super) fn emit_space_dot(
    mark: &FormattingMarkBox,
    fs: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let half_adv = if mark.advance_pt.is_finite() && mark.advance_pt > 0.0 {
        mark.advance_pt * 0.5
    } else {
        fs * 0.14
    };
    let cx = mark.x_pt + half_adv;
    let cy = mark.baseline_y_pt - fs * 0.30;
    let r = (fs * 0.068).clamp(0.65, 2.4);
    list.push(DisplayCommand::FillPath {
        path: circle_bez_path(cx, cy, r),
        color: mark_color,
    });
}

pub(super) fn emit_nbsp_circle(
    mark: &FormattingMarkBox,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let half_adv = if mark.advance_pt.is_finite() && mark.advance_pt > 0.0 {
        mark.advance_pt * 0.5
    } else {
        fs * 0.16
    };
    let cx = mark.x_pt + half_adv;
    let cy = mark.baseline_y_pt - fs * 0.56;
    let r = (fs * 0.125).clamp(1.1, 3.6);
    list.push(DisplayCommand::StrokePath {
        path: circle_bez_path(cx, cy, r),
        color: mark_color,
        width_pt: (stroke_w * 0.9).max(0.6),
    });
}

pub(super) fn emit_tab_arrow(
    mark: &FormattingMarkBox,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let span = if mark.advance_pt.is_finite() && mark.advance_pt > 2.0 {
        mark.advance_pt
    } else {
        fs * 0.85
    };
    let arrow_len = (fs * 0.85).min((span * 0.78).max(2.5));
    let ax0 = mark.x_pt + ((span - arrow_len) * 0.5).max(0.5);
    let ax1 = ax0 + arrow_len;
    let cy = mark.baseline_y_pt - fs * 0.32;
    let head = (fs * 0.18).min(arrow_len * 0.42).max(1.0);
    let mut path = kurbo::BezPath::new();
    path.move_to((ax0, cy));
    path.line_to((ax1, cy));
    path.move_to((ax1 - head, cy - head));
    path.line_to((ax1, cy));
    path.line_to((ax1 - head, cy + head));
    list.push(DisplayCommand::StrokePath {
        path,
        color: mark_color,
        width_pt: stroke_w,
    });
}

pub(super) fn emit_line_break_arrow(
    x_pt: f64,
    baseline_y_pt: f64,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let cy = baseline_y_pt - fs * 0.26;
    let top_y = baseline_y_pt - fs * 0.58;
    let left_x = x_pt + fs * 0.12;
    let right_x = x_pt + fs * 0.62;
    let head = fs * 0.15;
    let mut path = kurbo::BezPath::new();
    path.move_to((right_x, top_y));
    path.line_to((right_x, cy));
    path.line_to((left_x, cy));
    path.move_to((left_x + head, cy - head));
    path.line_to((left_x, cy));
    path.line_to((left_x + head, cy + head));
    list.push(DisplayCommand::StrokePath {
        path,
        color: mark_color,
        width_pt: stroke_w,
    });
}

pub(super) fn emit_pilcrow_mark(
    x_pt: f64,
    baseline_y_pt: f64,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let left_x = x_pt + fs * 0.12;
    let stem1_x = left_x + fs * 0.28;
    let stem2_x = stem1_x + fs * 0.16;
    let top_y = baseline_y_pt - fs * 0.74;
    let bowl_bot_y = baseline_y_pt - fs * 0.34;
    let bot_y = baseline_y_pt + fs * 0.04;
    let mid_y = (top_y + bowl_bot_y) * 0.5;

    let mut bowl = kurbo::BezPath::new();
    bowl.move_to((stem1_x, top_y));
    bowl.curve_to(
        (left_x - fs * 0.04, top_y),
        (left_x - fs * 0.04, mid_y),
        (left_x, mid_y),
    );
    bowl.curve_to(
        (left_x - fs * 0.04, bowl_bot_y),
        (left_x - fs * 0.04, bowl_bot_y),
        (stem1_x, bowl_bot_y),
    );
    bowl.close_path();
    list.push(DisplayCommand::FillPath {
        path: bowl,
        color: mark_color,
    });

    let mut stems = kurbo::BezPath::new();
    stems.move_to((stem1_x, top_y));
    stems.line_to((stem1_x, bot_y));
    stems.move_to((stem2_x, top_y));
    stems.line_to((stem2_x, bot_y));
    stems.move_to((left_x + fs * 0.14, top_y));
    stems.line_to((stem2_x + stroke_w * 0.35, top_y));
    list.push(DisplayCommand::StrokePath {
        path: stems,
        color: mark_color,
        width_pt: stroke_w,
    });
}

pub(super) fn emit_bidi_control_tick(
    x_pt: f64,
    baseline_y_pt: f64,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let bot_y = baseline_y_pt - fs * 0.14;
    let top_y = baseline_y_pt - fs * 0.72;
    let flag_w = fs * 0.18;
    let mut path = kurbo::BezPath::new();
    path.move_to((x_pt, bot_y));
    path.line_to((x_pt, top_y));
    path.line_to((x_pt + flag_w, top_y + fs * 0.09));
    path.line_to((x_pt, top_y + fs * 0.18));
    list.push(DisplayCommand::StrokePath {
        path,
        color: mark_color,
        width_pt: (stroke_w * 0.9).max(0.6),
    });
}

pub(super) fn emit_break_rule(
    rule_span: Option<(f64, f64)>,
    mark: &FormattingMarkBox,
    fs: f64,
    double_line: bool,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let (x0, x1) = rule_span.unwrap_or_else(|| {
        let adv = if mark.advance_pt.is_finite() && mark.advance_pt > 8.0 {
            mark.advance_pt
        } else {
            72.0
        };
        (mark.x_pt, mark.x_pt + adv)
    });
    let base_y = mark.baseline_y_pt - fs * 0.25;
    let rule_stroke = (stroke_w * 0.85).clamp(0.65, 1.4);
    let dot_len = 2.0;
    let gap_len = 2.5;
    if double_line {
        let half_sep = (fs * 0.11).clamp(1.1, 2.0);
        for y in [base_y - half_sep, base_y + half_sep] {
            let path = build_dotted_rule_path(x0, x1, y, dot_len, gap_len);
            if !path.is_empty() {
                list.push(DisplayCommand::StrokePath {
                    path,
                    color: mark_color,
                    width_pt: rule_stroke,
                });
            }
        }
    } else {
        let path = build_dotted_rule_path(x0, x1, base_y, dot_len, gap_len);
        if !path.is_empty() {
            list.push(DisplayCommand::StrokePath {
                path,
                color: mark_color,
                width_pt: rule_stroke,
            });
        }
    }
}

pub(super) fn build_dotted_rule_path(
    x0: f64,
    x1: f64,
    y_pt: f64,
    dot_len: f64,
    gap_len: f64,
) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    if !x0.is_finite() || !x1.is_finite() || !y_pt.is_finite() || x1 <= x0 + 1.0 {
        return path;
    }
    let step = (dot_len + gap_len).max(1.0);
    let mut x = x0;
    for _ in 0..MAX_BREAK_DASH_SEGMENTS {
        if x >= x1 {
            break;
        }
        let seg_end = (x + dot_len).min(x1);
        path.move_to((x, y_pt));
        path.line_to((seg_end, y_pt));
        x += step;
    }
    path
}

pub(super) fn paint_page_squiggles(
    page: &PageLayout,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_squiggles_in_blocks(&hf.blocks, 0, dark_canvas, list);
        }
    }
    for col in page.columns.iter() {
        collect_squiggles_in_blocks(&col.blocks, 0, dark_canvas, list);
    }
    collect_squiggles_in_blocks(&page.note_separator_blocks, 0, dark_canvas, list);
    collect_squiggles_in_blocks(&page.footnotes, 0, dark_canvas, list);
    collect_squiggles_in_blocks(&page.endnotes, 0, dark_canvas, list);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_squiggles_in_blocks(&drawing.textbox_blocks, 0, dark_canvas, list);
        }
    }
}

pub(super) fn collect_squiggles_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for sq in para.proof_squiggles.iter() {
                    emit_squiggle(sq, dark_canvas, list);
                }
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                            collect_squiggles_in_blocks(
                                &db.textbox_blocks,
                                depth + 1,
                                dark_canvas,
                                list,
                            );
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_squiggles_in_blocks(&cell.blocks, depth + 1, dark_canvas, list);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn emit_squiggle(
    sq: &PositionedProofSpan,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if sq.width_pt <= 0.0 || !sq.width_pt.is_finite() {
        return;
    }
    let base_color = match sq.span.severity {
        ProofSeverity::Error => SPELL_ERROR_RGBA,
        ProofSeverity::Warning => GRAMMAR_WARNING_RGBA,
        ProofSeverity::Suggestion => STYLE_SUGGESTION_RGBA,
    };
    let color = adapt_color_for_dark_canvas(base_color, dark_canvas);
    list.push(DisplayCommand::SpellSquiggle {
        start_x: sq.x_pt,
        end_x: sq.x_pt + sq.width_pt,
        baseline_y: sq.baseline_y_pt,
        color,
    });
}

pub(crate) fn fill_positive_rect(rect: kurbo::Rect, color: Rgba8, list: &mut PageDisplayList) {
    if rect.width() > 0.0 && rect.height() > 0.0 && color.a > 0 {
        list.push(DisplayCommand::FillRect { rect, color });
    }
}

pub(crate) const fn rgb_to_rgba8(c: RgbColor) -> Rgba8 {
    Rgba8::rgb(c.r, c.g, c.b)
}

pub(super) fn relative_luma(c: Rgba8) -> f64 {
    let r = f64::from(c.r) / 255.0;
    let g = f64::from(c.g) / 255.0;
    let b = f64::from(c.b) / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub(super) fn rgb_to_hsl(c: Rgba8) -> (f64, f64, f64) {
    let r = f64::from(c.r) / 255.0;
    let g = f64::from(c.g) / 255.0;
    let b = f64::from(c.b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d <= 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() <= 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

pub(super) fn hue_to_channel(p: f64, q: f64, t: f64) -> f64 {
    let wrapped = t.rem_euclid(1.0);
    if wrapped < 1.0 / 6.0 {
        p + (q - p) * 6.0 * wrapped
    } else if wrapped < 0.5 {
        q
    } else if wrapped < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - wrapped) * 6.0
    } else {
        p
    }
}

pub(super) fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let clamped_s = s.clamp(0.0, 1.0);
    let clamped_l = l.clamp(0.0, 1.0);
    if clamped_s <= 1e-6 {
        let ch = (clamped_l * 255.0).round().clamp(0.0, 255.0) as u8;
        return (ch, ch, ch);
    }
    let q = if clamped_l < 0.5 {
        clamped_l * (1.0 + clamped_s)
    } else {
        clamped_l + clamped_s - clamped_l * clamped_s
    };
    let p = 2.0 * clamped_l - q;
    let r = (hue_to_channel(p, q, h + 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = (hue_to_channel(p, q, h) * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (hue_to_channel(p, q, h - 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    (r, g, b)
}

/// Adapts a foreground ink, border, separator, or hairline color for display on the dark `#1E1E1E`
/// document canvas while preserving bright highlight/accent chroma and passing colors through
/// untouched when `dark_canvas` is `false`.
#[must_use]
pub fn adapt_color_for_dark_canvas(color: Rgba8, dark_canvas: bool) -> Rgba8 {
    if !dark_canvas || color.a == 0 {
        return color;
    }
    let lum = relative_luma(color);
    if lum >= 0.45 {
        return color;
    }
    let (h, s, l) = rgb_to_hsl(color);
    let target_l = if s < 0.15 {
        (0.90 - l * 0.62).clamp(0.62, 0.90)
    } else {
        (0.88 - l * 0.58).clamp(0.58, 0.88)
    };
    let (r, g, b) = hsl_to_rgb(h, s, target_l);
    Rgba8::rgba(r, g, b, color.a)
}

/// Resolves the page paper sheet color for dark canvas rendering, mapping default `#FFFFFF` paper
/// and light neutral backgrounds to `#1E1E1E` while leaving dark backgrounds dark.
#[must_use]
pub fn adapt_paper_color_for_dark_canvas(paper_color: Rgba8, dark_canvas: bool) -> Rgba8 {
    if !dark_canvas || paper_color.a == 0 {
        return paper_color;
    }
    if paper_color == Rgba8::WHITE {
        return DARK_CANVAS_PAPER_RGBA;
    }
    let lum = relative_luma(paper_color);
    if lum < 0.45 {
        return paper_color;
    }
    let (h, s, l) = rgb_to_hsl(paper_color);
    if lum >= 0.85 && s < 0.10 {
        return DARK_CANVAS_PAPER_RGBA;
    }
    let target_l = if lum >= 0.85 {
        0.14
    } else {
        (0.34 - (l - 0.45) * 0.40).clamp(0.14, 0.34)
    };
    let (r, g, b) = hsl_to_rgb(h, s.min(0.45), target_l);
    Rgba8::rgba(r, g, b, paper_color.a)
}

pub(crate) fn adapt_shading_for_dark_canvas(color: Rgba8, dark_canvas: bool) -> Rgba8 {
    if !dark_canvas || color.a == 0 {
        return color;
    }
    let lum = relative_luma(color);
    let (h, s, l) = rgb_to_hsl(color);
    if s < 0.15 {
        if lum >= 0.78 {
            return Rgba8::rgba(0x2A, 0x2A, 0x2A, color.a);
        }
        if lum <= 0.15 {
            return Rgba8::rgba(0x32, 0x32, 0x32, color.a);
        }
        return color;
    }
    if lum >= 0.55 {
        let target_l = (0.34 - (l - 0.55) * 0.25).clamp(0.22, 0.36);
        let (r, g, b) = hsl_to_rgb(h, s, target_l);
        return Rgba8::rgba(r, g, b, color.a);
    }
    color
}
