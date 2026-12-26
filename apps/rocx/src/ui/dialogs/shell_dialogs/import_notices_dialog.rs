use super::*;

pub(super) const fn sym(
    glyph: &'static str,
    name: &'static str,
    codepoint: u32,
    category: SymbolCategory,
) -> SymbolEntry {
    SymbolEntry {
        glyph,
        name,
        codepoint,
        category,
    }
}

pub(super) fn entry_matches_query(entry: &SymbolEntry, raw_trimmed: &str, lower: &str) -> bool {
    if entry.glyph == raw_trimmed || entry.name.to_ascii_lowercase().contains(lower) {
        return true;
    }
    let hex = format!("{:04x}", entry.codepoint);
    let prefixed = format!("u+{hex}");
    let query_hex = lower.strip_prefix("u+").unwrap_or(lower);
    prefixed.contains(lower) || (!query_hex.is_empty() && hex.contains(query_hex))
}

pub(super) fn parse_go_to_numeric_value(raw: &str) -> Option<Value> {
    if raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('+').or_else(|| raw.strip_prefix('-')) {
        let sign = &raw[..1];
        let offset: u64 = rest.trim().parse().ok()?;
        if offset == 0 {
            return None;
        }
        return Some(Value::String(format!("{sign}{offset}")));
    }
    let abs: u64 = raw.parse().ok()?;
    if abs == 0 {
        return None;
    }
    Some(json!(abs))
}

pub(super) fn json_str_field(val: &Value, key: &str) -> String {
    val.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn json_usize_field(val: &Value, key: &str) -> usize {
    val.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}

pub(super) fn is_valid_core_prop_text(raw: &str) -> bool {
    raw.len() <= MAX_CORE_PROP_BYTES && raw.chars().all(is_xml10_char)
}

pub(super) fn is_session_read_only(session: &EditorSession) -> bool {
    if matches!(
        session.view_mode(),
        DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
    ) {
        return true;
    }
    let prot = read_document_protection(session.package());
    prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        )
}

pub(super) fn resolve_docprops_author(
    stored_creator: String,
    session_author: &str,
    is_read_only: bool,
) -> String {
    if !stored_creator.trim().is_empty() || is_read_only {
        return stored_creator;
    }
    let trimmed = session_author.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("author") {
        stored_creator
    } else {
        trimmed.to_owned()
    }
}

pub(super) const fn import_warning_kind_key(kind: ImportWarningKind) -> &'static str {
    match kind {
        ImportWarningKind::Loss => "dialogs.importNotices.kindLoss",
        ImportWarningKind::UnreadablePart => "dialogs.importNotices.kindUnreadable",
        ImportWarningKind::Repair => "dialogs.importNotices.kindRepair",
        ImportWarningKind::Truncated => "dialogs.importNotices.kindTruncated",
    }
}

pub(super) fn build_import_notices_list_card(
    notice: &ImportWarning,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let kind_lbl = cat.translate(import_warning_kind_key(notice.kind));
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .p_2()
        .rounded_sm()
        .bg(cx.theme().secondary.opacity(0.45))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .font_weight(FontWeight::SEMIBOLD)
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(kind_lbl),
                )
                .when_some(
                    notice.part.as_deref().filter(|s| !s.is_empty()),
                    |hdr, part| {
                        hdr.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .line_height(gpui_kit::relative(1.4))
                                .text_color(cx.theme().muted_foreground)
                                .child(fmt_key(
                                    cat,
                                    "dialogs.importNotices.partPrefix",
                                    &[("part", part)],
                                )),
                        )
                    },
                ),
        )
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .child(notice.message.clone()),
        )
        .into_any_element()
}

pub(super) fn import_notices_scroll_viewport()
-> impl gpui_kit::ParentElement + gpui_kit::Styled + gpui_kit::IntoElement {
    v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(IMPORT_NOTICES_LIST_MAX_HEIGHT_PX))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
}

pub(super) fn wrap_import_notices_outer_frame(
    list: impl gpui_kit::IntoElement,
    border: gpui_kit::Hsla,
    bg: gpui_kit::Hsla,
) -> gpui_kit::Div {
    div()
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
        .overflow_hidden()
        .child(list)
}

pub(in super::super) fn build_import_notices_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.import_notices;
    let total_s = st.notices.len().to_string();
    let mut body = vec![
        div()
            .text_sm()
            .line_height(gpui_kit::relative(1.4))
            .font_weight(FontWeight::MEDIUM)
            .child(fmt_key(
                cat,
                "dialogs.importNotices.summary",
                &[("count", &total_s)],
            ))
            .into_any_element(),
    ];
    if let Some(status) = st.status_notice.as_deref()
        && let Some(banner) = info_banner(Some(status), cx)
    {
        body.push(banner);
    }

    let mut filter_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for filter in ImportNoticeFilter::ALL {
        let count = st.notices.iter().filter(|n| filter.matches(n.kind)).count();
        let label = format!("{} ({count})", cat.translate(filter.label_key()));
        let w = weak.clone();
        filter_row = filter_row.child(
            option_pill(
                SharedString::from(format!("imp-notice-filter-{filter:?}")),
                label,
                st.filter == filter,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |v, cx| {
                    v.dialog_host.import_notices.filter = filter;
                    cx.notify();
                });
            }),
        );
    }
    body.push(filter_row.into_any_element());

    let filtered = st.filtered_notices();
    let mut list = import_notices_scroll_viewport();
    if filtered.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.importNotices.empty")),
        );
    } else {
        for notice in filtered {
            list = list.child(build_import_notices_list_card(notice, cat, cx));
        }
    }
    body.push(
        wrap_import_notices_outer_frame(list, cx.theme().border, cx.theme().background)
            .into_any_element(),
    );

    let w_copy = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .items_center()
        .gap_3()
        .w_full()
        .child(
            Button::new("dlg-import-notices-copy")
                .outline()
                .icon(lucide_15_icon(IconName::Copy))
                .label(cat.translate("dialogs.importNotices.copyDetails"))
                .disabled(st.notices.is_empty())
                .on_click(move |_, _, app| {
                    let _ = w_copy.update(app, |view, cx| {
                        let c = rocx_i18n::catalog(view.state.session.locale());
                        let report = view.dialog_host.import_notices.to_plain_text_report(c);
                        if let Ok(mut cb) = arboard::Clipboard::new()
                            && cb.set_text(report).is_ok()
                        {
                            view.dialog_host.import_notices.status_notice =
                                Some(c.translate("dialogs.importNotices.copied"));
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("dlg-close")
                .primary()
                .label(cat.translate("common.close"))
                .on_click(move |_, window, app| {
                    let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .into_any_element();

    (body, footer)
}

pub(super) fn parse_ui_scale_pct(raw: &str, cat: &Catalog) -> Result<f32, String> {
    let pct = eval_percent(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let min_pct = f64::from(UiScale::MIN) * 100.0;
    let max_pct = f64::from(UiScale::MAX) * 100.0;
    if !pct.is_finite() || pct < min_pct || pct > max_pct {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", "75%"), ("max", "200%")],
        ));
    }
    Ok((pct / 100.0) as f32)
}

pub(super) fn parse_grid_pt(raw: &str, cat: &Catalog) -> Result<f32, String> {
    let pt = eval_length_pt(raw, LengthUnit::Pt)
        .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let min_pt = f64::from(GridConfig::MIN_SPACING_PT);
    let max_pt = f64::from(GridConfig::MAX_SPACING_PT);
    if !pt.is_finite() || pt < min_pt || pt > max_pt {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", "4 pt"), ("max", "144 pt")],
        ));
    }
    Ok(pt as f32)
}

/// Persists [`SettingsHostChanges`] into `DocumentWindowState` (pure state transition without GPUI).
pub(in super::super) fn apply_settings_changes_to_state(
    state: &mut DocumentWindowState,
    changes: &SettingsHostChanges,
) {
    state.settings.show_start_screen = changes.show_start_screen;
    state.settings.filter_fonts_by_language = changes.filter_fonts_by_language;
    state.settings.suppress_master_doc_conversion_prompt = !changes.offer_master_doc_conversion;
    state.settings.auto_save_interval = changes.auto_save_interval;
    state.settings.word_count_method = changes.word_count_method;
    state
        .session
        .set_word_count_method(changes.word_count_method);
    state.measurement_system = changes.measurement_system;
    state.settings.measurement_system = Some(changes.measurement_system);
    state.chrome.qat_slots = sanitize_qat_slots(&changes.qat_slots);
    crate::ui::toolbar_layout::sync_qat_into_toolbar_layouts(
        &state.chrome.qat_slots,
        &mut state.chrome.toolbar_layouts,
    );
    state.settings.reviewer_author = changes.reviewer_author.clone();
    state.settings.custom_shortcuts = changes.custom_shortcuts.sanitized();
    state.settings.proofing_rules = changes.proofing_rules.clone();
    state.settings.languagetool = changes.languagetool.clone();
    state.chrome.feature_visibility = changes.feature_visibility;
    state.settings.feature_visibility = changes.feature_visibility;
    state.reconcile_hidden_features();
    let author_name = changes
        .reviewer_author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| "Author".to_owned(), ToOwned::to_owned);
    if let Ok(identity) = AuthorIdentity::new(author_name, None) {
        state.session.set_author(identity);
    }
    state.sync_chrome_from_session();
    let _ = state.sync_and_persist_settings();
}

/// Synchronizes GPUI layout direction, theme, UI scale, and visual caches after Settings commit.
pub(in super::super) fn sync_workspace_after_settings_commit(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    ws.sync_layout_direction(cx);
    let pref = ws.state.session.ui_theme_preference();
    if ws.last_applied_theme != Some(pref) {
        ws.last_applied_theme = Some(pref);
        ws.last_applied_ui_scale = None;
        crate::ui::theme::apply_ui_theme_preference(pref, cx);
    }
    ws.sync_ui_scale(window, cx);
    ws.invalidate_visual_settings_caches();
    ws.restart_auto_save_task(cx);
}

/// Populates a `PopupMenu` with an interactive `10 × 8` table grid plus `"Insert Table…"`.
pub fn populate_table_grid_popup_menu(
    menu: PopupMenu,
    enabled: bool,
    cat: &Catalog,
    dispatch: SlotDispatcher,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let grid_state = Rc::new(Cell::new(TableGridPickerState::default()));
    let clicked_cell = Rc::new(Cell::new(None::<(usize, usize)>));
    let menu_weak = cx.entity().downgrade();
    let loc = cat.locale();
    let grid_render = Rc::clone(&grid_state);
    let clicked_render = Rc::clone(&clicked_cell);
    let grid_click = Rc::clone(&grid_state);
    let clicked_click = Rc::clone(&clicked_cell);
    let d_grid = dispatch.clone();
    let d_more = dispatch;
    let more_label = cat.translate("dialogs.insertTable.moreAction");

    menu.item(
        PopupMenuItem::element(move |_, cx| {
            render_table_grid_element(
                catalog(loc),
                Rc::clone(&grid_render),
                Rc::clone(&clicked_render),
                menu_weak.clone(),
                enabled,
                cx,
            )
        })
        .disabled(!enabled)
        .on_click(move |_, win, app| {
            let cell = clicked_click.take().or_else(|| grid_click.get().hovered);
            if let Some((rows, cols)) = cell
                && let Some(payload) = TableGridPickerState::insert_payload(rows, cols)
            {
                d_grid("insert.table", Some(payload), win, app);
            }
        }),
    )
    .separator()
    .item(
        PopupMenuItem::new(more_label)
            .icon(lucide_15_icon(IconName::Table))
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d_more("insert.table", Some(json!({ "dialog": true })), win, app);
            }),
    )
}

pub(super) fn render_table_grid_element(
    cat: &Catalog,
    grid_state: Rc<Cell<TableGridPickerState>>,
    clicked_cell: Rc<Cell<Option<(usize, usize)>>>,
    menu_weak: WeakEntity<PopupMenu>,
    enabled: bool,
    cx: &App,
) -> AnyElement {
    let cur = grid_state.get();
    let caption = cur.caption(cat);
    let hovered_cell = cur.hovered;

    let mut container = v_flex().gap_1p5().p_1().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().foreground)
            .child(caption),
    );
    for row in 1..=TABLE_GRID_MAX_ROWS {
        let mut row_el = h_flex().flex_row_dir(cx).gap(px(2.0));
        for col in 1..=TABLE_GRID_MAX_COLS {
            let active = hovered_cell.is_some_and(|(hr, hc)| row <= hr && col <= hc);
            let gs = Rc::clone(&grid_state);
            let mw = menu_weak.clone();
            let cc = Rc::clone(&clicked_cell);
            let bg = if active {
                cx.theme().primary.opacity(0.28)
            } else {
                cx.theme().background
            };
            let border = if active {
                cx.theme().primary
            } else {
                cx.theme().border
            };
            row_el = row_el.child(
                div()
                    .id(SharedString::from(format!("tbl-cell-{row}-{col}")))
                    .w(px(16.0))
                    .h(px(16.0))
                    .rounded(px(2.0))
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .on_hover(move |is_hovered, _, app| {
                                if *is_hovered {
                                    let mut next = gs.get();
                                    next.hover(row, col);
                                    gs.set(next);
                                    let _ = mw.update(app, |_, menu_cx| menu_cx.notify());
                                }
                            })
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                cc.set(Some((row, col)));
                            })
                    }),
            );
        }
        container = container.child(row_el);
    }
    container.into_any_element()
}
