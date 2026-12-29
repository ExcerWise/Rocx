use super::*;

pub(in super::super) fn notify_workspace_document_mutated(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    ws.invalidate_document_caches();
    if let Some(ws_handle) = ws.dialog_host.workspace_window_handle
        && ws_handle != window.window_handle()
    {
        run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
            view.canvas_view.update(ws_cx, |cv, cv_cx| {
                cv.notify_ime_and_selection(ws_win, cv_cx)
            });
        });
    } else {
        ws.canvas_view
            .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
    }
}

pub(in super::super) fn apply_and_close_dialog(
    ws: &mut AppWorkspaceView,
    cmds: &[CommandRequest],
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match apply_dialog_commands(ws, cmds, window, cx) {
        Ok(()) => close_active_modal(ws, window, cx),
        Err(err) => {
            set_active_dialog_error(ws, err);
            cx.notify();
        }
    }
}

pub(crate) fn confirm_dialog_commands(
    host: &DialogHost,
    session: &EditorSession,
    dialog: ActiveDialog,
    cat: &Catalog,
) -> Option<Result<Vec<CommandRequest>, String>> {
    match dialog {
        ActiveDialog::Font => Some(host.font.validate_and_commands(cat)),
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            Some(host.paragraph.validate_and_commands(cat))
        }
        ActiveDialog::BordersAndShading => Some(host.borders.validate_and_commands(cat)),
        ActiveDialog::PageBorders => Some(host.page_borders.validate_and_commands(cat)),
        ActiveDialog::PageSetup => Some(host.page_setup.validate_and_commands(cat)),
        ActiveDialog::TableProperties => {
            if host.table_props.has_table {
                Some(host.table_props.validate_and_commands(cat))
            } else {
                Some(host.insert_table.to_commands(cat))
            }
        }
        ActiveDialog::InsertTable => Some(host.insert_table.to_commands(cat)),
        ActiveDialog::Settings => Some(
            host.settings
                .build_commands_and_changes(cat)
                .map(|(cmds, _)| cmds),
        ),
        ActiveDialog::InsertSymbol => Some(host.insert_symbol.to_command(cat).map(|c| vec![c])),
        ActiveDialog::GoTo => Some(host.go_to.build_value_command(cat).map(|c| vec![c])),
        ActiveDialog::DocumentProperties => {
            Some(host.document_properties.to_command(cat).map(|c| vec![c]))
        }
        ActiveDialog::SplitCell => Some(host.split_cell.to_command(cat).map(|c| vec![c])),
        ActiveDialog::TableFormula => Some(host.table_formula.to_command(cat).map(|c| vec![c])),
        ActiveDialog::TableSort => Some(host.table_sort.to_command(cat).map(|c| vec![c])),
        ActiveDialog::ConvertTextTable { .. } => {
            Some(host.convert_text_table.to_command(cat).map(|c| vec![c]))
        }
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => Some(host.image.validate_and_commands(cat)),
        ActiveDialog::CompressImage => Some(host.compress_image.validate_and_commands(cat)),
        ActiveDialog::InsertShape => Some(host.insert_shape.to_command(cat).map(|c| vec![c])),
        ActiveDialog::ShapeProperties => Some(host.shape_properties.validate_and_commands(cat)),
        ActiveDialog::SmartArt => Some(host.smart_art.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertBarcode => Some(host.barcode.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertMediaOle => Some(host.media_ole.to_commands(cat)),
        ActiveDialog::ContentControl => Some(host.content_control.to_commands(cat)),
        ActiveDialog::Hyperlink => Some(host.hyperlink.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Bookmark => Some(host.bookmark.add_command(cat).map(|c| vec![c])),
        ActiveDialog::Equation => Some(host.equation.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Watermark => Some(host.watermark.to_command(cat).map(|c| vec![c])),
        ActiveDialog::DropCap => Some(host.drop_cap.to_command(cat).map(|c| vec![c])),
        ActiveDialog::LineNumbers => Some(host.line_numbers.validate_and_commands(cat)),
        ActiveDialog::MultilevelList => Some(host.multilevel_list.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Caption => Some(host.caption.to_command(cat).map(|c| vec![c])),
        ActiveDialog::TableOfFigures => Some(host.table_of_figures.to_command().map(|c| vec![c])),
        ActiveDialog::CrossReference => Some(host.cross_reference.to_command(cat).map(|c| vec![c])),
        ActiveDialog::MarkIndexEntry => Some(
            host.mark_index_entry
                .to_command(false, cat)
                .map(|c| vec![c]),
        ),
        ActiveDialog::MarkTocEntry => Some(host.mark_toc_entry.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertIndex => Some(host.insert_index.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertCitation => Some(host.insert_citation.to_command(cat).map(|c| vec![c])),
        ActiveDialog::PasteSpecial => Some(host.paste_special.to_command().map(|c| vec![c])),
        ActiveDialog::NewStyle => Some(host.new_style.to_command(cat).map(|c| vec![c])),
        ActiveDialog::ModifyStyle => {
            Some(host.modify_style.to_command(session, cat).map(|c| vec![c]))
        }
        ActiveDialog::TableStyle => Some(host.table_style.to_commands(cat)),
        ActiveDialog::Thesaurus => Some(host.thesaurus.to_replace_command(cat).map(|c| vec![c])),
        ActiveDialog::Hyphenation => Some(host.hyphenation.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Language => Some(host.language.to_command(cat).map(|c| vec![c])),
        ActiveDialog::SaveNamedVersion => {
            Some(host.save_named_version.build_command(cat).map(|c| vec![c]))
        }
        ActiveDialog::ProtectDocument => Some(host.protect_document.to_command().map(|c| vec![c])),
        _ => None,
    }
}

pub(super) fn confirm_non_form_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cat = catalog(ws.state.session.locale());
    match dialog {
        ActiveDialog::FindReplace { .. } => {
            find_replace::record_find_replace_history(ws, false);
            match ws
                .dialog_host
                .find_replace
                .step_match(&mut ws.state.session, true, cat)
            {
                Ok(()) => find_replace::sync_find_dialog_hit_in_workspace(ws, cx),
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
            cx.notify();
            false
        }
        ActiveDialog::ManageStyles => {
            if ws.dialog_host.manage_styles.has_pending_rename() {
                let cmd_res = ws.dialog_host.manage_styles.rename_selected_command(cat);
                style_dialogs::run_manage_styles_action(ws, window, cx, cmd_res);
            }
            false
        }
        ActiveDialog::Spelling => {
            if ws.dialog_host.spelling.current_span().is_none() {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                return true;
            }
            match ws
                .dialog_host
                .spelling
                .change_current(&mut ws.state.session)
            {
                Ok(()) => {
                    let next = ws.dialog_host.spelling.replacement_text.clone();
                    ws.dialog_host
                        .set_input_text("proof.replacement", &next, window, cx);
                    ws.invalidate_document_caches();
                }
                Err(err) => ws.dialog_host.spelling.error_message = Some(err),
            }
            cx.notify();
            false
        }
        ActiveDialog::Compliance => {
            if ws.dialog_host.compliance.active_tab
                == compliance_dialog::ComplianceDialogTab::Settings
            {
                match ws
                    .dialog_host
                    .compliance
                    .apply_settings(&mut ws.state.session)
                {
                    Ok(()) => {
                        ws.state.sync_chrome_from_session();
                        let _ = ws.state.settings.save(&ws.state.profile.settings_path());
                        ws.invalidate_document_caches();
                        ws.state.chrome.active_dialog = ActiveDialog::None;
                        ws.dialog_host.mounted_dialog = ActiveDialog::None;
                        cx.notify();
                        true
                    }
                    Err(err) => {
                        ws.dialog_host.compliance.error_message = Some(err);
                        cx.notify();
                        false
                    }
                }
            } else {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                true
            }
        }
        ActiveDialog::LanguagesOverview => {
            if ws.state.pending_language_save.is_some() {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                    view.resume_save_after_languages_overview(ws_win, ws_cx);
                });
                true
            } else {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                true
            }
        }
        ActiveDialog::ComplianceCorrect => {
            match ws
                .dialog_host
                .compliance_correct
                .apply_fix(&mut ws.state.session)
            {
                Ok(()) => {
                    ws.invalidate_document_caches();
                    if ws.dialog_host.compliance_correct.return_to_overview {
                        compliance_dialog::finish_compliance_correct_dialog(ws, window, cx);
                        false
                    } else {
                        ws.state.chrome.active_dialog = ActiveDialog::None;
                        ws.dialog_host.mounted_dialog = ActiveDialog::None;
                        cx.notify();
                        true
                    }
                }
                Err(err) => {
                    ws.dialog_host.compliance_correct.error_message = Some(err);
                    cx.notify();
                    false
                }
            }
        }
        ActiveDialog::Print => {
            if !ws.dialog_host.print.is_printing {
                ws.trigger_async_print_submit(cx);
            }
            false
        }
        ActiveDialog::CompareDocuments => {
            if compare_dialog::execute_compare_dialog(ws, cat, cx) {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                false
            }
        }
        ActiveDialog::MergeDocuments => {
            if compare_dialog::execute_merge_dialog(ws, cat, window, cx) {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                false
            }
        }
        ActiveDialog::BatchExport => {
            if shell_dialogs::execute_batch_export_dialog(ws, cat) {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                cx.notify();
                false
            }
        }
        ActiveDialog::ConvertToMasterDocument => {
            ws.start_convert_to_master_execution(window, cx);
            false
        }
        ActiveDialog::MasterApplyTemplate => {
            master_template_dialog::execute_master_apply_template_dialog(ws, cat, window, cx)
        }
        ActiveDialog::ConvertToMasterPrompt => false,
        ActiveDialog::MultiOpenPrompt => {
            if ws.dialog_host.multi_open_prompt.can_create_master() {
                ws.confirm_multi_open_create_master(window, cx);
            }
            false
        }
        ActiveDialog::PrivacyInspector => {
            privacy_dialogs::execute_privacy_strip_dialog(ws, cat, window, cx);
            false
        }
        ActiveDialog::ExportRedactedPdf => {
            if privacy_dialogs::execute_export_redacted_pdf_dialog(ws, cx).is_ok() {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                false
            }
        }
        ActiveDialog::MailMerge
        | ActiveDialog::ZoteroCitation
        | ActiveDialog::ZoteroPrefs
        | ActiveDialog::ZoteroUnlinkConfirm => false,
        ActiveDialog::RecoveryPrompt => ws.state.chrome.pending_recovery_drafts.is_empty(),
        ActiveDialog::MarkdownSaveLossPrompt => {
            let allow_docx =
                ws.state.pending_markdown_save.as_ref().is_some_and(|p| {
                    !matches!(p.mode, crate::state::MarkdownSaveMode::Export { .. })
                });
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, move |view, ws_win, ws_cx| {
                if allow_docx {
                    view.redirect_pending_markdown_save_to_docx(ws_win, ws_cx);
                } else {
                    view.cancel_pending_markdown_save(ws_win, ws_cx);
                }
            });
            true
        }
        ActiveDialog::OdtSaveLossPrompt => {
            let allow_docx = ws
                .state
                .pending_odt_save
                .as_ref()
                .is_some_and(|p| !matches!(p.mode, crate::state::OdtSaveMode::Export { .. }));
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, move |view, ws_win, ws_cx| {
                if allow_docx {
                    view.redirect_pending_odt_save_to_docx(ws_win, ws_cx);
                } else {
                    view.cancel_pending_odt_save(ws_win, ws_cx);
                }
            });
            true
        }
        ActiveDialog::ExportLossPrompt => {
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.redirect_pending_export_loss_to_docx(ws_win, ws_cx);
            });
            true
        }
        ActiveDialog::ColorPicker => color_picker::confirm_color_picker_dialog(ws, window, cx),
        ActiveDialog::UnsavedChangesPrompt => {
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.resolve_unsaved_save(ws_win, ws_cx);
            });
            true
        }
        ActiveDialog::OnboardingWizard => {
            if ws.dialog_host.onboarding.is_last_step() {
                let committed = ws.dialog_host.onboarding.finalize_apply();
                onboarding_dialog::commit_onboarding_visibility(ws, committed);
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                ws.dialog_host.onboarding.next_step();
                cx.notify();
                false
            }
        }
        ActiveDialog::EditionAction => {
            ws.execute_active_edition_action(window, cx);
            false
        }
        ActiveDialog::LibraryBatchRename => {
            ws.apply_library_batch_rename(window, cx);
            false
        }
        ActiveDialog::RenameWorkspace => ws.confirm_rename_workspace_dialog(window, cx),
        ActiveDialog::UpdateCheck => false,
        _ => {
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            true
        }
    }
}

pub(super) fn confirm_active_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    if dialog == ActiveDialog::Language {
        return proofing_templates::confirm_language_dialog(ws, window, cx);
    }
    if dialog == ActiveDialog::NewStyle
        && style_format_editors::confirm_style_sub_editor(
            ws,
            style_format_editors::StyleEditorHostKind::New,
            window,
            cx,
        )
    {
        return false;
    }
    if dialog == ActiveDialog::ModifyStyle
        && style_format_editors::confirm_style_sub_editor(
            ws,
            style_format_editors::StyleEditorHostKind::Modify,
            window,
            cx,
        )
    {
        return false;
    }
    let cat = catalog(ws.state.session.locale());
    let Some(cmd_result) = confirm_dialog_commands(&ws.dialog_host, &ws.state.session, dialog, cat)
    else {
        return confirm_non_form_dialog(ws, dialog, window, cx);
    };
    let outcome = cmd_result.and_then(|cmds| {
        let res = apply_dialog_commands(ws, &cmds, window, cx);
        if res.is_ok() && dialog == ActiveDialog::SaveNamedVersion {
            ws.bump_version_history_epoch();
        }
        res
    });
    match outcome {
        Ok(()) => {
            handle_dialog_commit_side_effects(ws, dialog, window, cx);
            clear_dialog_validation_error(&mut ws.dialog_host, dialog);
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            cx.notify();
            true
        }
        Err(err) => {
            set_active_dialog_error(ws, err);
            cx.notify();
            false
        }
    }
}

/// Confirms `dialog`, closes the active GPUI modal overlay on success, and restores canvas focus.
pub(in super::super) fn confirm_and_close_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    if confirm_active_dialog(ws, dialog, window, cx) {
        close_active_modal(ws, window, cx);
        true
    } else {
        false
    }
}

pub(super) fn apply_confirmed_dialog_state_core(
    state: &mut crate::state::DocumentWindowState,
    host: &mut DialogHost,
    dialog: ActiveDialog,
) {
    match dialog {
        ActiveDialog::Settings => {
            let changes = host.settings.host_changes();
            shell_dialogs::apply_settings_changes_to_state(state, &changes);
        }
        ActiveDialog::InsertSymbol => {
            let glyph = host.insert_symbol.selected_glyph.clone();
            if state.settings.record_recent_symbol(&glyph) {
                let _ = state.sync_and_persist_settings();
            }
        }
        ActiveDialog::InsertShape => {
            let template_id = host.insert_shape.template_id.clone();
            if state.settings.record_recent_shape(&template_id) {
                let _ = state.sync_and_persist_settings();
            }
        }
        ActiveDialog::PasteSpecial => {
            let chosen_mode = host.paste_special.mode.to_default_paste_mode();
            state.settings.last_paste_special_mode = Some(chosen_mode);
            if host.paste_special.use_as_default {
                state.settings.default_paste_mode = chosen_mode;
                state.settings.has_custom_default_paste_mode = true;
            } else {
                state.settings.has_custom_default_paste_mode = false;
            }
            let _ = state.sync_and_persist_settings();
        }
        _ => {}
    }
    clear_dialog_validation_error(host, dialog);
    state.chrome.active_dialog = ActiveDialog::None;
    host.mounted_dialog = ActiveDialog::None;
}

pub(super) fn handle_dialog_commit_side_effects(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    apply_confirmed_dialog_state_core(&mut ws.state, &mut ws.dialog_host, dialog);
    match dialog {
        ActiveDialog::Settings => {
            shell_dialogs::sync_workspace_after_settings_commit(ws, window, cx);
        }
        ActiveDialog::GoTo => {
            ws.scroll_to_caret_after_navigation();
        }
        _ => {}
    }
}

pub(super) fn set_dialog_error_on_host(
    h: &mut DialogHost,
    dialog: ActiveDialog,
    err: String,
) -> Option<String> {
    match dialog {
        ActiveDialog::Font => h.font.validation_error = Some(err),
        ActiveDialog::Paragraph | ActiveDialog::Tabs => h.paragraph.validation_error = Some(err),
        ActiveDialog::BordersAndShading => h.borders.validation_error = Some(err),
        ActiveDialog::PageBorders => h.page_borders.validation_error = Some(err),
        ActiveDialog::PageSetup => h.page_setup.validation_error = Some(err),
        ActiveDialog::TableProperties => h.table_props.validation_error = Some(err),
        ActiveDialog::SplitCell => h.split_cell.validation_error = Some(err),
        ActiveDialog::TableFormula => h.table_formula.validation_error = Some(err),
        ActiveDialog::TableSort => h.table_sort.validation_error = Some(err),
        ActiveDialog::ConvertTextTable { .. } => h.convert_text_table.validation_error = Some(err),
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => {
            h.image.validation_error = Some(err);
        }
        ActiveDialog::CompressImage => h.compress_image.validation_error = Some(err),
        ActiveDialog::InsertShape => h.insert_shape.validation_error = Some(err),
        ActiveDialog::ShapeProperties => h.shape_properties.validation_error = Some(err),
        ActiveDialog::SmartArt => h.smart_art.validation_error = Some(err),
        ActiveDialog::InsertBarcode => h.barcode.validation_error = Some(err),
        ActiveDialog::InsertMediaOle => h.media_ole.validation_error = Some(err),
        ActiveDialog::ContentControl => h.content_control.validation_error = Some(err),
        ActiveDialog::Hyperlink => h.hyperlink.validation_error = Some(err),
        ActiveDialog::Bookmark => h.bookmark.validation_error = Some(err),
        ActiveDialog::Equation => h.equation.validation_error = Some(err),
        ActiveDialog::Watermark => h.watermark.validation_error = Some(err),
        ActiveDialog::DropCap => h.drop_cap.validation_error = Some(err),
        ActiveDialog::LineNumbers => h.line_numbers.validation_error = Some(err),
        ActiveDialog::MultilevelList => h.multilevel_list.validation_error = Some(err),
        ActiveDialog::Caption => h.caption.validation_error = Some(err),
        ActiveDialog::TableOfFigures => h.table_of_figures.validation_error = Some(err),
        ActiveDialog::CrossReference => h.cross_reference.validation_error = Some(err),
        ActiveDialog::MarkIndexEntry => h.mark_index_entry.validation_error = Some(err),
        ActiveDialog::MarkTocEntry => h.mark_toc_entry.validation_error = Some(err),
        ActiveDialog::InsertIndex => h.insert_index.validation_error = Some(err),
        ActiveDialog::ManageSources => h.manage_sources.validation_error = Some(err),
        ActiveDialog::InsertCitation => h.insert_citation.validation_error = Some(err),
        ActiveDialog::PasteSpecial => h.paste_special.validation_error = Some(err),
        ActiveDialog::FindReplace { .. } => h.find_replace.error_message = Some(err),
        ActiveDialog::NewStyle => h.new_style.validation_error = Some(err),
        ActiveDialog::ModifyStyle => h.modify_style.validation_error = Some(err),
        ActiveDialog::ManageStyles => h.manage_styles.validation_error = Some(err),
        ActiveDialog::TableStyle => h.table_style.validation_error = Some(err),
        ActiveDialog::Spelling => h.spelling.error_message = Some(err),
        ActiveDialog::Compliance => h.compliance.error_message = Some(err),
        ActiveDialog::ComplianceCorrect => h.compliance_correct.error_message = Some(err),
        ActiveDialog::LanguagesOverview => h.languages_overview.error_message = Some(err),
        ActiveDialog::Thesaurus => h.thesaurus.validation_error = Some(err),
        ActiveDialog::Hyphenation => h.hyphenation.validation_error = Some(err),
        ActiveDialog::Language => h.language.validation_error = Some(err),
        ActiveDialog::Print => h.print.validation_error = Some(err),
        ActiveDialog::CompareDocuments => {
            h.compare.validation_error = Some(err);
            h.compare.status_message = None;
        }
        ActiveDialog::MergeDocuments => {
            h.merge.validation_error = Some(err);
            h.merge.status_message = None;
        }
        ActiveDialog::PrivacyInspector => {
            h.privacy.validation_error = Some(err);
            h.privacy.status_message = None;
        }
        ActiveDialog::ExportRedactedPdf => {
            h.redaction.validation_error = Some(err);
            h.redaction.status_message = None;
        }
        ActiveDialog::SaveNamedVersion => h.save_named_version.validation_error = Some(err),
        ActiveDialog::ProtectDocument => h.protect_document.validation_error = Some(err),
        ActiveDialog::InsertTable => h.insert_table_error = Some(err),
        ActiveDialog::Settings => h.settings.validation_error = Some(err),
        ActiveDialog::InsertSymbol => h.insert_symbol.validation_error = Some(err),
        ActiveDialog::GoTo => h.go_to.validation_error = Some(err),
        ActiveDialog::DocumentProperties => h.document_properties.validation_error = Some(err),
        ActiveDialog::BatchExport => h.batch_export.validation_error = Some(err),
        ActiveDialog::ConvertToMasterDocument => {
            h.convert_master.validation_error = Some(err);
        }
        ActiveDialog::MasterApplyTemplate => {
            h.master_apply_template.validation_error = Some(err);
        }
        ActiveDialog::MultiOpenPrompt => {
            h.multi_open_prompt.validation_error = Some(err);
        }
        ActiveDialog::EditionAction => {
            h.edition_action.clear_results_on_error(err);
        }
        ActiveDialog::LibraryBatchRename => {
            h.library_rename.error = Some(err);
        }
        ActiveDialog::RenameWorkspace => {
            h.rename_workspace.validation_error = Some(err);
        }
        _ => return Some(err),
    }
    None
}

pub(super) fn clear_dialog_validation_error(h: &mut DialogHost, dialog: ActiveDialog) {
    match dialog {
        ActiveDialog::Font => h.font.validation_error = None,
        ActiveDialog::Paragraph | ActiveDialog::Tabs => h.paragraph.validation_error = None,
        ActiveDialog::BordersAndShading => h.borders.validation_error = None,
        ActiveDialog::PageBorders => h.page_borders.validation_error = None,
        ActiveDialog::PageSetup => h.page_setup.validation_error = None,
        ActiveDialog::TableProperties => h.table_props.validation_error = None,
        ActiveDialog::SplitCell => h.split_cell.validation_error = None,
        ActiveDialog::TableFormula => h.table_formula.validation_error = None,
        ActiveDialog::TableSort => h.table_sort.validation_error = None,
        ActiveDialog::ConvertTextTable { .. } => h.convert_text_table.validation_error = None,
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => {
            h.image.validation_error = None;
        }
        ActiveDialog::CompressImage => h.compress_image.validation_error = None,
        ActiveDialog::InsertShape => h.insert_shape.validation_error = None,
        ActiveDialog::ShapeProperties => h.shape_properties.validation_error = None,
        ActiveDialog::SmartArt => h.smart_art.validation_error = None,
        ActiveDialog::InsertBarcode => h.barcode.validation_error = None,
        ActiveDialog::InsertMediaOle => h.media_ole.validation_error = None,
        ActiveDialog::ContentControl => h.content_control.validation_error = None,
        ActiveDialog::Hyperlink => h.hyperlink.validation_error = None,
        ActiveDialog::Bookmark => h.bookmark.validation_error = None,
        ActiveDialog::Equation => h.equation.validation_error = None,
        ActiveDialog::Watermark => h.watermark.validation_error = None,
        ActiveDialog::DropCap => h.drop_cap.validation_error = None,
        ActiveDialog::LineNumbers => h.line_numbers.validation_error = None,
        ActiveDialog::MultilevelList => h.multilevel_list.validation_error = None,
        ActiveDialog::Caption => h.caption.validation_error = None,
        ActiveDialog::TableOfFigures => h.table_of_figures.validation_error = None,
        ActiveDialog::CrossReference => h.cross_reference.validation_error = None,
        ActiveDialog::MarkIndexEntry => h.mark_index_entry.validation_error = None,
        ActiveDialog::MarkTocEntry => h.mark_toc_entry.validation_error = None,
        ActiveDialog::InsertIndex => h.insert_index.validation_error = None,
        ActiveDialog::ManageSources => h.manage_sources.validation_error = None,
        ActiveDialog::InsertCitation => h.insert_citation.validation_error = None,
        ActiveDialog::PasteSpecial => h.paste_special.validation_error = None,
        ActiveDialog::FindReplace { .. } => h.find_replace.error_message = None,
        ActiveDialog::NewStyle => h.new_style.validation_error = None,
        ActiveDialog::ModifyStyle => h.modify_style.validation_error = None,
        ActiveDialog::ManageStyles => h.manage_styles.validation_error = None,
        ActiveDialog::TableStyle => h.table_style.validation_error = None,
        ActiveDialog::Spelling => h.spelling.error_message = None,
        ActiveDialog::Compliance => h.compliance.error_message = None,
        ActiveDialog::ComplianceCorrect => h.compliance_correct.error_message = None,
        ActiveDialog::LanguagesOverview => h.languages_overview.error_message = None,
        ActiveDialog::Thesaurus => h.thesaurus.validation_error = None,
        ActiveDialog::Hyphenation => h.hyphenation.validation_error = None,
        ActiveDialog::Language => {
            h.language.validation_error = None;
            h.language.pending_template_switch = None;
        }
        ActiveDialog::Print => h.print.validation_error = None,
        ActiveDialog::CompareDocuments => h.compare.validation_error = None,
        ActiveDialog::MergeDocuments => h.merge.validation_error = None,
        ActiveDialog::PrivacyInspector => h.privacy.validation_error = None,
        ActiveDialog::ExportRedactedPdf => h.redaction.validation_error = None,
        ActiveDialog::SaveNamedVersion => h.save_named_version.validation_error = None,
        ActiveDialog::ProtectDocument => h.protect_document.validation_error = None,
        ActiveDialog::InsertTable => h.insert_table_error = None,
        ActiveDialog::Settings => h.settings.validation_error = None,
        ActiveDialog::InsertSymbol => h.insert_symbol.validation_error = None,
        ActiveDialog::GoTo => h.go_to.validation_error = None,
        ActiveDialog::DocumentProperties => h.document_properties.validation_error = None,
        ActiveDialog::BatchExport => h.batch_export.validation_error = None,
        ActiveDialog::ConvertToMasterDocument => h.convert_master.validation_error = None,
        ActiveDialog::MasterApplyTemplate => h.master_apply_template.validation_error = None,
        ActiveDialog::MultiOpenPrompt => h.multi_open_prompt.validation_error = None,
        ActiveDialog::EditionAction => h.edition_action.validation_error = None,
        ActiveDialog::LibraryBatchRename => h.library_rename.error = None,
        ActiveDialog::RenameWorkspace => h.rename_workspace.validation_error = None,
        _ => {}
    }
}

pub(super) fn set_active_dialog_error(ws: &mut AppWorkspaceView, err: String) {
    let active = ws.state.chrome.active_dialog;
    if let Some(banner_err) = set_dialog_error_on_host(&mut ws.dialog_host, active, err) {
        ws.state
            .chrome
            .set_status_banner(crate::state::StatusBannerKind::Error, banner_err);
    }
}

pub(in super::super) fn open_templates_import_picker(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let st = crate::chrome_router::HostChromeRouter::import_styles_state(&ws.state.session);
    if !st.enabled {
        set_active_dialog_error(ws, st.disabled_reason);
        cx.notify();
        return;
    }
    close_active_modal(ws, window, cx);
    run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
        view.trigger_import_styles_dialog(ws_win, ws_cx);
    });
}
