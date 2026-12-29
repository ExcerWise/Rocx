use super::*;

pub(super) fn add_synonyms_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> (PopupMenu, bool) {
    if snap.synonym_word.is_none() {
        return (menu, false);
    }
    let synonyms = snap.synonyms.clone();
    let thesaurus_label = cat.translate("ribbon.slots.thesaurus");
    let th_shortcut = ws_weak.upgrade().and_then(|ent| {
        crate::keymap_bridge::shortcut_label_for_slot(
            "tools.thesaurus",
            &ent.read(cx).state.settings.custom_shortcuts,
        )
    });
    menu = menu.submenu(
        cat.translate("proofing.synonyms"),
        window,
        cx,
        move |mut sub, _, _| {
            for syn in &synonyms {
                let rep = syn.clone();
                let ws_s = ws_weak.clone();
                let cv_s = canvas_weak.clone();
                sub = sub.item(
                    PopupMenuItem::new(syn.clone()).on_click(move |_, win, app| {
                        run_menu_command(
                            "proof.replaceWithSynonym",
                            json!({ "synonym": rep }),
                            &ws_s,
                            &cv_s,
                            win,
                            app,
                        );
                    }),
                );
            }
            if !synonyms.is_empty() {
                sub = sub.separator();
            }
            let ws_th = ws_weak.clone();
            sub.item(
                crate::keymap_bridge::popup_menu_item_with_shortcut(
                    thesaurus_label.clone(),
                    th_shortcut.clone(),
                )
                .icon(lucide_15_icon(slot_icon("tools.thesaurus")))
                .on_click(move |_, win, app| {
                    let _ = ws_th.update(app, |ws, ws_cx| {
                        ws.open_dialog_for_kind(ActiveDialog::Thesaurus, win, ws_cx);
                    });
                }),
            )
        },
    );
    (menu, true)
}

pub(super) fn compliance_context_menu_labels(
    issue: &crate::ui::canvas_interaction::ContextMenuComplianceDiagnostic,
    cat: &Catalog,
) -> (String, String) {
    let correct_label = cat
        .translate("compliance.contextMenu.correctRule")
        .replace("{rule}", &issue.rule_title);
    let ignore_label = cat.translate("compliance.contextMenu.dontCheckThis");
    (correct_label, ignore_label)
}

pub(super) fn add_compliance_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> (PopupMenu, bool) {
    let Some(issue) = &snap.compliance_issue else {
        return (menu, false);
    };
    let (correct_label, ignore_label) = compliance_context_menu_labels(issue, cat);
    let issue_for_correct = issue.clone();
    let ws_correct = ws_weak.clone();
    menu = menu.item(
        PopupMenuItem::new(correct_label).on_click(move |_, window, app| {
            let _ = ws_correct.update(app, |ws, ws_cx| {
                ws.dialog_host.compliance_correct =
                    crate::ui::dialogs::compliance_dialog::ComplianceCorrectDialogState::from_context_issue(
                        &issue_for_correct,
                    );
                ws.dialog_host.pending_preserve_dialog = Some(ActiveDialog::ComplianceCorrect);
                ws.open_dialog_for_kind(ActiveDialog::ComplianceCorrect, window, ws_cx);
            });
        }),
    );

    let pid = issue.paragraph_id;
    let rule_id = issue.rule_id.clone();
    let hash = issue.occurrence_hash;
    menu = menu.item(
        PopupMenuItem::new(ignore_label).on_click(move |_, window, app| {
            run_menu_command(
                "proof.ignoreComplianceOccurrence",
                json!({
                    "paragraphId": pid,
                    "ruleId": rule_id,
                    "occurrenceHash": hash,
                }),
                &ws_weak,
                &canvas_weak,
                window,
                app,
            );
        }),
    );
    (menu, true)
}

pub(super) fn add_proofing_menu_items(
    menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    vis: &FeatureVisibility,
    cat: &Catalog,
    (ws_weak, canvas_weak): (WeakEntity<AppWorkspaceView>, WeakEntity<DocumentCanvasView>),
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (menu, added_sp) =
        add_spelling_menu_items(menu, snap, cat, ws_weak.clone(), canvas_weak.clone());
    let (menu, added_gr) =
        add_grammar_menu_items(menu, snap, cat, ws_weak.clone(), canvas_weak.clone());
    let (menu, added_comp) = if vis.is_enabled(FeatureGroup::Scientific) {
        add_compliance_menu_items(menu, snap, cat, ws_weak.clone(), canvas_weak.clone())
    } else {
        (menu, false)
    };
    let (menu, added_syn) =
        add_synonyms_menu_items(menu, snap, cat, ws_weak, canvas_weak, window, cx);
    if added_sp || added_gr || added_comp || added_syn {
        menu.separator()
    } else {
        menu
    }
}

pub(super) fn add_table_menu_items(
    mut menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    in_table: bool,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    if !in_table {
        return menu;
    }
    menu = menu.separator();
    for slot_id in [
        "table.insertRowAbove",
        "table.insertRowBelow",
        "table.deleteRow",
        "table.insertColumnLeft",
        "table.insertColumnRight",
        "table.deleteColumn",
        "table.mergeCells",
        "table.splitCell",
        "table.properties",
    ] {
        menu = add_slot_menu_item(
            menu,
            state,
            cat,
            slot_id,
            ws_weak.clone(),
            canvas_weak.clone(),
        );
    }
    menu
}

pub(crate) const fn drawing_context_menu_slots(is_shape: bool) -> &'static [&'static str] {
    if is_shape {
        &["shape.properties", "shape.resize", "shape.delete"]
    } else {
        &["image.resize", "image.crop", "image.delete"]
    }
}

pub(super) fn add_drawing_menu_items(
    mut menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    has_drawing: bool,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    if !has_drawing {
        return menu;
    }
    let vis = state.chrome.feature_visibility;
    let is_shape = rocx_commands::selected_drawing_is_shape(&state.session);
    if !is_shape && rocx_commands::selected_drawing_is_smartart(&state.session) {
        if !vis.is_enabled(FeatureGroup::SmartGraphics) {
            return menu;
        }
        return add_smartart_menu_items(menu.separator(), state, cat, ws_weak, canvas_weak);
    }
    if !is_shape && rocx_commands::selected_drawing_is_media_or_ole(&state.session) {
        if !vis.is_enabled(FeatureGroup::ShapesAndObjects) {
            return menu;
        }
        return add_media_ole_menu_items(menu.separator(), state, cat, ws_weak, canvas_weak);
    }
    if is_shape && !vis.is_enabled(FeatureGroup::ShapesAndObjects) {
        return menu;
    }
    menu = menu.separator();
    if !is_shape
        && rocx_commands::selected_drawing_is_barcode(&state.session)
        && vis.is_enabled(FeatureGroup::SmartGraphics)
    {
        let can_edit = !is_canvas_read_only(&state.session);
        let ws_edit = ws_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
                cat.translate("dialogs.barcode.editTitle"),
            ))
            .disabled(!can_edit)
            .on_click(move |_, window, app| {
                let _ = ws_edit.update(app, |ws, ws_cx| {
                    ws.open_dialog_for_kind(
                        crate::state::ActiveDialog::InsertBarcode,
                        window,
                        ws_cx,
                    );
                });
            }),
        );
    }
    for &slot_id in drawing_context_menu_slots(is_shape) {
        if vis.is_slot_visible(slot_id) {
            menu = add_slot_menu_item(
                menu,
                state,
                cat,
                slot_id,
                ws_weak.clone(),
                canvas_weak.clone(),
            );
        }
    }
    menu
}

/// Returns `true` when a translated canvas shortcut dispatch is permitted by `vis`.
#[must_use]
pub(crate) fn is_canvas_dispatch_allowed(dispatch: &KeyDispatch, vis: &FeatureVisibility) -> bool {
    match dispatch {
        KeyDispatch::Shortcut(req) => vis.is_command_visible(req.command.as_str()),
        KeyDispatch::HostDialog { dialog, .. } => vis.is_dialog_visible(*dialog),
        KeyDispatch::InsertText(_)
        | KeyDispatch::HostAction { .. }
        | KeyDispatch::CancelIme
        | KeyDispatch::Ignored => true,
    }
}

pub(super) fn add_smartart_menu_items(
    menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    let can_edit = !is_canvas_read_only(&state.session);
    let ws_edit = ws_weak.clone();
    let menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.smartArt.editTitle"),
        ))
        .disabled(!can_edit)
        .on_click(move |_, window, app| {
            let _ = ws_edit.update(app, |ws, ws_cx| {
                ws.open_dialog_for_kind(crate::state::ActiveDialog::SmartArt, window, ws_cx);
            });
        }),
    );
    let del_label = slot_descriptor("image.delete")
        .map(|d| cat.translate(d.label_key))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Delete".to_owned());
    menu.item(
        PopupMenuItem::new(del_label)
            .disabled(!can_edit)
            .on_click(move |_, _, app| {
                if let Ok(cmd_id) = CommandId::new("image.delete") {
                    let _ = ws_weak.update(app, |ws, ws_cx| {
                        let _ = execute_canvas_command_on_workspace(
                            ws,
                            CommandRequest::new(cmd_id, json!({})),
                            ws_cx,
                        );
                    });
                    let _ = canvas_weak.update(app, |_, cv_cx| cv_cx.notify());
                }
            }),
    )
}

pub(super) fn add_media_ole_menu_items(
    menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    let can_edit = !is_canvas_read_only(&state.session);
    let selected_id = state.session.selection().selected_drawing();
    let summary_opt = selected_id.and_then(|nid| {
        rocx_store::list_embedded_objects(state.session.package())
            .into_iter()
            .find(|item| item.node_id == nid)
    });

    let ws_props = ws_weak.clone();
    let mut menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.mediaOle.properties"),
        ))
        .disabled(!can_edit)
        .on_click(move |_, window, app| {
            let _ = ws_props.update(app, |ws, ws_cx| {
                ws.open_dialog_for_kind(crate::state::ActiveDialog::InsertMediaOle, window, ws_cx);
            });
        }),
    );

    if let Some(summary) = summary_opt
        && summary.kind != rocx_store::EmbeddedObjectKind::OnlineMedia
    {
        let nid = summary.node_id.0;
        let fname = summary
            .filename
            .clone()
            .unwrap_or_else(|| format!("attachment_{nid}"));
        let ws_ext = ws_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("dialogs.mediaOle.extractButton")).on_click(
                move |_, window, app| {
                    let fname_cloned = fname.clone();
                    let _ = ws_ext.update(app, |ws, ws_cx| {
                        ws.open_native_extract_media_dialog(nid, &fname_cloned, window, ws_cx);
                    });
                },
            ),
        );
    }

    menu.item(
        PopupMenuItem::new(cat.translate("dialogs.mediaOle.removeButton"))
            .disabled(!can_edit)
            .on_click(move |_, _, app| {
                if let Ok(cmd_id) = CommandId::new("media.remove") {
                    let _ = ws_weak.update(app, |ws, ws_cx| {
                        let _ = execute_canvas_command_on_workspace(
                            ws,
                            CommandRequest::new(cmd_id, json!({})),
                            ws_cx,
                        );
                    });
                    let _ = canvas_weak.update(app, |_, cv_cx| cv_cx.notify());
                }
            }),
    )
}

pub(super) fn add_slot_menu_item(
    menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    slot_id: &'static str,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    let slot = HostChromeRouter::slot_state(&state.session, &state.chrome, slot_id);
    let raw_label = slot_descriptor(slot_id)
        .map(|d| cat.translate(d.label_key))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slot_id.to_owned());
    let label = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
        crate::chrome_router::ensure_menu_ellipsis(raw_label)
    } else {
        raw_label
    };
    let shortcut =
        crate::keymap_bridge::shortcut_label_for_slot(slot_id, &state.settings.custom_shortcuts);
    menu.item(
        crate::keymap_bridge::popup_menu_item_with_shortcut(label, shortcut)
            .disabled(!slot.enabled)
            .on_click(move |_, window, app| {
                if let Some(dialog) = dialog_for_slot(slot_id) {
                    let _ = ws_weak.update(app, |ws, ws_cx| {
                        ws.open_dialog_for_kind(dialog, window, ws_cx);
                    });
                    return;
                }
                let _ = ws_weak.update(app, |ws, ws_cx| {
                    if matches!(slot_id, "edit.paste" | "edit.pastePlain") {
                        if let Ok(cmd_id) = CommandId::new("edit.paste") {
                            let mode = if slot_id == "edit.pastePlain" {
                                "keepTextOnly"
                            } else {
                                ws.state.settings.default_paste_mode.as_command_mode()
                            };
                            let _ = execute_canvas_command_on_workspace(
                                ws,
                                CommandRequest::new(cmd_id, json!({ "mode": mode })),
                                ws_cx,
                            );
                        }
                    } else {
                        let mut cb = NoopChromeCallbacks;
                        let res =
                            HostChromeRouter::activate_slot(&mut ws.state, slot_id, None, &mut cb);
                        if let ChromeActivationResult::HostActionRequested { action, .. } = res {
                            ws.trigger_host_action(action, window, ws_cx);
                        } else if let ChromeActivationResult::Error { message, .. } = res {
                            ws.state
                                .chrome
                                .set_status_banner(crate::state::StatusBannerKind::Error, message);
                        } else {
                            if matches!(slot_id, "edit.cut" | "edit.copy") {
                                sync_os_clipboard_after_copy(ws, ws_cx);
                            }
                            ws.invalidate_document_caches();
                        }
                    }
                    ws_cx.notify();
                });
                let _ = canvas_weak.update(app, |cv, cv_cx| {
                    cv.notify_ime_and_selection(window, cv_cx);
                    cv_cx.notify();
                });
            }),
    )
}

pub(super) fn run_menu_command(
    command: &str,
    params: serde_json::Value,
    ws_weak: &WeakEntity<AppWorkspaceView>,
    canvas_weak: &WeakEntity<DocumentCanvasView>,
    window: &mut Window,
    app: &mut App,
) {
    let Ok(cmd) = CommandId::new(command) else {
        return;
    };
    let _ = ws_weak.update(app, |ws, ws_cx| {
        let _ = execute_canvas_command_on_workspace(ws, CommandRequest::new(cmd, params), ws_cx);
        ws_cx.notify();
    });
    let _ = canvas_weak.update(app, |cv, cv_cx| {
        cv.notify_ime_and_selection(window, cv_cx);
        cv_cx.notify();
    });
}

pub(super) fn apply_right_click_hit(
    session: &mut EditorSession,
    page_idx: usize,
    page_pt: (f64, f64),
) {
    if let Ok(layout) = session.ensure_layout()
        && let Some(hit) = hit_test_drawing_at_page_point(layout, page_idx, page_pt)
    {
        if !is_canvas_read_only(session) {
            let _ = select_drawing_at_hit(session, &hit);
        }
    } else if session.selection().is_caret_collapsed() {
        let _ = hit_test_and_select_at_page_point(session, page_idx, page_pt, false);
    }
}

pub(super) const fn document_canvas_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "docx-canvas-surface",
        SplitPaneFocus::Bottom => "docx-canvas-surface-bottom",
    }
}

pub(super) fn resolve_a11y_snapshot_for_session(
    cache_cell: &RefCell<Option<A11yCacheEntry>>,
    session: &EditorSession,
    visible_pages: &[usize],
    geometry: &DocumentViewportGeometry,
    os_scale: f32,
    origin: (f64, f64),
) -> A11yDocumentSnapshot {
    let Some(layout) = session.cached_layout() else {
        *cache_cell.borrow_mut() = None;
        return A11yDocumentSnapshot::default();
    };
    let sel = session.selection();
    let key = A11ySnapshotCacheKey {
        doc_id: session.document_id().clone(),
        revision: session.store().revision(),
        layout_ptr: std::ptr::from_ref(layout.as_ref()) as usize,
        markup_mode: session.markup_mode(),
        markup_filter_hash: session.markup_filter().fingerprint(),
        visible_pages: visible_pages.to_vec(),
        anchor: sel.anchor(),
        focus: sel.focus(),
        geometry_signature: (
            geometry.total_width_px.to_bits(),
            geometry.total_height_px.to_bits(),
            os_scale.to_bits(),
            geometry.pages.len(),
        ),
        viewport_config: geometry.config,
    };
    if let Some((cached_key, cached_origin, cached_snap)) = cache_cell.borrow().as_ref()
        && *cached_key == key
    {
        let mut snap = cached_snap.clone();
        let dx = (origin.0 - cached_origin.0) as f32;
        let dy = (origin.1 - cached_origin.1) as f32;
        snap.translate_by(dx, dy);
        return snap;
    }
    let built =
        build_a11y_document_snapshot(session, layout, visible_pages, Some(geometry), origin);
    *cache_cell.borrow_mut() = Some((key, origin, built.clone()));
    built
}

pub(super) fn resolve_a11y_snapshot_cached(
    cache_cell: &RefCell<Option<A11yCacheEntry>>,
    workspace: &WeakEntity<AppWorkspaceView>,
    frame: &CanvasRenderFrame,
    origin: (f64, f64),
    cx: &App,
) -> A11yDocumentSnapshot {
    let Some(ws_ent) = workspace.upgrade() else {
        return A11yDocumentSnapshot::default();
    };
    let ws = ws_ent.read(cx);
    resolve_a11y_snapshot_for_session(
        cache_cell,
        &ws.state.session,
        &frame.visible_pages,
        &frame.geometry,
        frame.os_scale,
        origin,
    )
}

pub(super) fn paint_canvas_sheets_and_tiles(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let viewport_clip = window.content_mask().bounds;
    let paint_shadow = frame.geometry.shows_sheet_shadow();
    for page in &frame.geometry.pages {
        let sheet = page_bounds_in_window(bounds, page);
        if sheet.intersect(&viewport_clip).is_empty() {
            continue;
        }
        paint_page_sheet(window, sheet, paint_shadow, frame.tokens);
    }
    for slice in &frame.tiles {
        let Some(image) = slice.image.as_ref() else {
            continue;
        };
        let tile_bounds = Bounds {
            origin: point(
                bounds.origin.x + px(slice.scheduled.screen_x_px as f32),
                bounds.origin.y + px(slice.scheduled.screen_y_px as f32),
            ),
            size: size(
                px(slice.scheduled.screen_width_px as f32),
                px(slice.scheduled.screen_height_px as f32),
            ),
        };
        let paint_bounds = frame
            .geometry
            .page_screen_rect(slice.scheduled.key.page_index)
            .map_or(tile_bounds, |page| {
                tile_bounds.intersect(&page_bounds_in_window(bounds, page))
            });
        if paint_bounds.size.width <= Pixels::ZERO || paint_bounds.size.height <= Pixels::ZERO {
            continue;
        }
        let _ = window.paint_image(
            paint_bounds,
            tile_bounds,
            Corners::default(),
            Arc::clone(image),
            0,
            false,
        );
    }
}

pub(super) fn clip_rect_to_visible_band(
    page: &PageViewportRect,
    rect_pt: kurbo::Rect,
) -> Option<kurbo::Rect> {
    let y0 = rect_pt.y0.max(page.visible_y_min_pt);
    let y1 = rect_pt.y1.min(page.visible_y_max_pt);
    if y1 <= y0 {
        return None;
    }
    Some(kurbo::Rect::new(rect_pt.x0, y0, rect_pt.x1, y1))
}

fn inspector_highlight_hex(tone: &str) -> u32 {
    match tone {
        "error" => 0xDC2626,
        "warning" => 0xD97706,
        "info" => 0x2563EB,
        _ => 0x64748B,
    }
}

fn paint_inspector_highlights(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    for hl in &frame.inspector_highlights {
        let Some(page) = frame.geometry.page_screen_rect(hl.page_index) else {
            continue;
        };
        let mut fill_color: Hsla = rgb(inspector_highlight_hex(&hl.tone)).into();
        fill_color.a = if hl.primary { 0.24 } else { 0.16 };
        let mut border_color: Hsla = rgb(inspector_highlight_hex(&hl.tone)).into();
        border_color.a = if hl.primary { 0.9 } else { 0.65 };
        for rect in &hl.rects_pt {
            if let Some(clipped) = clip_rect_to_visible_band(page, *rect)
                && let Some(quad_bounds) =
                    page_rect_to_window_bounds(&frame.geometry, bounds, hl.page_index, clipped)
            {
                window.paint_quad(PaintQuad {
                    bounds: quad_bounds,
                    corner_radii: Corners::all(px(2.0)),
                    background: fill_color.into(),
                    border_widths: Edges::all(px(1.5)),
                    border_color,
                    border_style: BorderStyle::Solid,
                });
            }
        }
    }
}

pub(super) fn paint_canvas_overlays(
    frame: &CanvasRenderFrame,
    extras: &CanvasOverlayExtras,
    caret_visible: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    paint_inspector_highlights(frame, bounds, window);
    for sel in &frame.selection_rects {
        if let Some(page) = frame.geometry.page_screen_rect(sel.page_index)
            && let Some(clipped) = clip_rect_to_visible_band(page, sel.rect)
            && let Some(quad_bounds) =
                page_rect_to_window_bounds(&frame.geometry, bounds, sel.page_index, clipped)
        {
            window.paint_quad(fill(quad_bounds, frame.tokens.selection_fill));
        }
    }
    for ime in &frame.ime_rects {
        if let Some(page) = frame.geometry.page_screen_rect(ime.page_index)
            && let Some(clipped) = clip_rect_to_visible_band(page, ime.rect)
            && let Some(ime_bounds) =
                page_rect_to_window_bounds(&frame.geometry, bounds, ime.page_index, clipped)
        {
            let line_bounds = Bounds {
                origin: point(
                    ime_bounds.origin.x,
                    ime_bounds.origin.y + ime_bounds.size.height - px(2.0),
                ),
                size: size(ime_bounds.size.width.max(px(2.0)), px(2.0)),
            };
            window.paint_quad(fill(line_bounds, frame.tokens.ime_underline));
        }
    }
    if caret_visible
        && let Some(caret) = &frame.caret_rect
        && let Some(page) = frame.geometry.page_screen_rect(caret.page_index)
    {
        let top_pt = caret.top_pt.max(page.visible_y_min_pt);
        let bot_pt = (caret.top_pt + caret.height_pt).min(page.visible_y_max_pt);
        if bot_pt > top_pt {
            let zoom = frame.geometry.zoom;
            let x = bounds.origin.x + px((page.screen_x_px + caret.x_pt * zoom) as f32);
            let y = bounds.origin.y
                + px((page.screen_y_px + (top_pt - page.visible_y_min_pt) * zoom) as f32);
            let h = ((bot_pt - top_pt) * zoom).max(1.0) as f32;
            let caret_bounds = Bounds {
                origin: point(x, y),
                size: size(px(1.5), px(h)),
            };
            window.paint_quad(fill(caret_bounds, frame.tokens.caret));
        }
    }
    paint_drawing_overlay(
        frame,
        extras.drawing_preview,
        extras.drawing_rotation_preview,
        bounds,
        window,
        cx,
    );
    paint_header_footer_dividers(frame, extras.hovered_hf_target, bounds, window);
    paint_text_drop_caret_overlay(frame, extras.text_drop_caret.as_ref(), bounds, window, cx);
    paint_table_inserter_guide(frame, extras.hovered_table_inserter, bounds, window);
    paint_ruler_drag_overlay(frame, bounds, window, cx);
    paint_table_resize_overlay(
        frame,
        extras.table_resize_preview.as_ref(),
        bounds,
        window,
        cx,
    );
    if let Some((page_idx, rect)) = extras.redaction_area_preview
        && let Some(page) = frame.geometry.page_screen_rect(page_idx)
        && let Some(clipped) = clip_rect_to_visible_band(page, rect)
        && let Some(quad_bounds) =
            page_rect_to_window_bounds(&frame.geometry, bounds, page_idx, clipped)
    {
        let (fill_rgba, border_rgba) = if cx.theme().is_dark() {
            (0xf871_7144_u32, 0xf871_71eb_u32)
        } else {
            (0xdc26_2638_u32, 0xb91c_1cdc_u32)
        };
        window.paint_quad(PaintQuad {
            bounds: quad_bounds,
            corner_radii: Corners::all(px(0.0)),
            background: gpui_kit::rgba(fill_rgba).into(),
            border_widths: Edges::all(px(1.5)),
            border_color: gpui_kit::rgba(border_rgba).into(),
            border_style: gpui_kit::BorderStyle::Solid,
        });
    }
}
