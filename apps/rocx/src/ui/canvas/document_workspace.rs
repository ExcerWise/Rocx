use super::*;

pub(super) fn paint_book_spine_seams(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    viewport_clip: Bounds<Pixels>,
    window: &mut Window,
) {
    if is_continuous_view_mode(frame.geometry.view_mode)
        || frame.geometry.config.spread_mode != PageSpreadMode::BookView
    {
        return;
    }
    let fold_shade = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0,
        a: 0.08,
    };
    for page in &frame.geometry.pages {
        if !page.is_book_left && !page.is_book_right {
            continue;
        }
        let sheet = page_bounds_in_window(bounds, page);
        if sheet.intersect(&viewport_clip).is_empty() {
            continue;
        }
        let fold_w = px(4.0).min(sheet.size.width);
        let fold_x = if page.is_book_left {
            sheet.origin.x + sheet.size.width - fold_w
        } else {
            sheet.origin.x
        };
        let fold_bounds = Bounds {
            origin: point(fold_x, sheet.origin.y),
            size: size(fold_w, sheet.size.height),
        };
        window.paint_quad(fill(fold_bounds, fold_shade));
    }
    for seam in compute_book_spine_seams(&frame.geometry) {
        let seam_bounds = Bounds {
            origin: point(
                bounds.origin.x + px(seam.x0 as f32),
                bounds.origin.y + px(seam.y0 as f32),
            ),
            size: size(
                px((seam.width()).max(1.0) as f32),
                px((seam.height()).max(1.0) as f32),
            ),
        };
        if !seam_bounds.intersect(&viewport_clip).is_empty() {
            window.paint_quad(fill(seam_bounds, frame.tokens.ruler_border));
        }
    }
}

pub(super) fn paint_hide_whitespace_hairlines(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    viewport_clip: Bounds<Pixels>,
    window: &mut Window,
) {
    let hairline_color = frame.tokens.ruler_border;
    for line in compute_hide_whitespace_hairlines(&frame.geometry) {
        let line_bounds = Bounds {
            origin: point(
                bounds.origin.x + px(line.x0 as f32),
                bounds.origin.y + px(line.y0 as f32),
            ),
            size: size(px(line.width().max(1.0) as f32), px(2.0)),
        };
        if !line_bounds.intersect(&viewport_clip).is_empty() {
            window.paint_quad(fill(line_bounds, hairline_color));
        }
    }
}

pub(super) fn hf_pill_intersects_visible_band(
    page: &PageViewportRect,
    pill: &HeaderFooterPill,
) -> bool {
    !(pill.pill_rect_pt.y1 < page.visible_y_min_pt || pill.pill_rect_pt.y0 > page.visible_y_max_pt)
}

pub(crate) fn visible_header_footer_pills_for_page<'a>(
    frame: &'a CanvasRenderFrame,
    page: &PageViewportRect,
    overlay: &'a HeaderFooterCanvasOverlay,
    hovered_hf_target: Option<(usize, HeaderFooterKind)>,
) -> Vec<&'a HeaderFooterPill> {
    if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
        return Vec::new();
    }
    let page_active_or_hovered = overlay.in_header_footer
        && (overlay.page_index == frame.active_page_index
            || hovered_hf_target.is_some_and(|(p, _)| p == overlay.page_index));
    let show_header = page_active_or_hovered
        || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Header));
    let show_footer = page_active_or_hovered
        || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Footer));
    let mut out = Vec::new();
    if show_header
        && let Some(ref pill) = overlay.header_pill
        && hf_pill_intersects_visible_band(page, pill)
    {
        out.push(pill);
    }
    if show_footer
        && let Some(ref pill) = overlay.footer_pill
        && hf_pill_intersects_visible_band(page, pill)
    {
        out.push(pill);
    }
    out
}

pub(super) fn paint_hf_dashed_divider(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    page_index: usize,
    y_pt: f64,
    x0_pt: f64,
    x1_pt: f64,
    window: &mut Window,
) {
    let Some(page) = frame.geometry.page_screen_rect(page_index) else {
        return;
    };
    if y_pt < page.visible_y_min_pt || y_pt > page.visible_y_max_pt || x1_pt <= x0_pt {
        return;
    }
    let z = frame.geometry.zoom.max(0.1);
    let y_px = bounds.origin.y + px((page.screen_y_px + (y_pt - page.visible_y_min_pt) * z) as f32);
    let start_x = bounds.origin.x + px((page.screen_x_px + x0_pt * z) as f32);
    let end_x = bounds.origin.x + px((page.screen_x_px + x1_pt * z) as f32);
    let color = Hsla {
        a: 0.55,
        ..frame.tokens.drawing_outline
    };
    let mut cur_x = start_x;
    for _ in 0..320 {
        if cur_x >= end_x {
            break;
        }
        let dash_w = px(5.0).min(end_x - cur_x);
        window.paint_quad(fill(
            Bounds {
                origin: point(cur_x, y_px),
                size: size(dash_w, px(1.0)),
            },
            color,
        ));
        cur_x += px(9.0);
    }
}

/// Computes the full-width non-header/footer body band (`[0..page_width_pt, y0..y1]`) to grey out
/// when editing headers or footers, keeping both header and footer regions at normal visibility.
#[must_use]
pub(crate) fn compute_hf_dim_body_rect_pt(
    page_width_pt: f64,
    content_rect_pt: kurbo::Rect,
    in_header_footer: bool,
) -> Option<kurbo::Rect> {
    if !in_header_footer || page_width_pt <= 0.0 || content_rect_pt.y1 <= content_rect_pt.y0 {
        return None;
    }
    Some(kurbo::Rect::new(
        0.0,
        content_rect_pt.y0,
        page_width_pt,
        content_rect_pt.y1,
    ))
}

pub(super) fn paint_hf_dim_rect(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    page_index: usize,
    rect_pt: kurbo::Rect,
    window: &mut Window,
) {
    let Some(page) = frame.geometry.page_screen_rect(page_index) else {
        return;
    };
    let Some(clipped) = clip_rect_to_visible_band(page, rect_pt) else {
        return;
    };
    let Some(quad_bounds) =
        page_rect_to_window_bounds(&frame.geometry, bounds, page_index, clipped)
    else {
        return;
    };
    window.paint_quad(fill(quad_bounds, frame.tokens.hf_inactive_dim));
}

pub(super) fn paint_header_footer_dim_veils(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
        return;
    }
    for overlay in &frame.header_footer_overlays {
        let Some(page) = frame.geometry.page_screen_rect(overlay.page_index) else {
            continue;
        };
        if let Some(dim_rect) = compute_hf_dim_body_rect_pt(
            page.width_pt,
            overlay.content_rect_pt,
            overlay.in_header_footer,
        ) {
            paint_hf_dim_rect(frame, bounds, overlay.page_index, dim_rect, window);
        }
    }
}

pub(super) fn paint_header_footer_dividers(
    frame: &CanvasRenderFrame,
    hovered_hf_target: Option<(usize, HeaderFooterKind)>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
        return;
    }
    for overlay in &frame.header_footer_overlays {
        let show_hdr = (overlay.in_header_footer
            && (overlay.page_index == frame.active_page_index
                || hovered_hf_target.is_some_and(|(p, _)| p == overlay.page_index)))
            || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Header));
        let show_ftr = (overlay.in_header_footer
            && (overlay.page_index == frame.active_page_index
                || hovered_hf_target.is_some_and(|(p, _)| p == overlay.page_index)))
            || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Footer));

        if show_hdr && let Some(ref hdr) = overlay.header_pill {
            paint_hf_dashed_divider(
                frame,
                bounds,
                overlay.page_index,
                hdr.divider_y_pt,
                overlay.content_rect_pt.x0,
                overlay.content_rect_pt.x1,
                window,
            );
        }
        if show_ftr && let Some(ref ftr) = overlay.footer_pill {
            paint_hf_dashed_divider(
                frame,
                bounds,
                overlay.page_index,
                ftr.divider_y_pt,
                overlay.content_rect_pt.x0,
                overlay.content_rect_pt.x1,
                window,
            );
        }
    }
}

pub(super) fn paint_canvas_page_borders(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let viewport_clip = window.content_mask().bounds;
    if !is_continuous_view_mode(frame.geometry.view_mode) {
        for page in &frame.geometry.pages {
            let sheet = page_bounds_in_window(bounds, page);
            if sheet.intersect(&viewport_clip).is_empty() {
                continue;
            }
            let border_color = if page.page_index == frame.active_page_index {
                frame.tokens.active_page_border
            } else {
                frame.tokens.page_border
            };
            window.paint_quad(PaintQuad {
                bounds: sheet,
                corner_radii: Corners::default(),
                background: gpui_kit::transparent_black().into(),
                border_widths: Edges::all(px(1.0)),
                border_color,
                border_style: BorderStyle::Solid,
            });
        }
        paint_book_spine_seams(frame, bounds, viewport_clip, window);
        paint_hide_whitespace_hairlines(frame, bounds, viewport_clip, window);
    }
}

pub(super) fn page_bounds_in_window(
    bounds: Bounds<Pixels>,
    page: &PageViewportRect,
) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            bounds.origin.x + px(page.screen_x_px as f32),
            bounds.origin.y + px(page.screen_y_px as f32),
        ),
        size: size(
            px(page.screen_width_px as f32),
            px(page.screen_height_px as f32),
        ),
    }
}

pub(super) fn page_rect_to_window_bounds(
    geometry: &DocumentViewportGeometry,
    bounds: Bounds<Pixels>,
    page_index: usize,
    rect_pt: kurbo::Rect,
) -> Option<Bounds<Pixels>> {
    let page = geometry.page_screen_rect(page_index)?;
    let z = geometry.zoom;
    Some(Bounds {
        origin: point(
            bounds.origin.x + px((page.screen_x_px + rect_pt.x0 * z) as f32),
            bounds.origin.y
                + px((page.screen_y_px + (rect_pt.y0 - page.visible_y_min_pt) * z) as f32),
        ),
        size: size(
            px((rect_pt.width() * z).max(1.0) as f32),
            px((rect_pt.height() * z).max(1.0) as f32),
        ),
    })
}

pub(super) const fn ruler_tab_cycler_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "ruler-tab-alignment-cycler",
        SplitPaneFocus::Bottom => "ruler-tab-alignment-cycler-bottom",
    }
}

pub(super) const fn horizontal_ruler_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "horizontal-ruler",
        SplitPaneFocus::Bottom => "horizontal-ruler-bottom",
    }
}

pub(super) const fn vertical_ruler_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "vertical-ruler",
        SplitPaneFocus::Bottom => "vertical-ruler-bottom",
    }
}

/// Resolves the active page index for a pane's rulers based on its scroll viewport and caret page.
#[must_use]
pub(crate) fn resolve_pane_ruler_page_index(
    geometry: &DocumentViewportGeometry,
    scroll_y_px: f64,
    viewport_h_px: f64,
    caret_page_index: usize,
) -> usize {
    if geometry.pages.is_empty() {
        return 0;
    }
    let view_top = if scroll_y_px.is_finite() {
        (-scroll_y_px).max(0.0)
    } else {
        0.0
    };
    let view_h = if viewport_h_px.is_finite() && viewport_h_px > 1.0 {
        viewport_h_px
    } else {
        1.0
    };
    let view_bottom = view_top + view_h;

    if let Some(caret_rect) = geometry.page_screen_rect(caret_page_index) {
        let caret_top = caret_rect.screen_y_px;
        let caret_bottom = caret_top + caret_rect.screen_height_px;
        if caret_bottom > view_top && caret_top < view_bottom {
            return caret_page_index;
        }
    }

    let mut best_overlap = 0.0_f64;
    let mut best_overlap_page = None;
    let mut nearest_dist = f64::INFINITY;
    let mut nearest_page = geometry.pages[0].page_index;
    for page in &geometry.pages {
        let page_top = page.screen_y_px;
        let page_bottom = page_top + page.screen_height_px;
        let overlap = (page_bottom.min(view_bottom) - page_top.max(view_top)).max(0.0);
        if overlap > best_overlap {
            best_overlap = overlap;
            best_overlap_page = Some(page.page_index);
        }
        let dist = if view_top < page_top {
            page_top - view_top
        } else if view_top > page_bottom {
            view_top - page_bottom
        } else {
            0.0
        };
        if dist < nearest_dist {
            nearest_dist = dist;
            nearest_page = page.page_index;
        }
    }
    best_overlap_page.unwrap_or(nearest_page)
}

/// Renders toggleable horizontal/vertical rulers and centered scrollable multi-page GPUI canvas.
pub fn render_document_workspace(
    props: DocumentWorkspaceProps,
    scroll_handle: &gpui_kit::ScrollHandle,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let tokens = props.tokens;
    let total_w = props.geometry.total_width_px.max(1.0) as f32;
    let total_h = props.geometry.total_height_px.max(1.0) as f32;
    let content_w = total_w + SCROLLBAR_THICKNESS_PX as f32;
    let content_h = total_h + SCROLLBAR_THICKNESS_PX as f32;
    let scroll_offset = scroll_handle.offset();
    let scroll_x = f64::from(f32::from(scroll_offset.x));
    let scroll_y = f64::from(f32::from(scroll_offset.y));

    let pane = props.pane;
    let is_bottom = pane.is_secondary();
    let active_rect = props
        .geometry
        .page_screen_rect(props.active_page_index)
        .or_else(|| props.geometry.pages.first())
        .copied();
    let show_ruler = props.show_ruler && props.ruler.is_some() && active_rect.is_some();

    let help_reg = props.help_registry.clone();
    let canvas_label: SharedString = catalog(props.locale)
        .translate("a11y.landmarkCanvas")
        .into();
    let ruler_label: SharedString = catalog(props.locale).translate("view.ruler").into();
    let scroll_area = div()
        .id(if is_bottom {
            "doc-scroll-viewport-bottom"
        } else {
            "doc-scroll-viewport"
        })
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_scroll()
        .track_scroll(scroll_handle)
        .bg(tokens.workspace_bg)
        .child(
            div()
                .w(px(content_w))
                .h(px(content_h))
                .child(div().w(px(total_w)).h(px(total_h)).child(props.canvas_view)),
        );

    // Scrollbars must sit on a non-scrolling container, or the overflow_scroll element
    // offsets them with its content.
    let viewport = v_flex()
        .id(if is_bottom {
            "doc-scroll-frame-bottom"
        } else {
            "doc-scroll-frame"
        })
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .on_scroll(cx.listener(|view, event: &ScrollEvent, window, cx| {
            if !(event.modifiers.control || event.modifiers.platform) {
                return;
            }
            cx.stop_propagation();
            window.prevent_default();
            let delta_y = scroll_delta_y(event.delta);
            if delta_y.is_finite() && delta_y != 0.0 {
                let next_zoom = compute_wheel_zoom(view.state.session.zoom(), delta_y);
                view.activate_chrome_slot("view.zoom", Some(json!(next_zoom)), window, cx);
            }
        }))
        .child(scroll_area)
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(scroll_handle)
                    .id(if is_bottom {
                        "doc-canvas-scrollbar-bottom"
                    } else {
                        "doc-canvas-scrollbar"
                    })
                    .axis(ScrollbarAxis::Both)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .when_some(help_reg.clone(), |el, reg| {
            let lbl = canvas_label.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Workspace(WorkspaceHelpRegion::DocumentCanvas),
                            HELP_PRIORITY_REGION,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        });

    if !show_ruler {
        return v_flex().flex_1().min_w_0().min_h_0().child(viewport);
    }

    let (Some(ruler), Some(page_rect)) = (props.ruler, active_rect) else {
        return v_flex().flex_1().min_w_0().min_h_0().child(viewport);
    };
    let zoom = props.geometry.zoom;

    let top_row = h_flex()
        .relative()
        .flex_row_dir(cx)
        .flex_none()
        .h(px(RULER_THICKNESS_PX as f32))
        .w_full()
        .bg(tokens.ruler_bg)
        .border_b_1()
        .border_color(tokens.ruler_border)
        .child(render_tab_alignment_cycler_button(
            pane,
            props.active_tab_alignment,
            props.locale,
            props.read_only,
            tokens,
            cx,
        ))
        .child(render_horizontal_ruler(
            HorizontalRulerArgs {
                pane,
                ruler: ruler.clone(),
                page_rect,
                scroll_x,
                scroll_y,
                zoom,
                drag_state: props.drag_state,
                horizontal_ruler_bounds: props.horizontal_ruler_bounds,
                tokens,
            },
            cx,
        ))
        .when_some(help_reg.clone(), |el, reg| {
            let lbl = ruler_label.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Workspace(WorkspaceHelpRegion::Rulers),
                            HELP_PRIORITY_CONTAINER,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        });

    // h_flex centers on the cross axis; the scroll viewport must stretch to the
    // available height so it stays bounded and never overflows the ruler or chrome.
    let v_ruler_wrapped = div()
        .relative()
        .flex_none()
        .h_full()
        .child(render_vertical_ruler(
            VerticalRulerArgs {
                pane,
                ruler,
                page_rect,
                scroll_y,
                zoom,
                drag_state: props.drag_state,
                vertical_ruler_bounds: props.vertical_ruler_bounds,
                tokens,
            },
            cx,
        ))
        .when_some(help_reg, |el, reg| {
            let lbl = ruler_label.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Workspace(WorkspaceHelpRegion::Rulers),
                            HELP_PRIORITY_CONTAINER,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        });

    let body_row = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .items_stretch()
        .child(v_ruler_wrapped)
        .child(viewport);

    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(top_row)
        .child(body_row)
}

pub(super) fn render_tab_alignment_cycler_button(
    pane: SplitPaneFocus,
    active_alignment: RulerTabAlignment,
    locale: Locale,
    read_only: bool,
    tokens: DocumentSurfaceTokens,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let tooltip = ruler_tab_alignment_tooltip(catalog(locale), active_alignment);
    let stop_align = ruler_tab_alignment_to_stop(active_alignment);
    let glyph_color = if read_only {
        tokens.ruler_tick
    } else {
        tokens.ruler_marker
    };

    Button::new(ruler_tab_cycler_element_id(pane))
        .ghost()
        .flex_none()
        .w(px(RULER_THICKNESS_PX as f32))
        .h(px(RULER_THICKNESS_PX as f32))
        .p_0()
        .rounded_none()
        .border_e(px(1.0), cx)
        .border_color(tokens.ruler_border)
        .disabled(read_only)
        .tooltip(tooltip)
        .on_click(cx.listener(move |view, _, _window, cx| {
            view.state.chrome.active_split_pane = pane;
            view.cycle_ruler_tab_alignment(cx);
        }))
        .child(
            canvas(
                |_bounds, _window, _cx| (),
                move |bounds, (), window, _cx| {
                    let cx_px = f64::from(f32::from(bounds.origin.x))
                        + f64::from(f32::from(bounds.size.width)) * 0.5;
                    let cy_px = f64::from(f32::from(bounds.origin.y))
                        + f64::from(f32::from(bounds.size.height)) * 0.5;
                    paint_tab_marker(window, cx_px, cy_px - 3.5, stop_align, glyph_color);
                },
            )
            .size_full(),
        )
}

pub(super) fn paint_page_sheet(
    window: &mut Window,
    sheet: Bounds<Pixels>,
    with_shadow: bool,
    tokens: DocumentSurfaceTokens,
) {
    if with_shadow {
        let shadow_bounds = Bounds {
            origin: point(sheet.origin.x + px(2.0), sheet.origin.y + px(3.0)),
            size: size(sheet.size.width + px(2.0), sheet.size.height + px(2.0)),
        };
        window.paint_quad(fill(shadow_bounds, tokens.page_shadow));
    }
    window.paint_quad(fill(sheet, tokens.paper_bg));
}
