use super::*;

pub(crate) fn drop_caret_window_bounds_px(
    frame: &CanvasRenderFrame,
    caret: rocx_layout::CaretRect,
    bounds: Bounds<Pixels>,
) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
    let zoom = frame.geometry.zoom;
    if !caret.x_pt.is_finite()
        || !caret.top_pt.is_finite()
        || !caret.height_pt.is_finite()
        || caret.height_pt <= 0.0
        || !zoom.is_finite()
        || zoom <= 0.0
    {
        return None;
    }
    let page = frame.geometry.page_screen_rect(caret.page_index)?;
    if !page.screen_x_px.is_finite()
        || !page.screen_y_px.is_finite()
        || !page.visible_y_min_pt.is_finite()
        || !page.visible_y_max_pt.is_finite()
    {
        return None;
    }
    let top_pt = caret.top_pt.max(page.visible_y_min_pt);
    let bot_pt = (caret.top_pt + caret.height_pt).min(page.visible_y_max_pt);
    if bot_pt <= top_pt {
        return None;
    }
    let x = bounds.origin.x + px((page.screen_x_px + caret.x_pt * zoom) as f32);
    let y =
        bounds.origin.y + px((page.screen_y_px + (top_pt - page.visible_y_min_pt) * zoom) as f32);
    let h = ((bot_pt - top_pt) * zoom).max(1.0) as f32;
    let bar = Bounds {
        origin: point(x, y),
        size: size(px(2.0), px(h)),
    };
    let serif = Bounds {
        origin: point(x - px(2.0), y),
        size: size(px(6.0), px(2.0)),
    };
    Some((bar, serif))
}

pub(super) fn paint_text_drop_caret_overlay(
    frame: &CanvasRenderFrame,
    overlay_opt: Option<&TextDropCaretOverlay>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = overlay_opt else {
        return;
    };
    let Some((bar, serif)) = drop_caret_window_bounds_px(frame, overlay.caret, bounds) else {
        return;
    };
    let accent = frame.tokens.drawing_outline;
    window.paint_quad(fill(bar, accent));
    window.paint_quad(fill(serif, accent));
    if overlay.pointer_window_pt_px.0.is_finite() && overlay.pointer_window_pt_px.1.is_finite() {
        let clip = window.content_mask().bounds;
        paint_ruler_drag_readout_pill(
            window,
            cx,
            clip,
            (
                overlay.pointer_window_pt_px.0 + 14.0,
                overlay.pointer_window_pt_px.1 + 16.0,
            ),
            &overlay.tooltip,
            frame.tokens,
        );
    }
}

pub(super) fn paint_table_inserter_guide(
    frame: &CanvasRenderFrame,
    inserter: Option<(usize, TableHandleKind)>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let Some((page_idx, kind)) = inserter else {
        return;
    };
    let Some(pill) = hovered_pill_for_table_handle(&frame.table_handles, page_idx, kind) else {
        return;
    };
    let Some(page) = frame.geometry.page_screen_rect(page_idx) else {
        return;
    };
    let zoom = frame.geometry.zoom.max(0.1);
    let mut color = frame.tokens.drawing_outline;
    color.a = 0.75;
    let rect_pt = match kind {
        TableHandleKind::InsertRow { .. } => {
            if pill.boundary_pt < page.visible_y_min_pt || pill.boundary_pt > page.visible_y_max_pt
            {
                return;
            }
            let h = 1.5 / zoom;
            kurbo::Rect::new(
                pill.guide_span_pt.0,
                pill.boundary_pt - h * 0.5,
                pill.guide_span_pt.1,
                pill.boundary_pt + h * 0.5,
            )
        }
        TableHandleKind::InsertColumn { .. } => {
            let y0 = pill.guide_span_pt.0.max(page.visible_y_min_pt);
            let y1 = pill.guide_span_pt.1.min(page.visible_y_max_pt);
            if y1 <= y0 {
                return;
            }
            let w = 1.5 / zoom;
            kurbo::Rect::new(
                pill.boundary_pt - w * 0.5,
                y0,
                pill.boundary_pt + w * 0.5,
                y1,
            )
        }
        _ => return,
    };
    if let Some(quad_bounds) =
        page_rect_to_window_bounds(&frame.geometry, bounds, page_idx, rect_pt)
    {
        let viewport_clip = window.content_mask().bounds;
        let hide_ws_mask =
            drawing_overlay_band_mask(&frame.geometry, bounds, viewport_clip, page_idx)
                .map(|clipped| ContentMask { bounds: clipped });
        window.with_content_mask(hide_ws_mask, |window| {
            window.paint_quad(fill(quad_bounds, color));
        });
    }
}

pub(super) fn paint_table_resize_overlay(
    frame: &CanvasRenderFrame,
    preview_opt: Option<&(usize, TableResizePreview)>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some((page_idx, preview)) = preview_opt else {
        return;
    };
    let Some(page) = frame.geometry.page_screen_rect(*page_idx) else {
        return;
    };
    let sheet = page_bounds_in_window(bounds, page);
    let viewport_clip = window.content_mask().bounds;
    let visible_sheet = sheet.intersect(&viewport_clip);
    if visible_sheet.is_empty() {
        return;
    }
    let hide_ws_mask = drawing_overlay_band_mask(&frame.geometry, bounds, viewport_clip, *page_idx)
        .map(|clipped| ContentMask { bounds: clipped });
    let mut guide_color = frame.tokens.drawing_outline;
    guide_color.a = 0.85;
    let zoom = frame.geometry.zoom;
    let unit = frame.ruler_unit;

    window.with_content_mask(hide_ws_mask, |window| match preview {
        TableResizePreview::Column {
            guide_x_pt,
            readout_pt,
            ..
        } if guide_x_pt.is_finite() => {
            let line_x = f64::from(f32::from(sheet.origin.x)) + *guide_x_pt * zoom;
            let y0 = f64::from(f32::from(visible_sheet.origin.y));
            let y1 = y0 + f64::from(f32::from(visible_sheet.size.height));
            paint_dashed_vertical_line(window, line_x, y0, y1, guide_color);
            let value = *readout_pt / unit.points_per_major_unit();
            let readout = SharedString::from(format!("{value:.2} {}", unit.suffix()));
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (line_x + 5.0, y0 + 6.0),
                &readout,
                frame.tokens,
            );
        }
        TableResizePreview::Row {
            guide_y_pt,
            height_pt,
            ..
        } if guide_y_pt.is_finite()
            && *guide_y_pt >= page.visible_y_min_pt
            && *guide_y_pt <= page.visible_y_max_pt =>
        {
            let line_y =
                f64::from(f32::from(sheet.origin.y)) + (*guide_y_pt - page.visible_y_min_pt) * zoom;
            let x0 = f64::from(f32::from(visible_sheet.origin.x));
            let x1 = x0 + f64::from(f32::from(visible_sheet.size.width));
            paint_dashed_horizontal_line(window, line_y, x0, x1, guide_color);
            let value = *height_pt / unit.points_per_major_unit();
            let readout = SharedString::from(format!("{value:.2} {}", unit.suffix()));
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (x0 + 6.0, line_y + 4.0),
                &readout,
                frame.tokens,
            );
        }
        _ => {}
    });
}

pub(super) fn paint_ruler_drag_overlay(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(guide) = &frame.ruler_drag_guide else {
        return;
    };
    if guide.is_pull_off_delete || !guide.pos_pt.is_finite() {
        return;
    }
    let Some(page) = frame.geometry.page_screen_rect(guide.page_index) else {
        return;
    };
    let sheet = page_bounds_in_window(bounds, page);
    let viewport_clip = window.content_mask().bounds;
    let visible_sheet = sheet.intersect(&viewport_clip);
    if visible_sheet.is_empty() {
        return;
    }
    let mut guide_color = frame.tokens.drawing_outline;
    guide_color.a = 0.85;
    let zoom = frame.geometry.zoom;

    match guide.axis {
        RulerGuideAxis::Vertical => {
            let line_x = f64::from(f32::from(sheet.origin.x)) + guide.pos_pt * zoom;
            let y0 = f64::from(f32::from(visible_sheet.origin.y));
            let y1 = y0 + f64::from(f32::from(visible_sheet.size.height));
            paint_dashed_vertical_line(window, line_x, y0, y1, guide_color);
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (line_x + 5.0, y0 + 6.0),
                &guide.readout,
                frame.tokens,
            );
        }
        RulerGuideAxis::Horizontal => {
            if guide.pos_pt < page.visible_y_min_pt || guide.pos_pt > page.visible_y_max_pt {
                return;
            }
            let line_y = f64::from(f32::from(sheet.origin.y))
                + (guide.pos_pt - page.visible_y_min_pt) * zoom;
            let x0 = f64::from(f32::from(visible_sheet.origin.x));
            let x1 = x0 + f64::from(f32::from(visible_sheet.size.width));
            paint_dashed_horizontal_line(window, line_y, x0, x1, guide_color);
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (x0 + 6.0, line_y + 4.0),
                &guide.readout,
                frame.tokens,
            );
        }
    }
}

pub(super) fn paint_dashed_vertical_line(
    window: &mut Window,
    x: f64,
    y0: f64,
    y1: f64,
    color: Hsla,
) {
    let mut y = y0;
    for _ in 0..MAX_GUIDE_DASHES {
        if y >= y1 {
            break;
        }
        let dash_h = (y1 - y).min(4.0);
        window.paint_quad(fill(
            Bounds {
                origin: point(px((x - 0.5) as f32), px(y as f32)),
                size: size(px(1.0), px(dash_h as f32)),
            },
            color,
        ));
        y += 8.0;
    }
}

pub(super) fn paint_dashed_horizontal_line(
    window: &mut Window,
    y: f64,
    x0: f64,
    x1: f64,
    color: Hsla,
) {
    let mut x = x0;
    for _ in 0..MAX_GUIDE_DASHES {
        if x >= x1 {
            break;
        }
        let dash_w = (x1 - x).min(4.0);
        window.paint_quad(fill(
            Bounds {
                origin: point(px(x as f32), px((y - 0.5) as f32)),
                size: size(px(dash_w as f32), px(1.0)),
            },
            color,
        ));
        x += 8.0;
    }
}

pub(super) fn paint_ruler_drag_readout_pill(
    window: &mut Window,
    cx: &mut App,
    clip_bounds: Bounds<Pixels>,
    desired_origin: (f64, f64),
    readout: &SharedString,
    tokens: DocumentSurfaceTokens,
) {
    if readout.is_empty() {
        return;
    }
    let text_font = window.text_style().font();
    let text_color = cx.theme().foreground;
    let runs = [TextRun {
        len: readout.len(),
        font: text_font,
        color: text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let shaped = window
        .text_system()
        .shape_line(readout.clone(), px(10.0), &runs, None);
    let pill_w = (f64::from(f32::from(shaped.width)) + 10.0).max(28.0);
    let pill_h = 16.0;
    let clip_x0 = f64::from(f32::from(clip_bounds.origin.x));
    let clip_y0 = f64::from(f32::from(clip_bounds.origin.y));
    let clip_x1 = clip_x0 + f64::from(f32::from(clip_bounds.size.width));
    let clip_y1 = clip_y0 + f64::from(f32::from(clip_bounds.size.height));
    let px_x = safe_clamp_f64(
        desired_origin.0,
        clip_x0 + 2.0,
        clip_x1 - pill_w - 2.0,
        clip_x0 + 2.0,
    );
    let px_y = safe_clamp_f64(
        desired_origin.1,
        clip_y0 + 2.0,
        clip_y1 - pill_h - 2.0,
        clip_y0 + 2.0,
    );
    let pill_bounds = Bounds {
        origin: point(px(px_x as f32), px(px_y as f32)),
        size: size(px(pill_w as f32), px(pill_h as f32)),
    };
    window.paint_quad(PaintQuad {
        bounds: pill_bounds,
        corner_radii: Corners::all(px(3.0)),
        background: tokens.ruler_bg.into(),
        border_widths: Edges::all(px(1.0)),
        border_color: tokens.active_page_border,
        border_style: BorderStyle::Solid,
    });
    let _ = shaped.paint(
        point(px((px_x + 5.0) as f32), px((px_y + 2.0) as f32)),
        px(12.0),
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

pub(super) const fn rgba8_to_u24(color: rocx_paint_ir::Rgba8) -> u32 {
    ((color.r as u32) << 16) | ((color.g as u32) << 8) | (color.b as u32)
}

pub(super) fn drawing_overlay_band_mask(
    geometry: &DocumentViewportGeometry,
    bounds: Bounds<Pixels>,
    viewport_clip: Bounds<Pixels>,
    page_index: usize,
) -> Option<Bounds<Pixels>> {
    if !geometry.is_hide_whitespace_active() {
        return None;
    }
    let page = geometry.page_screen_rect(page_index)?;
    let page_band = page_bounds_in_window(bounds, page);
    let vertical_band = Bounds {
        origin: point(viewport_clip.origin.x, page_band.origin.y),
        size: size(viewport_clip.size.width, page_band.size.height),
    };
    Some(vertical_band.intersect(&viewport_clip))
}

pub(super) fn paint_crop_dimmed_margins(
    uncropped: Bounds<Pixels>,
    cropped: Bounds<Pixels>,
    window: &mut Window,
) {
    let mut dim = gpui_kit::black();
    dim.a = 0.28;
    let ux0 = f32::from(uncropped.origin.x);
    let uy0 = f32::from(uncropped.origin.y);
    let ux1 = ux0 + f32::from(uncropped.size.width);
    let uy1 = uy0 + f32::from(uncropped.size.height);
    let cx0 = f32::from(cropped.origin.x).clamp(ux0, ux1);
    let cy0 = f32::from(cropped.origin.y).clamp(uy0, uy1);
    let cx1 = (f32::from(cropped.origin.x) + f32::from(cropped.size.width)).clamp(cx0, ux1);
    let cy1 = (f32::from(cropped.origin.y) + f32::from(cropped.size.height)).clamp(cy0, uy1);

    let strips = [
        (ux0, uy0, ux1 - ux0, cy0 - uy0),
        (ux0, cy1, ux1 - ux0, uy1 - cy1),
        (ux0, cy0, cx0 - ux0, cy1 - cy0),
        (cx1, cy0, ux1 - cx1, cy1 - cy0),
    ];
    for (x, y, w, h) in strips {
        if w > 0.5 && h > 0.5 {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x), px(y)),
                    size: size(px(w), px(h)),
                },
                dim,
            ));
        }
    }
    let mut frame_border: Hsla = rgb(0x6B7280).into();
    frame_border.a = 0.7;
    window.paint_quad(PaintQuad {
        bounds: uncropped,
        corner_radii: Corners::default(),
        background: gpui_kit::transparent_black().into(),
        border_widths: Edges::all(px(1.0)),
        border_color: frame_border,
        border_style: BorderStyle::Solid,
    });
}

pub(super) fn crop_bracket_bars(
    kind: DrawingHandleKind,
    cx: f32,
    cy: f32,
) -> [(f32, f32, f32, f32); 2] {
    let t = 3.0_f32;
    let half_t = t * 0.5;
    let arm = 11.0_f32;
    let mid_arm = 7.0_f32;
    let stem = 4.5_f32;
    match kind {
        DrawingHandleKind::CropTopLeft => [
            (cx - half_t, cy - half_t, arm, t),
            (cx - half_t, cy - half_t, t, arm),
        ],
        DrawingHandleKind::CropTopRight => [
            (cx - arm + half_t, cy - half_t, arm, t),
            (cx - half_t, cy - half_t, t, arm),
        ],
        DrawingHandleKind::CropBottomLeft => [
            (cx - half_t, cy - half_t, arm, t),
            (cx - half_t, cy - arm + half_t, t, arm),
        ],
        DrawingHandleKind::CropBottomRight => [
            (cx - arm + half_t, cy - half_t, arm, t),
            (cx - half_t, cy - arm + half_t, t, arm),
        ],
        DrawingHandleKind::CropTop => [
            (cx - mid_arm, cy - half_t, mid_arm * 2.0, t),
            (cx - half_t, cy - half_t, t, stem),
        ],
        DrawingHandleKind::CropBottom => [
            (cx - mid_arm, cy - half_t, mid_arm * 2.0, t),
            (cx - half_t, cy + half_t - stem, t, stem),
        ],
        DrawingHandleKind::CropLeft => [
            (cx - half_t, cy - mid_arm, t, mid_arm * 2.0),
            (cx - half_t, cy - half_t, stem, t),
        ],
        DrawingHandleKind::CropRight => [
            (cx - half_t, cy - mid_arm, t, mid_arm * 2.0),
            (cx + half_t - stem, cy - half_t, stem, t),
        ],
        _ => [(cx, cy, 0.0, 0.0), (cx, cy, 0.0, 0.0)],
    }
}

pub(super) fn paint_crop_bracket_handle(
    kind: DrawingHandleKind,
    cx_px: Pixels,
    cy_px: Pixels,
    window: &mut Window,
) {
    let bars = crop_bracket_bars(kind, f32::from(cx_px), f32::from(cy_px));
    let mut halo = gpui_kit::white();
    halo.a = 0.85;
    let bracket: Hsla = rgb(0x111827).into();
    for (x, y, w, h) in bars {
        if w > 0.0 && h > 0.0 {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x - 1.0), px(y - 1.0)),
                    size: size(px(w + 2.0), px(h + 2.0)),
                },
                halo,
            ));
        }
    }
    for (x, y, w, h) in bars {
        if w > 0.0 && h > 0.0 {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x), px(y)),
                    size: size(px(w), px(h)),
                },
                bracket,
            ));
        }
    }
}

struct RotatedViewport<'a> {
    page: &'a PageViewportRect,
    bounds: Bounds<Pixels>,
    zoom: f64,
}

impl RotatedViewport<'_> {
    fn to_win(&self, pt: (f64, f64)) -> Point<Pixels> {
        point(
            self.bounds.origin.x + px((self.page.screen_x_px + pt.0 * self.zoom) as f32),
            self.bounds.origin.y
                + px(
                    (self.page.screen_y_px + (pt.1 - self.page.visible_y_min_pt) * self.zoom)
                        as f32,
                ),
        )
    }

    fn stroke_rect_outline(
        &self,
        rect: kurbo::Rect,
        pivot: kurbo::Point,
        angle_deg: f64,
        stroke_px: f32,
        color: Hsla,
        window: &mut Window,
    ) {
        let mut outline = PathBuilder::stroke(px(stroke_px));
        let c0 = self.to_win(rotate_point_around((rect.x0, rect.y0), pivot, angle_deg));
        let c1 = self.to_win(rotate_point_around((rect.x1, rect.y0), pivot, angle_deg));
        let c2 = self.to_win(rotate_point_around((rect.x1, rect.y1), pivot, angle_deg));
        let c3 = self.to_win(rotate_point_around((rect.x0, rect.y1), pivot, angle_deg));
        outline.move_to(c0);
        outline.line_to(c1);
        outline.line_to(c2);
        outline.line_to(c3);
        outline.close();
        if let Ok(path) = outline.build() {
            window.paint_path(path, color);
        }
    }

    fn paint_handle_quad(
        &self,
        kind: DrawingHandleKind,
        pt_page: (f64, f64),
        tokens: DocumentSurfaceTokens,
        window: &mut Window,
    ) {
        let p = self.to_win(pt_page);
        let size_px = if matches!(kind, DrawingHandleKind::Anchor) {
            px(9.0)
        } else {
            px(7.0)
        };
        let half = size_px * 0.5;
        let is_rotate = matches!(kind, DrawingHandleKind::Rotate);
        let bg = if matches!(kind, DrawingHandleKind::Rotate | DrawingHandleKind::Anchor) {
            tokens.drawing_outline
        } else {
            tokens.drawing_handle_fill
        };
        window.paint_quad(PaintQuad {
            bounds: Bounds {
                origin: point(p.x - half, p.y - half),
                size: size(size_px, size_px),
            },
            corner_radii: if is_rotate {
                Corners::all(half)
            } else {
                Corners::default()
            },
            background: bg.into(),
            border_widths: Edges::all(px(1.0)),
            border_color: tokens.drawing_outline,
            border_style: BorderStyle::Solid,
        });
    }

    fn paint_rotate_stem(
        &self,
        rect: kurbo::Rect,
        angle_deg: f64,
        color: Hsla,
        window: &mut Window,
    ) -> Point<Pixels> {
        let mid_x = (rect.x0 + rect.x1) * 0.5;
        let pivot = rect.center();
        let stem_base = self.to_win(rotate_point_around((mid_x, rect.y0), pivot, angle_deg));
        let knob = self.to_win(rotate_point_around(
            (mid_x, rect.y0 - 18.0 / self.zoom),
            pivot,
            angle_deg,
        ));
        let mut stem = PathBuilder::stroke(px(1.25));
        stem.move_to(stem_base);
        stem.line_to(knob);
        if let Ok(path) = stem.build() {
            window.paint_path(path, color);
        }
        knob
    }
}

pub(super) fn paint_crop_mode_overlay(
    frame: &CanvasRenderFrame,
    drawing: (usize, kurbo::Rect, kurbo::Rect, bool),
    box_bounds: Option<Bounds<Pixels>>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let (page_idx, initial_rect, active_rect, is_floating) = drawing;
    let angle_deg = frame.selected_drawing_rotation_deg;
    let uncropped_rect = expanded_uncropped_drawing_rect(initial_rect, frame.selected_drawing_crop);
    let Some(page) = frame.geometry.page_screen_rect(page_idx) else {
        return;
    };
    if is_non_zero_rotation(angle_deg) {
        let vp = RotatedViewport {
            page,
            bounds,
            zoom: frame.geometry.zoom.max(0.1),
        };
        let mut uncropped_color: Hsla = rgb(0x6B7280).into();
        uncropped_color.a = 0.7;
        vp.stroke_rect_outline(
            uncropped_rect,
            initial_rect.center(),
            angle_deg,
            1.0,
            uncropped_color,
            window,
        );
        vp.stroke_rect_outline(
            active_rect,
            active_rect.center(),
            angle_deg,
            1.25,
            frame.tokens.drawing_outline,
            window,
        );
        for (kind, pt) in drawing_handle_positions_rotated(
            active_rect,
            angle_deg,
            DrawingHandleLayoutOpts {
                is_floating,
                zoom: frame.geometry.zoom,
                crop_mode: true,
                is_shape: false,
            },
        ) {
            vp.paint_handle_quad(kind, pt, frame.tokens, window);
        }
        return;
    }
    let Some(box_bounds) = box_bounds else {
        return;
    };
    if let Some(uncropped_bounds) =
        page_rect_to_window_bounds(&frame.geometry, bounds, page_idx, uncropped_rect)
    {
        paint_crop_dimmed_margins(uncropped_bounds, box_bounds, window);
    }
    window.paint_quad(PaintQuad {
        bounds: box_bounds,
        corner_radii: Corners::default(),
        background: gpui_kit::transparent_black().into(),
        border_widths: Edges::all(px(1.0)),
        border_color: frame.tokens.drawing_outline,
        border_style: BorderStyle::Solid,
    });
    for (kind, (hx_pt, hy_pt)) in
        drawing_handle_positions_for_mode(active_rect, is_floating, frame.geometry.zoom, true)
    {
        let cx_px = bounds.origin.x + px((page.screen_x_px + hx_pt * frame.geometry.zoom) as f32);
        let cy_px = bounds.origin.y
            + px((page.screen_y_px + (hy_pt - page.visible_y_min_pt) * frame.geometry.zoom) as f32);
        paint_crop_bracket_handle(kind, cx_px, cy_px, window);
    }
}

pub(super) fn paint_drawing_overlay_quads(
    frame: &CanvasRenderFrame,
    drawing: (usize, kurbo::Rect, bool),
    box_bounds: Option<Bounds<Pixels>>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let (page_idx, active_rect, is_floating) = drawing;
    let angle_deg = frame.selected_drawing_rotation_deg;
    let Some(page) = frame.geometry.page_screen_rect(page_idx) else {
        return;
    };
    let vp = RotatedViewport {
        page,
        bounds,
        zoom: frame.geometry.zoom.max(0.1),
    };
    if is_non_zero_rotation(angle_deg) {
        vp.stroke_rect_outline(
            active_rect,
            active_rect.center(),
            angle_deg,
            1.5,
            frame.tokens.drawing_outline,
            window,
        );
        let _ = vp.paint_rotate_stem(active_rect, angle_deg, frame.tokens.drawing_outline, window);
    } else if let Some(box_bounds) = box_bounds {
        window.paint_quad(PaintQuad {
            bounds: box_bounds,
            corner_radii: Corners::default(),
            background: gpui_kit::transparent_black().into(),
            border_widths: Edges::all(px(1.5)),
            border_color: frame.tokens.drawing_outline,
            border_style: BorderStyle::Solid,
        });
        let top_x = box_bounds.origin.x + box_bounds.size.width * 0.5;
        let top_y = box_bounds.origin.y;
        let knob_y = bounds.origin.y
            + px((page.screen_y_px
                + (active_rect.y0 - 18.0 / vp.zoom - page.visible_y_min_pt) * frame.geometry.zoom)
                as f32);
        if knob_y < top_y {
            window.paint_quad(fill(
                Bounds {
                    origin: point(top_x - px(0.5), knob_y),
                    size: size(px(1.0), top_y - knob_y),
                },
                frame.tokens.drawing_outline,
            ));
        }
    }
    for (kind, pt) in frame.visible_drawing_handles(active_rect, is_floating) {
        vp.paint_handle_quad(kind, pt, frame.tokens, window);
    }
}

/// Formats a rotation angle readout pill (`"35°"` for snapped/whole angles, `"37.4°"` otherwise).
#[must_use]
pub(super) fn format_rotation_readout(angle_deg: f64, snapped_5_deg: bool) -> String {
    let norm = normalize_rotation_deg(angle_deg);
    if snapped_5_deg || (norm - norm.round()).abs() < 0.05 {
        format!("{}°", (norm.round() as i32).rem_euclid(360))
    } else {
        format!("{norm:.1}°")
    }
}

pub(super) fn paint_drawing_rotation_overlay(
    frame: &CanvasRenderFrame,
    rot_preview: DrawingRotationPreview,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(page) = frame.geometry.page_screen_rect(rot_preview.page_index) else {
        return;
    };
    let vp = RotatedViewport {
        page,
        bounds,
        zoom: frame.geometry.zoom.max(0.1),
    };
    vp.stroke_rect_outline(
        rot_preview.rect,
        rot_preview.rect.center(),
        rot_preview.angle_deg,
        1.5,
        frame.tokens.drawing_outline,
        window,
    );
    let knob = vp.paint_rotate_stem(
        rot_preview.rect,
        rot_preview.angle_deg,
        frame.tokens.drawing_outline,
        window,
    );
    let knob_size = px(7.0);
    let half = knob_size * 0.5;
    window.paint_quad(PaintQuad {
        bounds: Bounds {
            origin: point(knob.x - half, knob.y - half),
            size: size(knob_size, knob_size),
        },
        corner_radii: Corners::all(half),
        background: frame.tokens.drawing_outline.into(),
        border_widths: Edges::all(px(1.0)),
        border_color: frame.tokens.drawing_outline,
        border_style: BorderStyle::Solid,
    });
    let readout = SharedString::from(format_rotation_readout(
        rot_preview.angle_deg,
        rot_preview.snapped_5_deg,
    ));
    let clip = window.content_mask().bounds;
    paint_ruler_drag_readout_pill(
        window,
        cx,
        clip,
        (
            f64::from(f32::from(knob.x)) + 12.0,
            f64::from(f32::from(knob.y)) - 18.0,
        ),
        &readout,
        frame.tokens,
    );
}

pub(super) fn paint_drawing_overlay(
    frame: &CanvasRenderFrame,
    drag_preview: Option<(usize, kurbo::Rect)>,
    rotation_preview: Option<DrawingRotationPreview>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some((_, page_idx, rect, is_floating)) = frame.selected_drawing_frame_rect() else {
        return;
    };
    if frame.geometry.page_screen_rect(page_idx).is_none() {
        return;
    }
    let active_rect = match drag_preview {
        Some((p_idx, preview_r)) if p_idx == page_idx => preview_r,
        _ => rect,
    };
    let box_bounds = page_rect_to_window_bounds(&frame.geometry, bounds, page_idx, active_rect);
    let viewport_clip = window.content_mask().bounds;
    let hide_ws_mask = if frame.geometry.is_hide_whitespace_active() {
        let Some(clipped) =
            drawing_overlay_band_mask(&frame.geometry, bounds, viewport_clip, page_idx)
        else {
            return;
        };
        if clipped.is_empty() {
            return;
        }
        Some(ContentMask { bounds: clipped })
    } else {
        None
    };
    window.with_content_mask(hide_ws_mask, |window| {
        if let Some(rot_prev) = rotation_preview
            && rot_prev.page_index == page_idx
        {
            paint_drawing_rotation_overlay(frame, rot_prev, bounds, window, cx);
        } else if frame.image_crop_mode && !frame.selected_drawing_is_shape {
            paint_crop_mode_overlay(
                frame,
                (page_idx, rect, active_rect, is_floating),
                box_bounds,
                bounds,
                window,
            );
        } else {
            paint_drawing_overlay_quads(
                frame,
                (page_idx, active_rect, is_floating),
                box_bounds,
                bounds,
                window,
            );
        }
    });
}

pub(super) fn compute_book_spine_seams(geometry: &DocumentViewportGeometry) -> Vec<kurbo::Rect> {
    if is_continuous_view_mode(geometry.view_mode)
        || geometry.config.spread_mode != PageSpreadMode::BookView
        || geometry.pages.len() < 2
    {
        return Vec::new();
    }
    let mut seams = Vec::new();
    for pair in geometry.pages.windows(2) {
        if (pair[0].screen_y_px - pair[1].screen_y_px).abs() >= 1.0 {
            continue;
        }
        let (left, right) = if pair[0].is_book_left && pair[1].is_book_right {
            (&pair[0], &pair[1])
        } else if pair[1].is_book_left && pair[0].is_book_right {
            (&pair[1], &pair[0])
        } else {
            continue;
        };
        let seam_x0 = left.screen_x_px + left.screen_width_px;
        let seam_x1 = right.screen_x_px;
        if seam_x1 > seam_x0 {
            let top = left.screen_y_px.min(right.screen_y_px);
            let bottom = (left.screen_y_px + left.screen_height_px)
                .max(right.screen_y_px + right.screen_height_px);
            seams.push(kurbo::Rect::new(seam_x0, top, seam_x1, bottom));
        }
    }
    seams
}

pub(super) fn compute_hide_whitespace_hairlines(
    geometry: &DocumentViewportGeometry,
) -> Vec<kurbo::Rect> {
    if !geometry.is_hide_whitespace_active() || geometry.pages.len() < 2 {
        return Vec::new();
    }
    geometry
        .pages
        .windows(2)
        .map(|pair| {
            let top_page = &pair[0];
            let bot_page = &pair[1];
            let x0 = top_page.screen_x_px.min(bot_page.screen_x_px);
            let x1 = (top_page.screen_x_px + top_page.screen_width_px)
                .max(bot_page.screen_x_px + bot_page.screen_width_px);
            let seam_y = top_page.screen_y_px + top_page.screen_height_px;
            kurbo::Rect::new(x0, seam_y - 1.0, x1, seam_y + 1.0)
        })
        .collect()
}
