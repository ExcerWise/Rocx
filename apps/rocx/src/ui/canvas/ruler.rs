use super::*;

pub(super) fn render_vertical_ruler(
    args: VerticalRulerArgs,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let pane = args.pane;
    let zoom = args.zoom;
    let scroll_y = args.scroll_y;
    let page_rect = args.page_rect;
    let page_screen_top = page_rect.screen_y_px + scroll_y - page_rect.visible_y_min_pt * zoom;
    let down_ruler = args.ruler.clone();
    let paint_ruler = args.ruler;
    let down_bounds = Rc::clone(&args.vertical_ruler_bounds);
    let prepaint_bounds = args.vertical_ruler_bounds;
    let drag_state = args.drag_state;
    let tokens = args.tokens;

    div()
        .id(vertical_ruler_element_id(pane))
        .flex_none()
        .w(px(RULER_THICKNESS_PX as f32))
        .h_full()
        .overflow_hidden()
        .bg(tokens.ruler_bg)
        .border_e(px(1.0), cx)
        .border_color(tokens.ruler_border)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseDownEvent, _window, cx| {
                view.state.chrome.active_split_pane = pane;
                if is_ruler_read_only(&view.state.session) {
                    return;
                }
                let recorded = down_bounds.get();
                let origin_y = if f32::from(recorded.size.height) > 1.0 {
                    recorded.origin.y
                } else if pane.is_secondary() {
                    view.split_scroll_handle.bounds().origin.y
                } else {
                    view.scroll_handle.bounds().origin.y
                };
                let local_y = f64::from(f32::from(event.position.y - origin_y));
                let raw_y_pt = (local_y - page_screen_top) / zoom;
                let Some(handle) = down_ruler.hit_test_vertical_handle(raw_y_pt, zoom) else {
                    return;
                };
                let grid_spacing =
                    f64::from(view.state.session.grid_config().sanitized().grid_spacing_pt);
                let y_pt = down_ruler.snap_pointer_y_for_handle(
                    handle,
                    raw_y_pt,
                    grid_spacing,
                    view.state.session.snap_to_grid(),
                    event.modifiers.alt,
                );
                view.ruler_drag = Some(RulerDragState {
                    handle,
                    pane,
                    current_offset_pt: down_ruler.drag_offset_for_vertical_pointer(handle, y_pt),
                    current_page_pos_pt: down_ruler
                        .drag_page_pos_for_vertical_pointer(handle, y_pt),
                    page_screen_left_px: 0.0,
                    page_screen_top_px: page_screen_top,
                    start_window_x_px: f64::from(f32::from(event.position.x)),
                    start_window_y_px: f64::from(f32::from(event.position.y)),
                    delta_y_px: 0.0,
                    zoom,
                });
                cx.notify();
            }),
        )
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    prepaint_bounds.set(bounds);
                },
                move |bounds, (), window, cx| {
                    let spec = VerticalRulerPaintSpec {
                        ruler: &paint_ruler,
                        page_rect,
                        scroll_y,
                        zoom,
                        drag_state,
                        tokens,
                    };
                    paint_vertical_ruler_contents(window, cx, bounds, &spec);
                },
            )
            .size_full(),
        )
}

pub(super) fn paint_vertical_ruler_contents(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &VerticalRulerPaintSpec<'_>,
) {
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let is_rtl = LayoutDirection::global(cx).is_rtl();
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_w = f64::from(f32::from(bounds.size.width));
    let visible_y0 = origin_y + spec.page_rect.screen_y_px + spec.scroll_y;
    let visible_y1 = visible_y0 + spec.page_rect.screen_height_px;
    let page_y0 = visible_y0 - spec.page_rect.visible_y_min_pt * zoom;

    let (eff_top_pt, eff_bot_edge_pt) = match spec.drag_state {
        Some(drag) if drag.handle == RulerDragHandle::TopMargin => (
            drag.current_page_pos_pt,
            ruler.page_height_pt - ruler.bottom_margin_pt,
        ),
        Some(drag) if drag.handle == RulerDragHandle::BottomMargin => {
            (ruler.top_margin_pt, drag.current_page_pos_pt)
        }
        _ => (
            ruler.top_margin_pt,
            ruler.page_height_pt - ruler.bottom_margin_pt,
        ),
    };
    let content_y0 = safe_clamp_f64(
        page_y0 + eff_top_pt * zoom,
        visible_y0,
        visible_y1,
        visible_y0,
    );
    let content_y1 = safe_clamp_f64(
        page_y0 + eff_bot_edge_pt * zoom,
        visible_y0,
        visible_y1,
        visible_y1,
    );

    if content_y0 > visible_y0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(origin_x as f32), px(visible_y0 as f32)),
                size: size(px(ruler_w as f32), px((content_y0 - visible_y0) as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }
    if visible_y1 > content_y1 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(origin_x as f32), px(content_y1 as f32)),
                size: size(px(ruler_w as f32), px((visible_y1 - content_y1) as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }

    paint_vertical_ruler_ticks(
        window,
        cx,
        bounds,
        spec,
        is_rtl,
        (visible_y0, visible_y1, page_y0),
    );
    paint_vertical_ruler_table_handles(
        window,
        bounds,
        ruler,
        (page_y0, visible_y0, visible_y1),
        zoom,
        spec.drag_state,
        tokens,
    );
}

pub(super) fn paint_vertical_ruler_ticks(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &VerticalRulerPaintSpec<'_>,
    is_rtl: bool,
    y_span: (f64, f64, f64),
) {
    let (visible_y0, visible_y1, page_y0) = y_span;
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let ruler_w = f64::from(f32::from(bounds.size.width));
    let unit_pt = ruler.unit.points_per_major_unit();
    let sub_divs = ruler.unit.subdivisions_per_major_unit();
    let sub_pt = unit_pt / f64::from(sub_divs);
    let min_sub = (-((ruler.top_margin_pt / sub_pt).floor() as i32)).min(0);
    let max_sub = (((ruler.page_height_pt - ruler.top_margin_pt) / sub_pt).ceil() as i32).max(1);
    let text_font = window.text_style().font();
    let raw_content_y0 = page_y0 + ruler.top_margin_pt * zoom;

    for idx in min_sub..=max_sub {
        let tick_y = raw_content_y0 + f64::from(idx) * sub_pt * zoom;
        if tick_y < visible_y0 || tick_y > visible_y1 {
            continue;
        }
        let is_major = idx.rem_euclid(sub_divs as i32) == 0;
        let is_half = !is_major && idx.rem_euclid((sub_divs / 2) as i32) == 0;
        let tick_w = if is_major {
            9.0
        } else if is_half {
            6.0
        } else {
            3.5
        };
        let tick_x = if is_rtl {
            origin_x
        } else {
            origin_x + ruler_w - tick_w
        };
        window.paint_quad(fill(
            Bounds {
                origin: point(px(tick_x as f32), px(tick_y as f32)),
                size: size(px(tick_w as f32), px(1.0)),
            },
            tokens.ruler_tick,
        ));
        if is_major && idx != 0 {
            let label = SharedString::from((idx / (sub_divs as i32)).abs().to_string());
            let runs = [TextRun {
                len: label.len(),
                font: text_font.clone(),
                color: tokens.ruler_tick,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            let shaped = window.text_system().shape_line(label, px(9.0), &runs, None);
            let label_x = if is_rtl {
                origin_x + 11.0
            } else {
                origin_x + 2.0
            };
            let _ = shaped.paint(
                point(px(label_x as f32), px((tick_y + 1.0) as f32)),
                px(10.0),
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

pub(super) fn paint_vertical_ruler_table_handles(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    y_span: (f64, f64, f64),
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    if ruler.table_rows.is_empty() {
        return;
    }
    let (page_y0, visible_y0, visible_y1) = y_span;
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let ruler_w = f64::from(f32::from(bounds.size.width));
    for row in &ruler.table_rows {
        let bottom_pt = match drag_state {
            Some(drag)
                if drag.handle == RulerDragHandle::TableRowBoundary { row_id: row.row_id } =>
            {
                drag.current_page_pos_pt
            }
            _ => row.bottom_pt,
        };
        let ry = page_y0 + bottom_pt * zoom;
        if ry < visible_y0 || ry > visible_y1 {
            continue;
        }
        window.paint_quad(PaintQuad {
            bounds: Bounds {
                origin: point(px((origin_x + 3.0) as f32), px((ry - 2.0) as f32)),
                size: size(px((ruler_w - 6.0).max(4.0) as f32), px(4.0)),
            },
            corner_radii: Corners::default(),
            background: tokens.ruler_bg.into(),
            border_widths: Edges::all(px(1.0)),
            border_color: tokens.ruler_marker,
            border_style: BorderStyle::Solid,
        });
    }
}

/// Resolves queued [`rocx_contracts::RedactionMark`] entries against `layout` into
/// `(page_index, rect_pt, style)` tuples suitable for [`rocx_paint_ir::painter::PaintOptions`].
#[must_use]
pub(crate) fn resolve_redaction_preview_rects(
    layout: &DocumentLayout,
    pkg: &rocx_store::OoxmlPackage,
    marks: &[rocx_contracts::RedactionMark],
) -> Vec<(usize, kurbo::Rect, rocx_contracts::RedactionStyle)> {
    rocx_commands::resolve_redaction_rects_for_layout(layout, pkg.main_part_id(), marks)
}
