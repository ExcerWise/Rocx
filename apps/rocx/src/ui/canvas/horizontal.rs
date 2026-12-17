use super::*;

pub(super) fn render_horizontal_ruler(
    args: HorizontalRulerArgs,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let pane = args.pane;
    let page_screen_left = args.page_rect.screen_x_px + args.scroll_x;
    let page_screen_top =
        args.page_rect.screen_y_px + args.scroll_y - args.page_rect.visible_y_min_pt * args.zoom;
    let zoom = args.zoom;
    let down_ruler = args.ruler.clone();
    let right_ruler = args.ruler.clone();
    let paint_ruler = args.ruler;
    let down_bounds = Rc::clone(&args.horizontal_ruler_bounds);
    let right_bounds = Rc::clone(&args.horizontal_ruler_bounds);
    let prepaint_bounds = args.horizontal_ruler_bounds;
    let drag_state = args.drag_state;
    let tokens = args.tokens;
    let w_menu = cx.entity().downgrade();

    div()
        .id(horizontal_ruler_element_id(pane))
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                view.state.chrome.active_split_pane = pane;
                let recorded = down_bounds.get();
                let (origin_x, origin_y) = if f32::from(recorded.size.width) > 1.0 {
                    (recorded.origin.x, recorded.origin.y)
                } else {
                    let sb = if pane.is_secondary() {
                        view.split_scroll_handle.bounds()
                    } else {
                        view.scroll_handle.bounds()
                    };
                    (sb.origin.x, sb.origin.y - px(RULER_THICKNESS_PX as f32))
                };
                let local_x = f64::from(f32::from(event.position.x - origin_x));
                let local_y = f64::from(f32::from(event.position.y - origin_y));
                let raw_x_pt = (local_x - page_screen_left) / zoom;
                let grid_spacing =
                    f64::from(view.state.session.grid_config().sanitized().grid_spacing_pt);
                let snap = view.state.session.snap_to_grid();
                if event.click_count >= 2 {
                    if is_ruler_read_only(&view.state.session) {
                        return;
                    }
                    let action = down_ruler.resolve_double_click_action(
                        raw_x_pt,
                        local_y,
                        zoom,
                        grid_spacing,
                        snap,
                        event.modifiers.alt,
                    );
                    open_horizontal_ruler_action(view, action, window, cx);
                    return;
                }
                if is_ruler_read_only(&view.state.session) {
                    return;
                }
                if let Some(handle) = down_ruler.hit_test_horizontal_handle(raw_x_pt, local_y, zoom)
                {
                    let x_pt = down_ruler.snap_pointer_x_for_handle(
                        handle,
                        raw_x_pt,
                        grid_spacing,
                        snap,
                        event.modifiers.alt,
                    );
                    view.ruler_drag = Some(RulerDragState {
                        handle,
                        pane,
                        current_offset_pt: down_ruler.drag_offset_for_pointer(handle, x_pt),
                        current_page_pos_pt: down_ruler.drag_page_pos_for_pointer(handle, x_pt),
                        page_screen_left_px: page_screen_left,
                        page_screen_top_px: page_screen_top,
                        start_window_x_px: f64::from(f32::from(event.position.x)),
                        start_window_y_px: f64::from(f32::from(event.position.y)),
                        delta_y_px: 0.0,
                        zoom,
                    });
                    cx.notify();
                    return;
                }
                let x_pt = down_ruler.snap_pointer_x_for_grid(
                    raw_x_pt,
                    grid_spacing,
                    snap,
                    event.modifiers.alt,
                );
                if let Some(payload) = down_ruler.tab_command_for_ruler_click(x_pt) {
                    let mut cb = NoopChromeCallbacks;
                    let _ = HostChromeRouter::activate_slot(
                        &mut view.state,
                        "format.tabs",
                        Some(payload),
                        &mut cb,
                    );
                    view.invalidate_document_caches();
                    cx.notify();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &MouseDownEvent, _window, _cx| {
                view.state.chrome.active_split_pane = pane;
                let recorded = right_bounds.get();
                let (origin_x, origin_y) = if f32::from(recorded.size.width) > 1.0 {
                    (recorded.origin.x, recorded.origin.y)
                } else {
                    let sb = if pane.is_secondary() {
                        view.split_scroll_handle.bounds()
                    } else {
                        view.scroll_handle.bounds()
                    };
                    (sb.origin.x, sb.origin.y - px(RULER_THICKNESS_PX as f32))
                };
                let local_x = f64::from(f32::from(event.position.x - origin_x));
                let local_y = f64::from(f32::from(event.position.y - origin_y));
                let raw_x_pt = (local_x - page_screen_left) / zoom;
                let tab_stop_index =
                    match right_ruler.hit_test_horizontal_handle(raw_x_pt, local_y, zoom) {
                        Some(RulerDragHandle::TabStop { index }) => Some(index),
                        _ => None,
                    };
                let tab_position_pt = if let Some(idx) = tab_stop_index {
                    right_ruler.tab_stops.get(idx).map(|s| s.position_pt)
                } else {
                    let printable_end = right_ruler.page_width_pt - right_ruler.right_margin_pt;
                    (raw_x_pt >= right_ruler.left_margin_pt && raw_x_pt <= printable_end).then(
                        || {
                            (raw_x_pt - right_ruler.left_margin_pt)
                                .clamp(0.0, (printable_end - right_ruler.left_margin_pt).max(0.0))
                        },
                    )
                };
                view.ruler_context_menu = Some(HorizontalRulerContextMenuState {
                    ruler: right_ruler.clone(),
                    tab_stop_index,
                    tab_position_pt,
                });
            }),
        )
        .context_menu(move |menu, _window, cx| {
            build_horizontal_ruler_context_menu(menu, &w_menu, cx)
        })
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    prepaint_bounds.set(bounds);
                },
                move |bounds, (), window, cx| {
                    let spec = HorizontalRulerPaintSpec {
                        ruler: &paint_ruler,
                        page_screen_left,
                        zoom,
                        drag_state,
                        tokens,
                    };
                    paint_horizontal_ruler_contents(window, cx, bounds, &spec);
                },
            )
            .size_full(),
        )
}

pub(super) fn open_horizontal_ruler_action(
    view: &mut AppWorkspaceView,
    action: HorizontalRulerDoubleClickAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match action {
        HorizontalRulerDoubleClickAction::OpenParagraphIndents => {
            view.dialog_host.pending_paragraph_tab = Some(
                super::super::dialogs::formatting_dialogs::ParagraphDialogTab::IndentsAndSpacing,
            );
            view.state.chrome.active_dialog = crate::state::ActiveDialog::Paragraph;
        }
        HorizontalRulerDoubleClickAction::OpenPageSetup => {
            view.state.chrome.active_dialog = crate::state::ActiveDialog::PageSetup;
        }
        HorizontalRulerDoubleClickAction::OpenTabsAt { position_pt } => {
            view.dialog_host.pending_paragraph_tab =
                Some(super::super::dialogs::formatting_dialogs::ParagraphDialogTab::Tabs);
            view.dialog_host.pending_tab_stop_pt = Some(position_pt);
            view.state.chrome.active_dialog = crate::state::ActiveDialog::Paragraph;
        }
    }
    view.sync_active_dialog_to_window(window, cx);
    cx.notify();
}

pub(super) fn build_horizontal_ruler_context_menu(
    mut menu: PopupMenu,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> PopupMenu {
    let Some(ws_entity) = weak.upgrade() else {
        return menu;
    };
    let ws_ref = ws_entity.read(cx);
    let cat = rocx_i18n::catalog(ws_ref.state.session.locale());
    let read_only = is_ruler_read_only(&ws_ref.state.session);
    let ctx_state = ws_ref.ruler_context_menu.clone();
    if let Some(ref st) = ctx_state
        && let Some(idx) = st.tab_stop_index
        && let Some(payload) = st.ruler.clear_tab_stop_command(idx)
    {
        let w_clear = weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("ruler.clearTabStop"))
                .disabled(read_only)
                .on_click(move |_, _, app| {
                    let _ = w_clear.update(app, |view, cx| {
                        let mut cb = NoopChromeCallbacks;
                        let _ = HostChromeRouter::activate_slot(
                            &mut view.state,
                            "format.tabs",
                            Some(payload.clone()),
                            &mut cb,
                        );
                        view.invalidate_document_caches();
                        cx.notify();
                    });
                }),
        );
    }
    let clicked_tab_pt = ctx_state.and_then(|s| s.tab_position_pt);
    let w_tabs = weak.clone();
    menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.tabs.title"),
        ))
        .on_click(move |_, window, app| {
            let _ = w_tabs.update(app, |view, cx| {
                let action = HorizontalRulerDoubleClickAction::OpenTabsAt {
                    position_pt: clicked_tab_pt.unwrap_or(36.0),
                };
                open_horizontal_ruler_action(view, action, window, cx);
            });
        }),
    );
    let w_para = weak.clone();
    menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.paragraph.title"),
        ))
        .on_click(move |_, window, app| {
            let _ = w_para.update(app, |view, cx| {
                open_horizontal_ruler_action(
                    view,
                    HorizontalRulerDoubleClickAction::OpenParagraphIndents,
                    window,
                    cx,
                );
            });
        }),
    );
    let w_page = weak.clone();
    menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.pageSetup.title"),
        ))
        .on_click(move |_, window, app| {
            let _ = w_page.update(app, |view, cx| {
                open_horizontal_ruler_action(
                    view,
                    HorizontalRulerDoubleClickAction::OpenPageSetup,
                    window,
                    cx,
                );
            });
        }),
    )
}

pub(super) fn paint_horizontal_ruler_contents(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &HorizontalRulerPaintSpec<'_>,
) {
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let page_x0 = origin_x + spec.page_screen_left;
    let page_x1 = page_x0 + ruler.page_width_pt * zoom;
    let (eff_left_pt, eff_right_edge_pt) = match spec.drag_state {
        Some(drag) if drag.handle == RulerDragHandle::LeftMargin => (
            drag.current_page_pos_pt,
            ruler.page_width_pt - ruler.right_margin_pt,
        ),
        Some(drag) if drag.handle == RulerDragHandle::RightMargin => {
            (ruler.left_margin_pt, drag.current_page_pos_pt)
        }
        _ => (
            ruler.left_margin_pt,
            ruler.page_width_pt - ruler.right_margin_pt,
        ),
    };
    let content_x0 = page_x0 + eff_left_pt * zoom;
    let content_x1 = page_x0 + eff_right_edge_pt * zoom;

    if content_x0 > page_x0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(page_x0 as f32), px(origin_y as f32)),
                size: size(px((content_x0 - page_x0) as f32), px(ruler_h as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }
    if page_x1 > content_x1 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(content_x1 as f32), px(origin_y as f32)),
                size: size(px((page_x1 - content_x1) as f32), px(ruler_h as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }
    paint_horizontal_ruler_column_gaps(
        window,
        bounds,
        ruler,
        page_x0,
        zoom,
        spec.drag_state,
        tokens,
    );
    paint_horizontal_ruler_ticks(
        window,
        cx,
        bounds,
        spec,
        page_x0,
        page_x0 + ruler.left_margin_pt * zoom,
    );
    paint_horizontal_ruler_table_handles(
        window,
        bounds,
        ruler,
        page_x0,
        zoom,
        spec.drag_state,
        tokens,
    );
    paint_horizontal_ruler_markers(
        window,
        bounds,
        ruler,
        page_x0,
        zoom,
        spec.drag_state,
        tokens,
    );
}

pub(super) fn paint_horizontal_ruler_column_gaps(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    page_x0: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    let Some(info) = ruler.columns.as_ref() else {
        return;
    };
    if info.cols.len() < 2 {
        return;
    }
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    for (idx, pair) in info.cols.windows(2).enumerate() {
        let raw_gap_w = (pair[1].x0_pt - pair[0].x1_pt).max(0.0);
        let (gap_x0_pt, gap_x1_pt) = match drag_state {
            Some(drag) if drag.handle == RulerDragHandle::ColumnBoundary { col_index: idx } => (
                drag.current_page_pos_pt - raw_gap_w * 0.5,
                drag.current_page_pos_pt + raw_gap_w * 0.5,
            ),
            _ => (pair[0].x1_pt, pair[1].x0_pt),
        };
        let gx0 = page_x0 + gap_x0_pt * zoom;
        let gx1 = page_x0 + gap_x1_pt * zoom;
        let gw = (gx1 - gx0).max(2.0);
        window.paint_quad(fill(
            Bounds {
                origin: point(px(gx0 as f32), px(origin_y as f32)),
                size: size(px(gw as f32), px(ruler_h as f32)),
            },
            tokens.ruler_margin_bg,
        ));
        for edge_x in [gx0, gx0 + gw] {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(edge_x as f32), px((origin_y + 3.0) as f32)),
                    size: size(px(1.0), px((ruler_h - 6.0).max(2.0) as f32)),
                },
                tokens.ruler_border,
            ));
        }
    }
}

pub(super) fn paint_horizontal_ruler_table_handles(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    page_x0: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    let Some(tbl) = ruler.table_columns.as_ref() else {
        return;
    };
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let mut x_pt = tbl.left_pt;
    for (col_index, &w) in tbl.col_widths_pt.iter().enumerate() {
        x_pt += w;
        let draw_pt = match drag_state {
            Some(drag)
                if drag.handle
                    == RulerDragHandle::TableColumnBoundary {
                        table_id: tbl.table_id,
                        col_index,
                    } =>
            {
                drag.current_page_pos_pt
            }
            _ => x_pt,
        };
        let hx = page_x0 + draw_pt * zoom;
        let box_bounds = Bounds {
            origin: point(
                px((hx - 3.5) as f32),
                px((origin_y + (ruler_h - 9.0) * 0.5) as f32),
            ),
            size: size(px(7.0), px(9.0)),
        };
        window.paint_quad(PaintQuad {
            bounds: box_bounds,
            corner_radii: Corners::default(),
            background: tokens.ruler_bg.into(),
            border_widths: Edges::all(px(1.0)),
            border_color: tokens.ruler_marker,
            border_style: BorderStyle::Solid,
        });
        window.paint_quad(fill(
            Bounds {
                origin: point(
                    px((hx - 0.5) as f32),
                    px((origin_y + (ruler_h - 5.0) * 0.5) as f32),
                ),
                size: size(px(1.0), px(5.0)),
            },
            tokens.ruler_marker,
        ));
    }
}

pub(super) fn paint_horizontal_ruler_ticks(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &HorizontalRulerPaintSpec<'_>,
    page_x0: f64,
    content_x0: f64,
) {
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let unit_pt = ruler.unit.points_per_major_unit();
    let sub_divs = ruler.unit.subdivisions_per_major_unit();
    let sub_pt = unit_pt / f64::from(sub_divs);
    let min_sub = (-((ruler.left_margin_pt / sub_pt).floor() as i32)).min(0);
    let max_sub = (((ruler.page_width_pt - ruler.left_margin_pt) / sub_pt).ceil() as i32).max(1);
    let text_font = window.text_style().font();

    for idx in min_sub..=max_sub {
        let tick_x = content_x0 + f64::from(idx) * sub_pt * zoom;
        if tick_x < page_x0 || tick_x > page_x0 + ruler.page_width_pt * zoom {
            continue;
        }
        let is_major = idx.rem_euclid(sub_divs as i32) == 0;
        let is_half = !is_major && idx.rem_euclid((sub_divs / 2) as i32) == 0;
        let tick_h = if is_major {
            9.0
        } else if is_half {
            6.0
        } else {
            3.5
        };
        window.paint_quad(fill(
            Bounds {
                origin: point(px(tick_x as f32), px((origin_y + ruler_h - tick_h) as f32)),
                size: size(px(1.0), px(tick_h as f32)),
            },
            tokens.ruler_tick,
        ));
        if is_major && idx != 0 {
            let label_num = (idx / (sub_divs as i32)).abs();
            let text = SharedString::from(label_num.to_string());
            let runs = [TextRun {
                len: text.len(),
                font: text_font.clone(),
                color: tokens.ruler_tick,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            let shaped = window.text_system().shape_line(text, px(9.5), &runs, None);
            let _ = shaped.paint(
                point(px((tick_x + 2.0) as f32), px((origin_y + 1.5) as f32)),
                px(11.0),
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

pub(super) fn paint_horizontal_ruler_markers(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    page_x0: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let mut first_line_x = page_x0 + ruler.first_line_marker_pt() * zoom;
    let mut left_x = page_x0 + ruler.left_indent_marker_pt() * zoom;
    let mut right_x = page_x0 + ruler.right_indent_marker_pt() * zoom;

    if let Some(drag) = drag_state {
        match drag.handle {
            RulerDragHandle::FirstLineIndent => {
                first_line_x = page_x0 + drag.current_page_pos_pt * zoom;
            }
            RulerDragHandle::LeftIndent => {
                left_x = page_x0 + drag.current_page_pos_pt * zoom;
            }
            RulerDragHandle::RightIndent => {
                right_x = page_x0 + drag.current_page_pos_pt * zoom;
            }
            _ => {}
        }
    }

    paint_triangle_marker(
        window,
        first_line_x,
        origin_y + 2.0,
        true,
        tokens.ruler_marker,
    );
    paint_triangle_marker(
        window,
        left_x,
        origin_y + ruler_h - 8.0,
        false,
        tokens.ruler_marker,
    );
    paint_triangle_marker(
        window,
        right_x,
        origin_y + ruler_h - 8.0,
        false,
        tokens.ruler_marker,
    );

    for (idx, stop) in ruler.tab_stops.iter().enumerate() {
        if stop.alignment == TabStopAlignment::Clear {
            continue;
        }
        let tx = match drag_state {
            Some(drag) if drag.handle == RulerDragHandle::TabStop { index: idx } => {
                if drag.is_pull_off_delete() {
                    continue;
                }
                page_x0 + drag.current_page_pos_pt * zoom
            }
            _ => page_x0 + (ruler.left_margin_pt + stop.position_pt) * zoom,
        };
        paint_tab_marker(
            window,
            tx,
            origin_y + ruler_h - 9.0,
            stop.alignment,
            tokens.ruler_marker,
        );
    }
}

pub(super) fn paint_triangle_marker(
    window: &mut Window,
    center_x: f64,
    top_y: f64,
    points_down: bool,
    color: gpui_kit::Hsla,
) {
    let mut builder = PathBuilder::fill();
    let half_w = 4.5_f32;
    let h = 6.0_f32;
    let cx = center_x as f32;
    let ty = top_y as f32;
    if points_down {
        builder.move_to(point(px(cx - half_w), px(ty)));
        builder.line_to(point(px(cx + half_w), px(ty)));
        builder.line_to(point(px(cx), px(ty + h)));
    } else {
        builder.move_to(point(px(cx), px(ty)));
        builder.line_to(point(px(cx + half_w), px(ty + h)));
        builder.line_to(point(px(cx - half_w), px(ty + h)));
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

pub(super) fn paint_tab_marker(
    window: &mut Window,
    x: f64,
    top_y: f64,
    alignment: TabStopAlignment,
    color: gpui_kit::Hsla,
) {
    let stem = Bounds {
        origin: point(px((x - 0.75) as f32), px(top_y as f32)),
        size: size(px(1.5), px(7.0)),
    };
    window.paint_quad(fill(stem, color));
    if alignment == TabStopAlignment::Bar {
        return;
    }
    let foot_x = match alignment {
        TabStopAlignment::Right => x - 5.0,
        TabStopAlignment::Center | TabStopAlignment::Decimal | TabStopAlignment::Num => x - 3.0,
        TabStopAlignment::Left | TabStopAlignment::Bar | TabStopAlignment::Clear => x - 0.75,
    };
    let foot_w = match alignment {
        TabStopAlignment::Center | TabStopAlignment::Decimal | TabStopAlignment::Num => 6.0,
        TabStopAlignment::Left | TabStopAlignment::Right | TabStopAlignment::Clear => 5.0,
        TabStopAlignment::Bar => 1.5,
    };
    window.paint_quad(fill(
        Bounds {
            origin: point(px(foot_x as f32), px((top_y + 5.5) as f32)),
            size: size(px(foot_w as f32), px(1.5)),
        },
        color,
    ));
    if alignment == TabStopAlignment::Decimal {
        window.paint_quad(fill(
            Bounds {
                origin: point(px((x + 2.0) as f32), px((top_y + 2.0) as f32)),
                size: size(px(2.0), px(2.0)),
            },
            color,
        ));
    }
}
