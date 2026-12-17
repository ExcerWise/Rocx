use super::{
    ActiveDialog, AppWorkspaceView, Context, MeasurementSystem, Window, catalog, compliance_dialog,
    ensure_dialog_input, format_length, formatting_dialogs, languages_overview_dialog,
    proofing_templates, style_dialogs, sync_input_pair,
};

pub(super) fn sync_manage_sources_inputs_pair(
    ws: &mut AppWorkspaceView,
    st: &formatting_dialogs::ManageSourcesDialogState,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    sync_input_pair(ws, "bib.search", &st.search_query, "", window, cx);
    sync_input_pair(ws, "bib.tag", &st.tag, "Knuth97", window, cx);
    sync_input_pair(ws, "bib.title", &st.title, "", window, cx);
    sync_input_pair(ws, "bib.first", &st.author_first, "", window, cx);
    sync_input_pair(ws, "bib.middle", &st.author_middle, "", window, cx);
    sync_input_pair(ws, "bib.last", &st.author_last, "", window, cx);
    sync_input_pair(ws, "bib.corporate", &st.corporate_author, "", window, cx);
    sync_input_pair(ws, "bib.year", &st.year, "2024", window, cx);
    sync_input_pair(ws, "bib.publisher", &st.publisher, "", window, cx);
    sync_input_pair(ws, "bib.city", &st.city, "", window, cx);
    sync_input_pair(ws, "bib.journal", &st.journal_name, "", window, cx);
    sync_input_pair(ws, "bib.volume", &st.volume, "", window, cx);
    sync_input_pair(ws, "bib.issue", &st.issue, "", window, cx);
    sync_input_pair(ws, "bib.pages", &st.pages, "", window, cx);
    sync_input_pair(ws, "bib.url", &st.url, "https://", window, cx);
    sync_input_pair(ws, "bib.doi", &st.doi, "", window, cx);
    sync_input_pair(ws, "bib.access_date", &st.access_date, "", window, cx);
}

pub(super) fn prepare_image_inputs(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    sys: MeasurementSystem,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let mut st =
        formatting_dialogs::ImageDialogState::from_session_with_system(&ws.state.session, sys);
    if dialog == ActiveDialog::ShapeResize {
        st.is_shape = true;
    }
    st.tab = if st.is_shape {
        formatting_dialogs::ImageDialogTab::SizeAndWrap
    } else {
        match dialog {
            ActiveDialog::ImageCrop => formatting_dialogs::ImageDialogTab::Crop,
            ActiveDialog::ImageProperties => formatting_dialogs::ImageDialogTab::Metadata,
            _ => formatting_dialogs::ImageDialogTab::SizeAndWrap,
        }
    };
    let dim_ph = format_length(144.0, st.unit.to_length_unit());
    ws.dialog_host.syncing_image_dimensions = true;
    sync_input_pair(ws, "image.width", &st.width_pt_text, &dim_ph, window, cx);
    sync_input_pair(ws, "image.height", &st.height_pt_text, &dim_ph, window, cx);
    ws.dialog_host.syncing_image_dimensions = false;
    sync_input_pair(ws, "image.rot", &st.rotation_deg_text, "0°", window, cx);
    sync_input_pair(ws, "image.crop_l", &st.crop_left_pct_text, "0%", window, cx);
    sync_input_pair(ws, "image.crop_t", &st.crop_top_pct_text, "0%", window, cx);
    sync_input_pair(
        ws,
        "image.crop_r",
        &st.crop_right_pct_text,
        "0%",
        window,
        cx,
    );
    sync_input_pair(
        ws,
        "image.crop_b",
        &st.crop_bottom_pct_text,
        "0%",
        window,
        cx,
    );
    sync_input_pair(ws, "image.alt", &st.alt_text, "", window, cx);
    sync_input_pair(ws, "image.title", &st.title, "", window, cx);
    sync_input_pair(ws, "image.link", &st.hyperlink, "", window, cx);
    let focus_key = match st.tab {
        formatting_dialogs::ImageDialogTab::Crop => "image.crop_l",
        formatting_dialogs::ImageDialogTab::Metadata => "image.alt",
        formatting_dialogs::ImageDialogTab::SizeAndWrap => "image.width",
    };
    ws.dialog_host.image = st;
    Some(focus_key)
}

pub(super) fn prepare_style_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    match dialog {
        ActiveDialog::NewStyle => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::NewStyle);
            let st = if preserve {
                ws.dialog_host.new_style.clone()
            } else {
                style_dialogs::NewStyleDialogState::from_session(&ws.state.session)
            };
            sync_input_pair(ws, "style.new_name", &st.name, "", window, cx);
            sync_input_pair(ws, "style.new_id", &st.style_id, "", window, cx);
            sync_input_pair(ws, "style.new_size", &st.font_size_pt, "11 pt", window, cx);
            sync_input_pair(
                ws,
                "style.new_before",
                &st.space_before_pt,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.new_after",
                &st.space_after_pt,
                "8 pt",
                window,
                cx,
            );
            let ph = catalog(ws.state.session.locale()).translate("stylesDialog.searchPlaceholder");
            sync_input_pair(
                ws,
                "style.new_parent_search",
                &st.parent_search_query,
                &ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.new_next_search",
                &st.next_style_search_query,
                &ph,
                window,
                cx,
            );
            ws.dialog_host.new_style = st;
            Some("style.new_name")
        }
        ActiveDialog::ModifyStyle => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::ModifyStyle);
            let target = ws
                .pending_dialog_style_id
                .take()
                .or_else(|| ws.dialog_host.manage_styles.selected_style_id.clone());
            let st = if preserve {
                ws.dialog_host.modify_style.clone()
            } else {
                style_dialogs::ModifyStyleDialogState::from_session(
                    &ws.state.session,
                    target.as_deref(),
                )
            };
            let ph = catalog(ws.state.session.locale()).translate("stylesDialog.searchPlaceholder");
            sync_input_pair(
                ws,
                "style.mod_search",
                &st.style_search_query,
                &ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.mod_base_search",
                &st.based_on_search_query,
                &ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.mod_next_search",
                &st.next_style_search_query,
                &ph,
                window,
                cx,
            );
            ws.dialog_host.modify_style = st;
            for key in [
                "style.mod_name",
                "style.mod_size",
                "style.mod_before",
                "style.mod_after",
            ] {
                let _ = ensure_dialog_input(ws, key, "", window, cx);
            }
            ws.dialog_host.sync_modify_style_inputs(window, cx);
            Some("style.mod_name")
        }
        ActiveDialog::ManageStyles => {
            let st = style_dialogs::ManageStylesDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "style.rename", &st.rename_text, "", window, cx);
            ws.dialog_host.manage_styles = st;
            ws.dialog_host.templates = proofing_templates::TemplatesDialogState::from_session(
                &ws.state.session,
                &ws.state.profile,
            );
            Some("style.rename")
        }
        ActiveDialog::TableStyle => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::TableStyle);
            let target = ws.pending_dialog_style_id.take();
            let st = if preserve {
                ws.dialog_host.table_style.clone()
            } else {
                style_dialogs::TableStyleDialogState::from_session(
                    &ws.state.session,
                    target.as_deref(),
                )
            };
            ws.dialog_host.table_style = st;
            for (key, ph) in [
                ("tstyle.fill", "clear"),
                ("tstyle.tbl_fill", "clear"),
                ("tstyle.border_color", "000000"),
                ("tstyle.text_color", "auto"),
                ("tstyle.row_band", "1"),
                ("tstyle.col_band", "1"),
                ("tstyle.new_name", ""),
            ] {
                let _ = ensure_dialog_input(ws, key, ph, window, cx);
            }
            ws.dialog_host.sync_table_style_inputs(window, cx);
            Some("tstyle.fill")
        }
        _ => None,
    }
}

pub(super) fn prepare_proofing_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    match dialog {
        ActiveDialog::Spelling => {
            let st = proofing_templates::SpellingDialogState::from_session(&mut ws.state.session);
            sync_input_pair(
                ws,
                "proof.replacement",
                &st.replacement_text,
                "",
                window,
                cx,
            );
            ws.dialog_host.spelling = st;
            Some("proof.replacement")
        }
        ActiveDialog::Compliance => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::Compliance);
            if preserve {
                ws.dialog_host
                    .compliance
                    .refresh_from_session(&mut ws.state.session);
            } else {
                ws.dialog_host.compliance =
                    compliance_dialog::ComplianceDialogState::from_session(&mut ws.state.session);
            }
            None
        }
        ActiveDialog::ComplianceCorrect => {
            let _ = ws.dialog_host.pending_preserve_dialog.take();
            let rep = ws.dialog_host.compliance_correct.replacement_text.clone();
            sync_input_pair(ws, "compliance.replacement", &rep, "", window, cx);
            Some("compliance.replacement")
        }
        ActiveDialog::LanguagesOverview => {
            let _ = ws.dialog_host.pending_preserve_dialog.take();
            ws.dialog_host.languages_overview =
                languages_overview_dialog::LanguagesOverviewDialogState::from_session(
                    &mut ws.state.session,
                );
            None
        }
        ActiveDialog::Thesaurus => {
            let cat = catalog(ws.state.session.locale());
            let st = proofing_templates::ThesaurusDialogState::from_session(&mut ws.state.session);
            sync_input_pair(
                ws,
                "thesaurus.query",
                &st.query_text,
                &cat.translate("dialogs.thesaurus.wordLabel"),
                window,
                cx,
            );
            ws.dialog_host.thesaurus = st;
            Some("thesaurus.query")
        }
        ActiveDialog::Hyphenation => {
            let st = proofing_templates::HyphenationDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "hyph.zone", &st.zone_pt_text, "18 pt", window, cx);
            sync_input_pair(
                ws,
                "hyph.consecutive",
                &st.consecutive_limit_text,
                "0",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.min_word",
                &st.min_word_length_text,
                "5",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.min_leading",
                &st.min_leading_chars_text,
                "2",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.min_trailing",
                &st.min_trailing_chars_text,
                "3",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.ws_min",
                &st.word_spacing_min_text,
                "80%",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.ws_desired",
                &st.word_spacing_desired_text,
                "100%",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.ws_max",
                &st.word_spacing_max_text,
                "133%",
                window,
                cx,
            );
            ws.dialog_host.hyphenation = st;
            Some("hyph.zone")
        }
        ActiveDialog::Language => {
            let st = proofing_templates::LanguageDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "lang.primary", &st.lang, "en-US", window, cx);
            sync_input_pair(ws, "lang.east_asia", &st.east_asia, "ja-JP", window, cx);
            sync_input_pair(ws, "lang.bidi", &st.bidi, "ar-SA", window, cx);
            ws.dialog_host.language = st;
            Some("lang.primary")
        }
        _ => None,
    }
}

pub(super) fn apply_smartart_label_edit(
    view: &mut AppWorkspaceView,
    val: String,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.syncing_smartart_label {
        return;
    }
    view.dialog_host.smart_art.validation_error = None;
    if view.dialog_host.smart_art.set_selected_label(&val) {
        view.refresh_smartart_dialog_preview();
        cx.notify();
    }
}

pub(super) fn apply_equation_text_edit(
    view: &mut AppWorkspaceView,
    val: String,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.syncing_equation_text || view.dialog_host.equation.source_text == val {
        return;
    }
    view.dialog_host.equation.source_text = val;
    view.dialog_host.equation.validation_error = None;
    view.refresh_equation_dialog_preview();
    cx.notify();
}

pub(super) fn apply_barcode_text_edit(
    view: &mut AppWorkspaceView,
    key: &str,
    val: String,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.syncing_barcode_fields {
        return;
    }
    let bc = &mut view.dialog_host.barcode;
    let changed = match key {
        "barcode.payload" if bc.payload != val => {
            bc.payload = val;
            true
        }
        "barcode.fg_hex" if bc.fg_hex_text != val => {
            bc.fg_hex_text = val;
            true
        }
        "barcode.bg_hex" if bc.bg_hex_text != val => {
            bc.bg_hex_text = val;
            true
        }
        "barcode.width" if bc.width_pt_text != val => {
            bc.width_pt_text = val;
            true
        }
        "barcode.height" if bc.height_pt_text != val => {
            bc.height_pt_text = val;
            true
        }
        _ => false,
    };
    if changed {
        bc.validation_error = None;
        view.refresh_barcode_dialog_preview();
        cx.notify();
    }
}
