use super::*;

/// Maps `PageUp` / `PageDown` (with optional `Shift` extension) to a [`PageDirection`].
pub(crate) fn page_navigation_key(
    keystroke: &gpui_kit::Keystroke,
) -> Option<(PageDirection, bool)> {
    let m = &keystroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let dir = match keystroke.key.as_str() {
        "pageup" | "page_up" => PageDirection::Up,
        "pagedown" | "page_down" => PageDirection::Down,
        _ => return None,
    };
    Some((dir, m.shift))
}

pub(super) fn compute_drawing_drag_delta(
    start_page_pt: (f64, f64),
    page_pt: (f64, f64),
) -> (f64, f64) {
    (page_pt.0 - start_page_pt.0, page_pt.1 - start_page_pt.1)
}

pub(super) fn axis_distance_to_band(coord: f64, band_start: f64, band_span: f64) -> f64 {
    let band_end = band_start + band_span;
    if coord < band_start {
        band_start - coord
    } else if coord > band_end {
        coord - band_end
    } else {
        0.0
    }
}

pub(super) fn project_drag_target_point(
    geometry: &DocumentViewportGeometry,
    viewport_origin_px: (f64, f64),
    drag: &CanvasPointerDrag,
    window_pt: (f64, f64),
) -> Option<(usize, (f64, f64))> {
    match drag {
        CanvasPointerDrag::TextSelect { .. } | CanvasPointerDrag::TextMove(_) => {
            geometry.window_to_nearest_page_point(viewport_origin_px, (0.0, 0.0), window_pt)
        }
        CanvasPointerDrag::Drawing { page_index, .. }
        | CanvasPointerDrag::TableResize { page_index, .. }
        | CanvasPointerDrag::RedactionArea { page_index, .. } => geometry
            .project_window_point_to_page(
                viewport_origin_px,
                (0.0, 0.0),
                *page_index,
                window_pt,
                false,
            )
            .map(|pt| (*page_index, pt)),
    }
}

pub(super) fn cancel_ime_for_gutter_click(session: &mut rocx_commands::EditorSession) -> bool {
    DocumentImeController::unmark_text(session).unwrap_or(false)
}

pub(super) fn scroll_delta_y(delta: ScrollDelta) -> f32 {
    match delta {
        ScrollDelta::Lines(pt) => pt.y,
        ScrollDelta::Pixels(pt) => f32::from(pt.y),
    }
}

pub(super) fn resolve_default_paste_shortcut_request(
    req: &mut CommandRequest,
    default_mode: crate::profile::DefaultPasteMode,
) {
    if req.command.as_str() == "edit.paste"
        && matches!(
            req.params["mode"].as_str(),
            None | Some("keepSourceFormatting")
        )
    {
        if !req.params.is_object() {
            req.params = json!({});
        }
        if let Some(obj) = req.params.as_object_mut() {
            obj.insert(
                "mode".to_owned(),
                serde_json::Value::String(default_mode.as_command_mode().to_owned()),
            );
        }
    }
}

pub(super) fn prepare_paste_with_backend(
    session: &rocx_commands::EditorSession,
    req: &mut CommandRequest,
    backend: &mut dyn OsClipboardBackend,
    chrome: &mut crate::state::DesktopChromeState,
) -> PastePrepareResult {
    let mode = match req.params["mode"].as_str() {
        Some("keepTextOnly" | "plainText") => PasteMode::KeepTextOnly,
        Some("mergeFormatting") => PasteMode::MergeFormatting,
        _ => PasteMode::KeepSourceFormatting,
    };
    match prepare_paste_command(session, mode, req.clone(), backend) {
        Ok(prepared) => {
            *req = prepared;
            PastePrepareResult::Ready
        }
        Err(NativeIoError::ClipboardUnavailable(_)) => PastePrepareResult::FallbackHost,
        Err(err) => {
            chrome.set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            PastePrepareResult::Abort
        }
    }
}

pub(super) fn execute_canvas_command_on_workspace(
    ws: &mut AppWorkspaceView,
    mut req: CommandRequest,
    cx: &App,
) -> bool {
    if req.command.as_str() == "edit.paste" && !inject_os_clipboard_if_needed(ws, &mut req, cx) {
        return false;
    }
    let is_zoom = super::viewport_geometry::is_zoom_command_id(req.command.as_str());
    let zoom_before = ws.state.session.zoom();
    let zoom_anchors = if is_zoom {
        ws.capture_zoom_anchors()
    } else {
        (None, None)
    };
    let outcome = match ws.state.session.execute_command(req.clone()) {
        Ok(outcome) => outcome,
        Err(err) => {
            let msg = localized_command_error(ws.state.session.locale(), &err);
            ws.announce_command_error(msg);
            return false;
        }
    };
    ws.announce_toggle_slot_state(req.command.as_str());
    if matches!(req.command.as_str(), "edit.copy" | "edit.cut") {
        sync_os_clipboard_after_copy(ws, cx);
    }
    if req.command.as_str() == "proof.addCustomWord"
        && let Some(word) = outcome.data["word"].as_str()
    {
        let dict_path = ws.state.profile.custom_dictionary_path();
        if !ws.state.session.sandbox().is_confined()
            || ws
                .state
                .session
                .sandbox()
                .resolve_write_path(&dict_path)
                .is_ok()
        {
            let _ = crate::profile::append_custom_word(&dict_path, word);
        }
    }
    if outcome.changed || matches!(req.command.as_str(), "form.nextField" | "form.prevField") {
        ws.state.sync_chrome_from_session();
        ws.invalidate_document_caches();
    }
    if is_zoom {
        if (ws.state.session.zoom() - zoom_before).abs() > f64::EPSILON {
            ws.restore_zoom_anchors(zoom_anchors);
        }
    } else if outcome.changed
        || matches!(
            req.command.as_str(),
            "edit.moveCaret" | "form.nextField" | "form.prevField"
        )
    {
        ws.ensure_caret_visible();
    }
    true
}

pub(crate) fn sync_os_clipboard_after_copy(ws: &mut AppWorkspaceView, cx: &App) {
    let mut backend = ArboardClipboard;
    match push_session_clipboard_to_backend(&ws.state.session, &mut backend) {
        Ok(()) => {}
        Err(NativeIoError::ClipboardUnavailable(_)) => {
            if let Some(text) = ws
                .state
                .session
                .last_clipboard()
                .and_then(|c| c.plain_text.as_deref())
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            }
        }
        Err(err) => {
            ws.state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
        }
    }
}

pub(crate) fn inject_os_clipboard_if_needed(
    ws: &mut AppWorkspaceView,
    req: &mut CommandRequest,
    cx: &App,
) -> bool {
    let mut backend = ArboardClipboard;
    match prepare_paste_with_backend(&ws.state.session, req, &mut backend, &mut ws.state.chrome) {
        PastePrepareResult::Ready => true,
        PastePrepareResult::FallbackHost => {
            inject_gpui_text_fallback(&ws.state, req, cx);
            true
        }
        PastePrepareResult::Abort => false,
    }
}

pub(super) fn inject_gpui_text_fallback(
    state: &DocumentWindowState,
    req: &mut CommandRequest,
    cx: &App,
) {
    let os_text = cx.read_from_clipboard().and_then(|item| item.text());
    apply_gpui_text_fallback(state, req, os_text);
}

pub(super) fn apply_gpui_text_fallback(
    state: &DocumentWindowState,
    req: &mut CommandRequest,
    os_text: Option<String>,
) {
    let Some(text) = os_text.filter(|t| !t.is_empty()) else {
        // Explicit empty payload prevents `edit.paste` / `edit.pastePlain` from using stale internal clipboard.
        if let Some(obj) = req.params.as_object_mut() {
            obj.insert(
                "plainText".to_owned(),
                serde_json::Value::String(String::new()),
            );
        }
        return;
    };
    let session_text = state
        .session
        .last_clipboard()
        .and_then(|c| c.plain_text.as_deref());
    if session_text == Some(text.as_str()) {
        return;
    }
    if let Some(obj) = req.params.as_object_mut() {
        obj.insert("plainText".to_owned(), serde_json::Value::String(text));
    }
}

/// Returns `true` when `session` currently accepts text input via OS character / IME events.
#[must_use]
pub fn canvas_accepts_text_input(session: &rocx_commands::EditorSession) -> bool {
    if is_canvas_read_only(session) {
        return false;
    }
    let edit_ok = CommandId::new("edit.insertText")
        .ok()
        .is_some_and(|cmd| session.can_execute(&cmd).enabled);
    let ime_ok = CommandId::new("ime.start")
        .ok()
        .is_some_and(|cmd| session.can_execute(&cmd).enabled);
    edit_ok && ime_ok
}

pub(super) fn badge_rect_within_visible_band(
    page: &PageViewportRect,
    rect_pt: kurbo::Rect,
) -> bool {
    rect_pt.y0.is_finite()
        && rect_pt.y1.is_finite()
        && page.visible_y_min_pt.is_finite()
        && page.visible_y_max_pt.is_finite()
        && page.visible_y_max_pt > page.visible_y_min_pt
        && rect_pt.y0 >= page.visible_y_min_pt
        && rect_pt.y1 <= page.visible_y_max_pt
}

pub(crate) fn visible_textbox_badges_for_page(
    frame: &CanvasRenderFrame,
    page: &PageViewportRect,
) -> Vec<crate::ui::canvas_interaction::TextBoxCanvasBadge> {
    if matches!(
        frame.geometry.view_mode,
        DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
    ) || !page.visible_y_min_pt.is_finite()
        || !page.visible_y_max_pt.is_finite()
        || page.visible_y_max_pt <= page.visible_y_min_pt
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for badge in &frame.textbox_badges {
        if badge.page_index != page.page_index {
            continue;
        }
        let chain_badge_rect_pt = badge
            .chain_badge_rect_pt
            .filter(|&r| badge_rect_within_visible_band(page, r));
        let overflow_badge_rect_pt = badge
            .overflow_badge_rect_pt
            .filter(|&r| badge.has_overflow && badge_rect_within_visible_band(page, r));
        if chain_badge_rect_pt.is_none() && overflow_badge_rect_pt.is_none() {
            continue;
        }
        let mut filtered = badge.clone();
        filtered.chain_badge_rect_pt = chain_badge_rect_pt;
        filtered.overflow_badge_rect_pt = overflow_badge_rect_pt;
        out.push(filtered);
    }
    out
}

pub(super) fn push_textbox_badge_elements(
    frame: &CanvasRenderFrame,
    page: &PageViewportRect,
    badge: &crate::ui::canvas_interaction::TextBoxCanvasBadge,
    pane_tag: &str,
    z: f64,
    out: &mut Vec<AnyElement>,
) {
    if let (Some(chain_id), Some(chain_rect)) = (badge.linked_txbx_id, badge.chain_badge_rect_pt) {
        let seq = badge.linked_txbx_seq.unwrap_or(0);
        let left_px = (page.screen_x_px + chain_rect.x0 * z) as f32;
        let top_px = (page.screen_y_px + (chain_rect.y0 - page.visible_y_min_pt) * z) as f32;
        let id = format!(
            "tbx-chain-{}-p{}{pane_tag}",
            badge.drawing_id.0, badge.page_index
        );
        out.push(
            h_flex()
                .id(SharedString::from(id))
                .absolute()
                .left(px(left_px))
                .top(px(top_px))
                .h(px(15.0))
                .px_1p5()
                .gap_1()
                .items_center()
                .rounded_sm()
                .bg(rgb(0x00EC_F3FF))
                .border_1()
                .border_color(frame.tokens.drawing_outline)
                .text_color(frame.tokens.drawing_outline)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(
                    lucide_15_icon(IconName::Link)
                        .size(px(10.0))
                        .text_color(frame.tokens.drawing_outline),
                )
                .child(format!("#{chain_id} · {seq}"))
                .into_any_element(),
        );
    }
    if let Some(ov_rect) = badge.overflow_badge_rect_pt {
        let left_px = (page.screen_x_px + ov_rect.x0 * z) as f32;
        let top_px = (page.screen_y_px + (ov_rect.y0 - page.visible_y_min_pt) * z) as f32;
        let id = format!(
            "tbx-ov-{}-p{}{pane_tag}",
            badge.drawing_id.0, badge.page_index
        );
        out.push(
            div()
                .id(SharedString::from(id))
                .absolute()
                .left(px(left_px))
                .top(px(top_px))
                .w(px(14.0))
                .h(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_xs()
                .bg(rgb(0x00DC_2626))
                .text_color(rgb(0x00FF_FFFF))
                .child(
                    lucide_15_icon(IconName::Plus)
                        .size(px(10.0))
                        .text_color(rgb(0x00FF_FFFF)),
                )
                .into_any_element(),
        );
    }
}

pub(super) fn form_tab_key_direction(keystroke: &gpui_kit::Keystroke) -> Option<bool> {
    if keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform {
        return None;
    }
    let lower = keystroke.key.trim().to_ascii_lowercase();
    if lower == "backtab" {
        return Some(false);
    }
    if lower == "tab" {
        return Some(!keystroke.modifiers.shift);
    }
    None
}

pub(super) fn build_canvas_context_menu(
    menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(ws_ent) = ws_weak.upgrade() else {
        return menu;
    };
    let (locale, read_only) = {
        let ws = ws_ent.read(cx);
        (
            ws.state.session.locale(),
            is_canvas_read_only(&ws.state.session),
        )
    };
    let cat = catalog(locale);
    if read_only {
        let ws = ws_ent.read(cx);
        return add_slot_menu_item(
            menu,
            &ws.state,
            cat,
            "edit.copy",
            ws_weak.clone(),
            canvas_weak,
        );
    }
    let vis = ws_ent.read(cx).state.chrome.feature_visibility;
    let menu = add_proofing_menu_items(
        menu,
        snap,
        &vis,
        cat,
        (ws_weak.clone(), canvas_weak.clone()),
        window,
        cx,
    );
    let ws = ws_ent.read(cx);
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.cut",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.copy",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.paste",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.pastePlain",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = menu.separator();
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "format.font",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "format.paragraph",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let mut menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "insert.hyperlink",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    if snap.has_hyperlink {
        let remove_label = cat.translate("hyperlinkPopup.removeLink");
        let link_id = snap.hyperlink_id;
        let ws_c = ws_weak.clone();
        let cv_c = canvas_weak.clone();
        let can_rm = CommandId::new("insert.removeHyperlink")
            .ok()
            .is_some_and(|cmd| ws.state.session.can_execute(&cmd).enabled);
        menu = menu.item(PopupMenuItem::new(remove_label).disabled(!can_rm).on_click(
            move |_, window, app| {
                let params = match link_id {
                    Some(id) => json!({ "hyperlinkId": id.0 }),
                    None => json!({}),
                };
                run_menu_command("insert.removeHyperlink", params, &ws_c, &cv_c, window, app);
            },
        ));
    }
    let zotero_hit = {
        let ordered = ws.state.session.ordered_selection();
        let pkg = ws.state.session.package();
        match ws.state.session.selection().story() {
            rocx_store::StoryScope::Body => rocx_store::find_zotero_citation_at_cursor(
                pkg.main_part(),
                ws.state.session.store().body().index(),
                ordered.start.paragraph_id,
                usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
            )
            .is_some(),
            _ => false,
        }
    };
    if zotero_hit {
        let ws_edit = ws_weak.clone();
        let ws_ref = ws_weak.clone();
        let ws_un = ws_weak.clone();
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(cat.translate("contextMenu.editZoteroCitation")).on_click(
                    move |_, window, app| {
                        let _ = ws_edit.update(app, |view, cx| {
                            view.activate_chrome_slot("zotero.addEditCitation", None, window, cx);
                        });
                    },
                ),
            )
            .item(
                PopupMenuItem::new(cat.translate("contextMenu.refreshZoteroCitations")).on_click(
                    move |_, window, app| {
                        let _ = ws_ref.update(app, |view, cx| {
                            view.activate_chrome_slot("zotero.refresh", None, window, cx);
                        });
                    },
                ),
            )
            .item(
                PopupMenuItem::new(cat.translate("contextMenu.unlinkZoteroCitations")).on_click(
                    move |_, window, app| {
                        let _ = ws_un.update(app, |view, cx| {
                            view.activate_chrome_slot("zotero.unlinkCitations", None, window, cx);
                        });
                    },
                ),
            );
    }
    let show_review_group = vis.is_enabled(FeatureGroup::Reviewing);
    let menu = if show_review_group || snap.active_comment_id.is_some() {
        add_review_menu_items(
            menu,
            snap,
            &ws.state.settings.custom_shortcuts,
            show_review_group,
            cat,
            (ws_weak.clone(), canvas_weak.clone()),
        )
    } else {
        menu
    };
    let menu = add_table_menu_items(
        menu,
        &ws.state,
        cat,
        snap.in_table,
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = if vis.is_enabled(FeatureGroup::Forms)
        && active_sdt_for_session(&ws.state.session).is_some()
    {
        add_slot_menu_item(
            menu.separator(),
            &ws.state,
            cat,
            "form.properties",
            ws_weak.clone(),
            canvas_weak.clone(),
        )
    } else {
        menu
    };
    let menu = if vis.is_enabled(FeatureGroup::SecurityPrivacy) {
        add_slot_menu_item(
            menu,
            &ws.state,
            cat,
            "review.redactSelection",
            ws_weak.clone(),
            canvas_weak.clone(),
        )
    } else {
        menu
    };
    add_drawing_menu_items(menu, &ws.state, cat, snap.has_drawing, ws_weak, canvas_weak)
}

pub(super) fn add_review_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    custom_shortcuts: &rocx_commands::CustomKeymap,
    show_review_group: bool,
    cat: &Catalog,
    (ws_weak, canvas_weak): (WeakEntity<AppWorkspaceView>, WeakEntity<DocumentCanvasView>),
) -> PopupMenu {
    menu = menu.separator();
    if show_review_group {
        let new_comment_label = cat.translate("comments.newComment");
        let ws_nc = ws_weak.clone();
        let nc_shortcut =
            crate::keymap_bridge::shortcut_label_for_slot("comment.new", custom_shortcuts);
        menu = menu.item(
            crate::keymap_bridge::popup_menu_item_with_shortcut(new_comment_label, nc_shortcut)
                .icon(lucide_15_icon(IconName::MessageSquarePlus))
                .disabled(!snap.can_add_comment)
                .on_click(move |_, window, app| {
                    let _ = ws_nc.update(app, |ws, ws_cx| {
                        ws.trigger_new_comment_composer(window, ws_cx);
                    });
                }),
        );
    }
    if let Some(comment_id) = snap.active_comment_id.as_ref() {
        if snap.active_comment_is_current_user {
            let cid_edit = comment_id.clone();
            let ws_edit = ws_weak.clone();
            menu = menu.item(
                PopupMenuItem::new(cat.translate("comments.editComment"))
                    .icon(lucide_15_icon(IconName::Pencil))
                    .disabled(!snap.can_edit_comment)
                    .on_click(move |_, window, app| {
                        let _ = ws_edit.update(app, |ws, ws_cx| {
                            ws.open_and_edit_comment(&cid_edit, window, ws_cx);
                        });
                    }),
            );
        }
        let cid_rm = comment_id.clone();
        let ws_rm = ws_weak.clone();
        let cv_rm = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("comments.removeComment"))
                .icon(lucide_15_icon(IconName::Trash))
                .disabled(!snap.can_remove_comment)
                .on_click(move |_, window, app| {
                    let _ = ws_rm.update(app, |ws, ws_cx| {
                        ws.delete_comment_from_pane(cid_rm.clone(), window, ws_cx);
                    });
                    let _ = cv_rm.update(app, |cv, cv_cx| {
                        cv.notify_ime_and_selection(window, cv_cx);
                        cv_cx.notify();
                    });
                }),
        );
    }
    if show_review_group && let Some(group_id) = snap.active_revision_group_id {
        let ws_acc = ws_weak.clone();
        let cv_acc = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("review.accept"))
                .disabled(!snap.can_accept_change)
                .on_click(move |_, window, app| {
                    run_menu_command(
                        "review.acceptChange",
                        json!({ "groupId": group_id }),
                        &ws_acc,
                        &cv_acc,
                        window,
                        app,
                    );
                }),
        );
        menu = menu.item(
            PopupMenuItem::new(cat.translate("review.reject"))
                .disabled(!snap.can_reject_change)
                .on_click(move |_, window, app| {
                    run_menu_command(
                        "review.rejectChange",
                        json!({ "groupId": group_id }),
                        &ws_weak,
                        &canvas_weak,
                        window,
                        app,
                    );
                }),
        );
    }
    menu
}

pub(super) fn add_spelling_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> (PopupMenu, bool) {
    if snap.suggestions.is_empty() && snap.spelling_word.is_none() {
        return (menu, false);
    }
    for suggestion in &snap.suggestions {
        let rep = suggestion.clone();
        let ws_c = ws_weak.clone();
        let cv_c = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(suggestion.clone()).on_click(move |_, window, app| {
                run_menu_command(
                    "proof.replaceMisspelling",
                    json!({ "replacement": rep }),
                    &ws_c,
                    &cv_c,
                    window,
                    app,
                );
            }),
        );
    }
    let word_opt = snap.spelling_word.clone();
    let ignore_label = cat.translate("proofing.ignoreAll");
    let ws_ig = ws_weak.clone();
    let cv_ig = canvas_weak.clone();
    let w1 = word_opt.clone();
    menu = menu.item(
        PopupMenuItem::new(ignore_label).on_click(move |_, window, app| {
            let params = match &w1 {
                Some(w) => json!({ "word": w }),
                None => json!({}),
            };
            run_menu_command("proof.ignoreWord", params, &ws_ig, &cv_ig, window, app);
        }),
    );

    if let Some(word) = word_opt {
        let add_label = cat.translate("proofing.addToDictionary");
        let ws_add = ws_weak;
        let cv_add = canvas_weak;
        menu = menu.item(
            PopupMenuItem::new(add_label).on_click(move |_, window, app| {
                let _ = ws_add.update(app, |ws, ws_cx| {
                    let _ =
                        add_and_save_custom_word(&ws.state.profile, &word, &mut ws.state.session);
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                });
                let _ = cv_add.update(app, |cv, cv_cx| {
                    cv.notify_ime_and_selection(window, cv_cx);
                    cv_cx.notify();
                });
            }),
        );
    }
    (menu, true)
}

pub(super) fn add_grammar_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> (PopupMenu, bool) {
    let Some(issue) = &snap.grammar_issue else {
        return (menu, false);
    };
    let cat_label = match issue.category {
        rocx_proof::ProofCategory::Grammar => cat.translate("proofing.categoryGrammar"),
        rocx_proof::ProofCategory::Style => cat.translate("proofing.categoryStyle"),
        rocx_proof::ProofCategory::Spelling => cat.translate("proofing.categorySpelling"),
        rocx_proof::ProofCategory::Compliance => cat.translate("proofing.categoryCompliance"),
    };
    menu = menu.item(PopupMenuItem::new(format!("[{cat_label}] {}", issue.message)).disabled(true));
    for suggestion in &issue.suggestions {
        let rep = suggestion.clone();
        let pid = issue.paragraph_id;
        let start = issue.utf16_start;
        let end = issue.utf16_end;
        let ws_c = ws_weak.clone();
        let cv_c = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(suggestion.clone()).on_click(move |_, window, app| {
                run_menu_command(
                    "proof.replaceMisspelling",
                    json!({
                        "paragraphId": pid,
                        "start": start,
                        "end": end,
                        "replacement": rep,
                    }),
                    &ws_c,
                    &cv_c,
                    window,
                    app,
                );
            }),
        );
    }
    let rule_code = issue.rule_code.clone();
    let disable_label = cat.translate("proofing.grammarDisableRule");
    menu = menu.item(
        PopupMenuItem::new(disable_label).on_click(move |_, window, app| {
            run_menu_command(
                "proof.ignoreRule",
                json!({ "ruleId": rule_code }),
                &ws_weak,
                &canvas_weak,
                window,
                app,
            );
        }),
    );
    (menu, true)
}
