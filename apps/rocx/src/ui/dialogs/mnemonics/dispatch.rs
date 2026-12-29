use super::*;

pub(in super::super) fn handle_dialog_ctrl_tab(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    reverse: bool,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    const FONT_TABS: &[FontDialogTab] = &[FontDialogTab::Font, FontDialogTab::AdvancedTypography];
    const PARA_TABS: &[ParagraphDialogTab] = &[
        ParagraphDialogTab::IndentsAndSpacing,
        ParagraphDialogTab::LineAndPageBreaks,
        ParagraphDialogTab::BordersAndFill,
        ParagraphDialogTab::Font,
        ParagraphDialogTab::Tabs,
        ParagraphDialogTab::Paddings,
    ];
    const IMG_TABS: &[ImageDialogTab] = &[
        ImageDialogTab::SizeAndWrap,
        ImageDialogTab::Crop,
        ImageDialogTab::Metadata,
    ];
    const MEDIA_TABS: &[MediaOleTab] = &[MediaOleTab::Ole, MediaOleTab::Media, MediaOleTab::Online];

    let changed = match dialog {
        ActiveDialog::Font => {
            ws.dialog_host.font.active_tab =
                cycle_index_slice(FONT_TABS, ws.dialog_host.font.active_tab, reverse);
            true
        }
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            ws.dialog_host.paragraph.active_tab =
                cycle_index_slice(PARA_TABS, ws.dialog_host.paragraph.active_tab, reverse);
            true
        }
        ActiveDialog::TableProperties if ws.dialog_host.table_props.has_table => {
            ws.dialog_host.table_props.active_tab = cycle_table_properties_tab(
                ws.dialog_host.table_props.active_tab,
                ws.dialog_host.table_props.wrap_around,
                reverse,
            );
            true
        }
        ActiveDialog::ImageProperties | ActiveDialog::ImageCrop | ActiveDialog::ImageResize => {
            ws.dialog_host.image.tab =
                cycle_index_slice(IMG_TABS, ws.dialog_host.image.tab, reverse);
            true
        }
        ActiveDialog::InsertMediaOle => {
            ws.dialog_host.media_ole.active_tab =
                cycle_index_slice(MEDIA_TABS, ws.dialog_host.media_ole.active_tab, reverse);
            true
        }
        ActiveDialog::FindReplace { .. } => {
            ws.dialog_host.find_replace.replace_mode = !ws.dialog_host.find_replace.replace_mode;
            true
        }
        ActiveDialog::GoTo => {
            ws.dialog_host.go_to.target_kind = cycle_index_slice(
                &GoToTargetKind::ALL,
                ws.dialog_host.go_to.target_kind,
                reverse,
            );
            ws.dialog_host.go_to.validation_error = None;
            true
        }
        ActiveDialog::Settings => {
            ws.dialog_host.settings.tab =
                cycle_index_slice(&SettingsTab::ALL, ws.dialog_host.settings.tab, reverse);
            ws.dialog_host.settings.capturing_shortcut = false;
            ws.dialog_host.settings.pending_conflict = None;
            ws.dialog_host.settings.validation_error = None;
            true
        }
        ActiveDialog::InsertShape => {
            let has_recent = !ws.state.settings.recent_shapes.is_empty();
            ws.dialog_host.insert_shape.active_section = cycle_insert_shape_section(
                ws.dialog_host.insert_shape.active_section,
                has_recent,
                reverse,
            );
            true
        }
        _ => false,
    };
    if changed {
        cx.notify();
    }
    changed
}

pub(in super::super) fn dispatch_dialog_mnemonic(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    action: DialogMnemonicAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = ws.state.session.locale();
    let cat = catalog(locale);
    match action {
        DialogMnemonicAction::OpenHelp => {
            if let Some(url) = crate::ui::help::dialog_help_url(dialog, locale) {
                cx.open_url(&url);
            }
        }
        DialogMnemonicAction::Confirm => {
            if mnemonic_confirm_blocked(dialog, &ws.dialog_host) {
                return;
            }
            confirm_and_close_dialog(ws, dialog, window, cx);
        }
        DialogMnemonicAction::Cancel => {
            if mnemonic_cancel_consumes_confirmation(dialog, &mut ws.dialog_host) {
                cx.notify();
                return;
            }
            if dialog == ActiveDialog::ColorPicker {
                super::super::color_picker::cancel_color_picker_dialog(ws, window, cx);
            } else {
                super::super::cancel_pending_prompt_state_for_dialog(ws, dialog, cx);
                close_active_modal(ws, window, cx);
            }
        }
        DialogMnemonicAction::FocusInput(key) => {
            if let Some(input) = ws.dialog_host.inputs.get(key).cloned() {
                input.update(cx, |state, input_cx| state.focus(window, input_cx));
            }
        }
        DialogMnemonicAction::FindNext
        | DialogMnemonicAction::ReplaceOne
        | DialogMnemonicAction::ReplaceAll => dispatch_find_replace_mnemonic(ws, action, cat, cx),
        DialogMnemonicAction::GoToNext => run_go_to_step(ws, true, window, cx),
        DialogMnemonicAction::GoToPrevious => run_go_to_step(ws, false, window, cx),
        DialogMnemonicAction::SpellingChange
        | DialogMnemonicAction::SpellingIgnoreOnce
        | DialogMnemonicAction::SpellingIgnoreAll
        | DialogMnemonicAction::SpellingAddToDict => {
            dispatch_spelling_mnemonic(ws, action, window, cx);
        }
        DialogMnemonicAction::SaveLossDocx | DialogMnemonicAction::SaveLossConfirm => {
            dispatch_save_loss_mnemonic(ws, dialog, action, window, cx);
        }
        DialogMnemonicAction::UnsavedSave => {
            close_active_modal(ws, window, cx);
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.resolve_unsaved_save(ws_win, ws_cx);
            });
        }
        DialogMnemonicAction::UnsavedDontSave => {
            close_active_modal(ws, window, cx);
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.resolve_unsaved_discard(ws_win, ws_cx);
            });
        }
        DialogMnemonicAction::BookmarkAdd => match ws.dialog_host.bookmark.add_command(cat) {
            Ok(cmd) => apply_and_close_dialog(ws, &[cmd], window, cx),
            Err(err) => {
                ws.dialog_host.bookmark.validation_error = Some(err);
                cx.notify();
            }
        },
        DialogMnemonicAction::BookmarkDelete => {
            if let Some(cmd) = ws.dialog_host.bookmark.delete_command() {
                if let Err(err) = apply_dialog_commands(ws, &[cmd], window, cx) {
                    ws.dialog_host.bookmark.validation_error = Some(err);
                } else {
                    ws.dialog_host.bookmark = BookmarkDialogState::from_session(&ws.state.session);
                    let next_name = ws.dialog_host.bookmark.name.clone();
                    ws.dialog_host
                        .set_input_text("bookmark.name", &next_name, window, cx);
                }
                cx.notify();
            }
        }
        DialogMnemonicAction::ManageSourcesSave => {
            match ws.dialog_host.manage_sources.upsert_command(cat) {
                Ok(cmd) => {
                    let next_tag = ws.dialog_host.manage_sources.tag.trim().to_owned();
                    run_manage_sources_action(ws, cmd, Some(next_tag), window, cx);
                }
                Err(err) => {
                    ws.dialog_host.manage_sources.validation_error = Some(err);
                    cx.notify();
                }
            }
        }
        DialogMnemonicAction::ManageSourcesNew => {
            ws.dialog_host.manage_sources.clear_form_for_new();
            sync_manage_sources_inputs(ws, window, cx);
            cx.notify();
        }
        DialogMnemonicAction::ManageSourcesDelete => {
            if let Some(cmd) = ws.dialog_host.manage_sources.delete_selected_command() {
                run_manage_sources_action(ws, cmd, None, window, cx);
            }
        }
        DialogMnemonicAction::MarkIndexMark | DialogMnemonicAction::MarkIndexMarkAll => {
            let mark_all = matches!(action, DialogMnemonicAction::MarkIndexMarkAll);
            match ws.dialog_host.mark_index_entry.to_command(mark_all, cat) {
                Ok(cmd) => apply_and_close_dialog(ws, &[cmd], window, cx),
                Err(err) => {
                    ws.dialog_host.mark_index_entry.validation_error = Some(err);
                    cx.notify();
                }
            }
        }
        DialogMnemonicAction::RedactionFindMark => {
            let cmd = ws.dialog_host.redaction.build_find_and_mark_command(cat);
            execute_redact_command(ws, cmd, None, cx);
        }
        DialogMnemonicAction::RedactionMarkSelection => {
            let cmd = ws.dialog_host.redaction.build_mark_selection_command();
            execute_redact_command(ws, cmd, None, cx);
        }
        DialogMnemonicAction::RedactionExportPdf => {
            ws.open_native_redacted_pdf_dialog(window, cx);
        }
        DialogMnemonicAction::FontToggleBold => {
            ws.dialog_host.font.bold = !ws.dialog_host.font.bold;
            cx.notify();
        }
        DialogMnemonicAction::FontToggleItalic => {
            ws.dialog_host.font.italic = !ws.dialog_host.font.italic;
            cx.notify();
        }
        DialogMnemonicAction::FontToggleUnderline => {
            ws.dialog_host.font.underline = if ws.dialog_host.font.underline == "single" {
                "none".to_owned()
            } else {
                "single".to_owned()
            };
            cx.notify();
        }
    }
}

pub(super) fn dispatch_find_replace_mnemonic(
    ws: &mut AppWorkspaceView,
    action: DialogMnemonicAction,
    cat: &Catalog,
    cx: &mut Context<AppWorkspaceView>,
) {
    match action {
        DialogMnemonicAction::FindNext => {
            record_find_replace_history(ws, false);
            match ws
                .dialog_host
                .find_replace
                .step_match(&mut ws.state.session, true, cat)
            {
                Ok(()) => sync_find_dialog_hit_in_workspace(ws, cx),
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
        }
        DialogMnemonicAction::ReplaceOne => {
            record_find_replace_history(ws, true);
            match ws
                .dialog_host
                .find_replace
                .execute_replace(&mut ws.state.session, cat)
            {
                Ok(true) => {
                    ws.invalidate_document_caches();
                    sync_find_dialog_hit_in_workspace(ws, cx);
                }
                Ok(false) => {}
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
        }
        DialogMnemonicAction::ReplaceAll => {
            record_find_replace_history(ws, true);
            match ws
                .dialog_host
                .find_replace
                .execute_replace_all(&mut ws.state.session, cat)
            {
                Ok(n) if n > 0 => ws.invalidate_document_caches(),
                Ok(_) => {}
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
        }
        _ => {}
    }
    cx.notify();
}

pub(super) fn dispatch_spelling_mnemonic(
    ws: &mut AppWorkspaceView,
    action: DialogMnemonicAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = ws.state.session.locale();
    let cat = catalog(locale);
    match action {
        DialogMnemonicAction::SpellingChange => {
            if let Err(err) = ws
                .dialog_host
                .spelling
                .change_current(&mut ws.state.session)
            {
                ws.dialog_host.spelling.error_message = Some(err);
            } else {
                sync_spelling_replacement_input(ws, window, cx);
            }
        }
        DialogMnemonicAction::SpellingIgnoreOnce => {
            ws.dialog_host.spelling.ignore_once();
            let next = ws.dialog_host.spelling.replacement_text.clone();
            ws.dialog_host
                .set_input_text("proof.replacement", &next, window, cx);
        }
        DialogMnemonicAction::SpellingIgnoreAll => {
            if let Err(err) = ws
                .dialog_host
                .spelling
                .ignore_current(&mut ws.state.session)
            {
                ws.dialog_host.spelling.error_message = Some(err);
            } else {
                sync_spelling_replacement_input(ws, window, cx);
            }
        }
        DialogMnemonicAction::SpellingAddToDict => {
            let profile = ws.state.profile.clone();
            if let Err(err) = ws.dialog_host.spelling.add_current_to_dictionary(
                &profile,
                &mut ws.state.session,
                cat,
            ) {
                ws.dialog_host.spelling.error_message = Some(err);
            } else {
                sync_spelling_replacement_input(ws, window, cx);
            }
        }
        _ => {}
    }
    cx.notify();
}

pub(in super::super) fn save_loss_docx_mnemonic_allowed(
    state: &crate::state::DocumentWindowState,
    dialog: ActiveDialog,
) -> bool {
    match dialog {
        ActiveDialog::MarkdownSaveLossPrompt => state
            .pending_markdown_save
            .as_ref()
            .is_some_and(|p| !matches!(p.mode, crate::state::MarkdownSaveMode::Export { .. })),
        ActiveDialog::OdtSaveLossPrompt => state
            .pending_odt_save
            .as_ref()
            .is_some_and(|p| !matches!(p.mode, crate::state::OdtSaveMode::Export { .. })),
        ActiveDialog::ExportLossPrompt => state
            .pending_export_loss
            .as_ref()
            .is_some_and(|p| p.mode != crate::state::ExportLossMode::Export),
        _ => false,
    }
}

pub(in super::super) fn mnemonic_confirm_blocked(
    dialog: ActiveDialog,
    host: &super::super::DialogHost,
) -> bool {
    dialog == ActiveDialog::BatchExport && host.batch_export.overwrite.is_some()
}

pub(in super::super) fn mnemonic_cancel_consumes_confirmation(
    dialog: ActiveDialog,
    host: &mut super::super::DialogHost,
) -> bool {
    dialog == ActiveDialog::PrivacyInspector && host.privacy.review_confirmation.take().is_some()
}

pub(super) fn dispatch_save_loss_mnemonic(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    action: DialogMnemonicAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if matches!(action, DialogMnemonicAction::SaveLossDocx)
        && !save_loss_docx_mnemonic_allowed(&ws.state, dialog)
    {
        return;
    }
    close_active_modal(ws, window, cx);
    run_on_workspace_window(ws, cx, move |view, ws_win, ws_cx| match (dialog, action) {
        (ActiveDialog::MarkdownSaveLossPrompt, DialogMnemonicAction::SaveLossDocx) => {
            view.redirect_pending_markdown_save_to_docx(ws_win, ws_cx);
        }
        (ActiveDialog::MarkdownSaveLossPrompt, DialogMnemonicAction::SaveLossConfirm) => {
            view.confirm_pending_markdown_save(ws_win, ws_cx);
        }
        (ActiveDialog::OdtSaveLossPrompt, DialogMnemonicAction::SaveLossDocx) => {
            view.redirect_pending_odt_save_to_docx(ws_win, ws_cx);
        }
        (ActiveDialog::OdtSaveLossPrompt, DialogMnemonicAction::SaveLossConfirm) => {
            view.confirm_pending_odt_save(ws_win, ws_cx);
        }
        (ActiveDialog::ExportLossPrompt, DialogMnemonicAction::SaveLossDocx) => {
            view.redirect_pending_export_loss_to_docx(ws_win, ws_cx);
        }
        (ActiveDialog::ExportLossPrompt, DialogMnemonicAction::SaveLossConfirm) => {
            view.confirm_pending_export_loss(ws_win, ws_cx);
        }
        _ => {}
    });
}

/// Checks whether a dialog key set across a slice of `(dialog, replace_mode)` has unique uppercase letters.
#[must_use]
pub fn collect_duplicate_mnemonics_in_locale(
    dialog: ActiveDialog,
    replace_mode: bool,
    cat: &Catalog,
) -> Vec<char> {
    let mut seen = BTreeSet::new();
    let mut dupes = Vec::new();
    for entry in mnemonic_entries_for_dialog(dialog, replace_mode) {
        let _translated = cat.translate(entry.label_key);
        let key = entry.key.to_ascii_uppercase();
        if !seen.insert(key) {
            dupes.push(key);
        }
    }
    dupes
}
