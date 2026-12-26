use super::{
    ActiveDialog, AppWorkspaceView, Context, Window, catalog, compare_dialog,
    convert_master_dialog, edition_action_dialog, master_template_dialog, onboarding_dialog,
    prepare_find_replace_dialog, prepare_formatting_and_insert_dialog,
    prepare_paste_special_state_on_open, prepare_proofing_dialog, prepare_style_dialog,
    print_dialog, privacy_dialogs, proofing_templates, protect_dialog, shell_dialogs,
    sync_input_pair,
};

pub(super) fn prepare_viewer(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cat = catalog(ws.state.session.locale());
    let mut sys_fonts = ws.system_fonts_slice(cx);
    if ws.state.settings.filter_fonts_by_language {
        let visible: std::collections::HashSet<_> = ws
            .font_catalog
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        sys_fonts.retain(|name| visible.contains(&name.to_ascii_lowercase()));
    }
    ws.dialog_host.font_viewer.prepare_on_open(&sys_fonts, cat);
    let sample = ws.dialog_host.font_viewer.sample_text.clone();
    let ph = cat.translate("fontViewer.defaultSample");
    sync_input_pair(ws, "font_viewer.sample", &sample, &ph, window, cx);
}

pub(super) fn prepare_dialog_state_and_inputs(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    match dialog {
        ActiveDialog::Font
        | ActiveDialog::Paragraph
        | ActiveDialog::Tabs
        | ActiveDialog::BordersAndShading
        | ActiveDialog::PageBorders
        | ActiveDialog::PageSetup
        | ActiveDialog::TableProperties
        | ActiveDialog::InsertTable
        | ActiveDialog::SplitCell
        | ActiveDialog::TableFormula
        | ActiveDialog::TableSort
        | ActiveDialog::ConvertTextTable { .. }
        | ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize
        | ActiveDialog::CompressImage
        | ActiveDialog::InsertShape
        | ActiveDialog::ShapeProperties
        | ActiveDialog::SmartArt
        | ActiveDialog::InsertBarcode
        | ActiveDialog::InsertMediaOle
        | ActiveDialog::ContentControl
        | ActiveDialog::Hyperlink
        | ActiveDialog::Bookmark
        | ActiveDialog::Equation
        | ActiveDialog::DropCap
        | ActiveDialog::LineNumbers
        | ActiveDialog::MultilevelList
        | ActiveDialog::Caption
        | ActiveDialog::TableOfFigures
        | ActiveDialog::CrossReference
        | ActiveDialog::MarkIndexEntry
        | ActiveDialog::MarkTocEntry
        | ActiveDialog::InsertIndex
        | ActiveDialog::ManageSources
        | ActiveDialog::InsertCitation
        | ActiveDialog::MasterDocument
        | ActiveDialog::Watermark => prepare_formatting_and_insert_dialog(ws, dialog, window, cx),
        ActiveDialog::FindReplace { replace } => {
            prepare_find_replace_dialog(ws, replace, window, cx)
        }
        ActiveDialog::WordCount => {
            ws.dialog_host
                .word_count
                .open_from_session(&mut ws.state.session);
            None
        }
        ActiveDialog::ProtectDocument => {
            ws.dialog_host.protect_document =
                protect_dialog::ProtectDocumentDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::Settings => {
            let mut st = shell_dialogs::SettingsDialogState::from_state(&ws.state);
            if let Some(tab) = ws.dialog_host.pending_settings_tab.take() {
                st.tab = tab;
            }
            let cat = catalog(ws.state.session.locale());
            if ws.dialog_host.keyboard_recorder_focus.is_none() {
                ws.dialog_host.keyboard_recorder_focus = Some(cx.focus_handle());
            }
            sync_input_pair(
                ws,
                "settings.ui_scale",
                &st.ui_scale_pct_text,
                "100%",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.grid_spacing",
                &st.grid_spacing_pt_text,
                "12 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.baseline_step",
                &st.baseline_step_pt_text,
                "12 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "settings.author", &st.reviewer_author, "", window, cx);
            sync_input_pair(
                ws,
                "settings.dict_word",
                &st.new_dict_word,
                &cat.translate("dialogs.settings.customDictPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.keyboard_search",
                &st.keyboard_search_query,
                &cat.translate("dialogs.settings.keyboardSearchPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.lt_endpoint",
                &st.languagetool_endpoint,
                "http://127.0.0.1:8081/v2/check",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.lt_timeout",
                &st.languagetool_timeout_ms_text,
                "3000",
                window,
                cx,
            );
            let zcfg = ws.state.session.zotero_config().clone();
            let zdata = zcfg.zotero_data_dir.clone().unwrap_or_default();
            sync_input_pair(
                ws,
                "settings.zotero.localEndpoint",
                &zcfg.local_endpoint,
                rocx_contracts::ZOTERO_DEFAULT_LOCAL_ENDPOINT,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.zotero.dataDir",
                &zdata,
                "",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.zotero.webUserId",
                &zcfg.web_user_id,
                "",
                window,
                cx,
            );
            sync_input_pair(ws, "settings.zotero.webApiKey", "", "", window, cx);
            sync_input_pair(
                ws,
                "settings.zotero.timeoutMs",
                &zcfg.timeout_ms.to_string(),
                "5000",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.zotero.defaultStyle",
                &zcfg.default_style_id,
                rocx_contracts::ZOTERO_DEFAULT_STYLE_ID,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.zotero.defaultLocale",
                &zcfg.default_locale,
                rocx_contracts::ZOTERO_DEFAULT_LOCALE,
                window,
                cx,
            );
            ws.dialog_host.settings = st;
            None
        }
        ActiveDialog::InsertSymbol => {
            let mut st = shell_dialogs::InsertSymbolDialogState::from_settings(&ws.state.settings);
            if !ws
                .state
                .chrome
                .feature_visibility
                .is_symbol_category_visible(st.category)
            {
                st.category = shell_dialogs::SymbolCategory::Common;
            }
            let cat = catalog(ws.state.session.locale());
            if ws.dialog_host.symbol_grid_focus.is_none() {
                ws.dialog_host.symbol_grid_focus = Some(cx.focus_handle());
            }
            sync_input_pair(
                ws,
                "sym.search",
                &st.search_query,
                &cat.translate("dialogs.insertSymbol.searchPlaceholder"),
                window,
                cx,
            );
            ws.dialog_host.insert_symbol = st;
            Some("sym.search")
        }
        ActiveDialog::GoTo => {
            let mut st = shell_dialogs::GoToDialogState::prepare_from_session(
                &ws.state.session,
                &ws.dialog_host.go_to_last_values,
                ws.dialog_host.go_to_last_target,
            );
            if !ws
                .state
                .chrome
                .feature_visibility
                .is_goto_target_visible(st.target_kind)
            {
                st.switch_target(
                    shell_dialogs::GoToTargetKind::Page,
                    &mut ws.dialog_host.go_to_last_values,
                    &mut ws.dialog_host.go_to_last_target,
                );
            }
            let layout_opt = ws.state.session.cached_layout().cloned();
            let nav = crate::ui::object_navigator::collect_object_navigator(
                &mut ws.state.session,
                layout_opt.as_deref(),
            );
            st.populate_from_navigator(&nav);
            sync_input_pair(ws, "goto.value", &st.input_text, "1", window, cx);
            let focus_key = (!st.target_kind.uses_object_list()).then_some("goto.value");
            ws.dialog_host.go_to = st;
            focus_key
        }
        ActiveDialog::DocumentProperties => {
            let cat = rocx_i18n::catalog(ws.state.session.locale());
            let mut st = if let Some(ext_path) = ws.pending_docprops_external_path.take() {
                match shell_dialogs::DocumentPropertiesDialogState::from_external_docx(
                    &ws.state.session,
                    &ext_path,
                ) {
                    Ok(ext_st) => ext_st,
                    Err(err) => {
                        let mut fallback =
                            shell_dialogs::DocumentPropertiesDialogState::from_session(
                                &mut ws.state.session,
                            );
                        fallback.validation_error = Some(err);
                        fallback
                    }
                }
            } else {
                shell_dialogs::DocumentPropertiesDialogState::from_session(&mut ws.state.session)
            };
            let ext_props = st
                .external_target_path
                .is_some()
                .then_some(st.custom_properties.as_slice());
            st.edition_extra_fields = ws
                .state
                .edition_hooks
                .document_properties_extra_fields(&ws.state.session, ext_props);
            for (idx, field) in st.edition_extra_fields.iter().enumerate() {
                let key = match idx {
                    0 => "docprops.edition.0",
                    1 => "docprops.edition.1",
                    2 => "docprops.edition.2",
                    _ => continue,
                };
                sync_input_pair(ws, key, &field.value, &field.placeholder, window, cx);
            }
            sync_input_pair(ws, "docprops.title", &st.title, "", window, cx);
            sync_input_pair(ws, "docprops.subject", &st.subject, "", window, cx);
            sync_input_pair(ws, "docprops.author", &st.author, "", window, cx);
            sync_input_pair(ws, "docprops.category", &st.category, "", window, cx);
            sync_input_pair(ws, "docprops.keywords", &st.keywords, "", window, cx);
            sync_input_pair(ws, "docprops.description", &st.description, "", window, cx);
            sync_input_pair(
                ws,
                "docprops.first_page_number",
                &st.first_page_number_text,
                "",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "docprops.custom_name",
                &st.custom_new_name,
                &cat.translate("dialogs.docProps.customName"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "docprops.custom_value",
                &st.custom_new_value,
                &cat.translate("dialogs.docProps.customValue"),
                window,
                cx,
            );
            ws.dialog_host.document_properties = st;
            Some("docprops.title")
        }
        ActiveDialog::BatchExport => {
            let st = shell_dialogs::BatchExportDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "batch_export.dir", &st.output_dir, "", window, cx);
            ws.dialog_host.batch_export = st;
            Some("batch_export.dir")
        }
        ActiveDialog::NewStyle
        | ActiveDialog::ModifyStyle
        | ActiveDialog::ManageStyles
        | ActiveDialog::TableStyle => prepare_style_dialog(ws, dialog, window, cx),
        ActiveDialog::Spelling
        | ActiveDialog::Compliance
        | ActiveDialog::ComplianceCorrect
        | ActiveDialog::LanguagesOverview
        | ActiveDialog::Thesaurus
        | ActiveDialog::Hyphenation
        | ActiveDialog::Language => prepare_proofing_dialog(ws, dialog, window, cx),
        ActiveDialog::Print => {
            let cat = catalog(ws.state.session.locale());
            let next = print_dialog::PrintDialogState::from_session_with_system(
                &mut ws.state.session,
                ws.state.measurement_system,
                cat,
            );
            ws.dialog_host.replace_print_state(next);
            ws.trigger_async_printer_discovery(cx);
            let rng = ws.dialog_host.print.page_range_text.clone();
            let cop = ws.dialog_host.print.copies_text.clone();
            let hint = cat.translate("print.pageRangeHint");
            sync_input_pair(ws, "print.range", &rng, &hint, window, cx);
            sync_input_pair(ws, "print.copies", &cop, "1", window, cx);
            Some("print.copies")
        }
        ActiveDialog::CompareDocuments => {
            let st = compare_dialog::CompareDialogState::from_session(&ws.state.session);
            let focus_orig = st.original_path.trim().is_empty();
            sync_input_pair(ws, "compare.orig", &st.original_path, "", window, cx);
            sync_input_pair(ws, "compare.rev", &st.revised_path, "", window, cx);
            sync_input_pair(ws, "compare.author", &st.author, "", window, cx);
            ws.dialog_host.compare = st;
            ws.dialog_host.compare_browse_target = None;
            Some(if focus_orig {
                "compare.orig"
            } else {
                "compare.rev"
            })
        }
        ActiveDialog::MergeDocuments => {
            let st = compare_dialog::MergeDialogState::from_session(&ws.state.session);
            let focus_base = st.base_path.trim().is_empty();
            sync_input_pair(ws, "merge.base", &st.base_path, "", window, cx);
            sync_input_pair(ws, "merge.ours", &st.ours_path, "", window, cx);
            sync_input_pair(ws, "merge.theirs", &st.theirs_path, "", window, cx);
            sync_input_pair(ws, "merge.ours_author", &st.ours_author, "", window, cx);
            sync_input_pair(ws, "merge.theirs_author", &st.theirs_author, "", window, cx);
            ws.dialog_host.merge = st;
            ws.dialog_host.merge_browse_target = None;
            Some(if focus_base {
                "merge.base"
            } else {
                "merge.ours"
            })
        }
        ActiveDialog::PrivacyInspector => {
            ws.dialog_host.privacy =
                privacy_dialogs::PrivacyInspectorDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::Redaction => {
            ws.state.chrome.show_redaction_preview = true;
            ws.dialog_host.redaction = privacy_dialogs::RedactionDialogState::from_session(
                &ws.state.session,
                ws.state.chrome.show_redaction_preview,
            );
            sync_input_pair(ws, "redact.search", "", "", window, cx);
            sync_input_pair(
                ws,
                "redact.rect_page",
                &ws.dialog_host.redaction.rect_page.clone(),
                "1",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_x",
                &ws.dialog_host.redaction.rect_x_pt.clone(),
                "72",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_y",
                &ws.dialog_host.redaction.rect_y_pt.clone(),
                "72",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_w",
                &ws.dialog_host.redaction.rect_width_pt.clone(),
                "144",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_h",
                &ws.dialog_host.redaction.rect_height_pt.clone(),
                "24",
                window,
                cx,
            );
            Some("redact.search")
        }
        ActiveDialog::SaveNamedVersion => {
            let cat = catalog(ws.state.session.locale());
            ws.dialog_host.save_named_version =
                compare_dialog::SaveNamedVersionDialogState::default();
            let hint = cat.translate("versionHistory.labelPlaceholder");
            sync_input_pair(ws, "version.save_label", "", &hint, window, cx);
            Some("version.save_label")
        }
        ActiveDialog::PasteSpecial => {
            prepare_paste_special_state_on_open(&mut ws.dialog_host, &ws.state.settings);
            None
        }
        ActiveDialog::ImportNotices => {
            ws.dialog_host.import_notices =
                shell_dialogs::ImportNoticesDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::FontViewer => {
            prepare_viewer(ws, window, cx);
            Some("font_viewer.sample")
        }
        ActiveDialog::MailMerge => {
            let cat = catalog(ws.state.session.locale());
            ws.dialog_host
                .mail_merge
                .sync_from_session(&mut ws.state.session);
            ws.dialog_host.mail_merge.error_message = None;
            ws.dialog_host.mail_merge.status_message = None;
            let out_path = ws.dialog_host.mail_merge.output_path.clone();
            let odbc_conn = ws.dialog_host.mail_merge.odbc_conn.clone();
            let odbc_query = ws.dialog_host.mail_merge.odbc_query.clone();
            let ph = cat.translate("dialogs.mailMerge.outputPath");
            let conn_ph = cat.translate("dialogs.mailMerge.odbcConn");
            let query_ph = cat.translate("dialogs.mailMerge.odbcQuery");
            sync_input_pair(ws, "mail_merge.output_path", &out_path, &ph, window, cx);
            sync_input_pair(ws, "mail_merge.odbc_conn", &odbc_conn, &conn_ph, window, cx);
            sync_input_pair(
                ws,
                "mail_merge.odbc_query",
                &odbc_query,
                &query_ph,
                window,
                cx,
            );
            Some("mail_merge.output_path")
        }
        ActiveDialog::ZoteroCitation => {
            let cat = catalog(ws.state.session.locale());
            crate::zotero_bridge::sync_zotero_document_state(ws);
            let search_ph = cat.translate("dialogs.zotero.searchPlaceholder");
            let q = ws.dialog_host.zotero.search_query.clone();
            sync_input_pair(ws, "zotero.citation.search", &q, &search_ph, window, cx);
            sync_input_pair(ws, "zotero.chip.prefix", "", "", window, cx);
            sync_input_pair(ws, "zotero.chip.locator", "", "", window, cx);
            sync_input_pair(ws, "zotero.chip.suffix", "", "", window, cx);
            super::zotero_dialogs::sync_zotero_chip_inputs(ws, window, cx);
            let cfg = ws.state.session.zotero_config().clone();
            let pdir = ws
                .state
                .session
                .zotero_profile_dir()
                .map(std::path::Path::to_path_buf);
            ws.dialog_host
                .zotero
                .recompute_preview(&cfg, pdir.as_deref());
            crate::zotero_bridge::trigger_zotero_connection_probe(ws, None, cx);
            crate::zotero_bridge::trigger_zotero_search(ws, q, None, None, cx);
            Some("zotero.citation.search")
        }
        ActiveDialog::ZoteroPrefs => {
            crate::zotero_bridge::sync_zotero_document_state(ws);
            let cfg = ws.state.session.zotero_config().clone();
            let pdir = ws.state.session.zotero_profile_dir();
            let registry = rocx_zotero::CslStyleRegistry::from_config(&cfg, pdir);
            ws.dialog_host.zotero.styles = registry.list_available_styles();
            let (style_id, locale, note_type, auto_abbr) = ws
                .dialog_host
                .zotero
                .document_prefs
                .as_ref()
                .map_or_else(
                    || {
                        (
                            cfg.default_style_id.clone(),
                            cfg.default_locale.clone(),
                            rocx_contracts::ZoteroNoteType::Footnotes,
                            true,
                        )
                    },
                    |p| {
                        (
                            p.style_id.clone(),
                            p.locale.clone(),
                            p.note_type,
                            p.automatic_journal_abbreviations,
                        )
                    },
                );
            ws.dialog_host.zotero.prefs_style_id = style_id;
            ws.dialog_host.zotero.prefs_locale = locale.clone();
            ws.dialog_host.zotero.prefs_note_type = note_type;
            ws.dialog_host.zotero.prefs_auto_abbr = auto_abbr;
            ws.dialog_host.zotero.style_filter.clear();
            ws.dialog_host.zotero.error_message = None;
            sync_input_pair(ws, "zotero.prefs.styleFilter", "", "", window, cx);
            sync_input_pair(ws, "zotero.prefs.locale", &locale, "en-US", window, cx);
            Some("zotero.prefs.styleFilter")
        }
        ActiveDialog::ZoteroUnlinkConfirm => None,
        ActiveDialog::About => {
            ws.dialog_host.about = proofing_templates::AboutDialogState {
                edition_lines: ws.state.edition_hooks.about_info_lines(&ws.state.profile),
                license_prompt: ws
                    .state
                    .edition_hooks
                    .about_license_prompt(&ws.state.profile),
                ..proofing_templates::AboutDialogState::default()
            };
            sync_input_pair(
                ws,
                "about.license_paste",
                "",
                "Paste license file contents...",
                window,
                cx,
            );
            None
        }
        ActiveDialog::OnboardingWizard => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take()
                == Some(ActiveDialog::OnboardingWizard);
            if !preserve {
                ws.dialog_host.onboarding =
                    onboarding_dialog::OnboardingWizardDialogState::from_visibility(
                        ws.state.chrome.feature_visibility,
                        ws.state.session.locale(),
                        !ws.state.chrome.feature_visibility.onboarding_completed,
                    );
            }
            None
        }
        ActiveDialog::None
        | ActiveDialog::UpdateCheck
        | ActiveDialog::RecoveryPrompt
        | ActiveDialog::UnsavedChangesPrompt
        | ActiveDialog::MarkdownSaveLossPrompt
        | ActiveDialog::OdtSaveLossPrompt
        | ActiveDialog::ExportLossPrompt
        | ActiveDialog::ConvertToMasterPrompt
        | ActiveDialog::MultiOpenPrompt => None,
        ActiveDialog::MasterApplyTemplate => {
            let return_to_master =
                std::mem::take(&mut ws.dialog_host.pending_return_to_master_dialog);
            let mut st =
                master_template_dialog::MasterApplyTemplateDialogState::from_session_and_profile(
                    &ws.state.session,
                    &ws.state.profile,
                );
            st.return_to_master_dialog = return_to_master;
            let cat = catalog(ws.state.session.locale());
            let ph = cat.translate("dialogs.masterTemplate.templatePathPlaceholder");
            sync_input_pair(
                ws,
                "master_template.path",
                &st.template_path,
                &ph,
                window,
                cx,
            );
            ws.dialog_host.master_apply_template = st;
            Some("master_template.path")
        }
        ActiveDialog::ConvertToMasterDocument => {
            let st =
                convert_master_dialog::ConvertToMasterDialogState::from_session(&ws.state.session);
            sync_input_pair(
                ws,
                "convert_master.target_dir",
                &st.target_dir,
                "",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "convert_master.master_name",
                &st.master_filename,
                "MasterDocument.docx",
                window,
                cx,
            );
            sync_input_pair(ws, "convert_master.prefix", &st.prefix, "", window, cx);
            sync_input_pair(
                ws,
                "convert_master.subfolder",
                &st.subfolder_name,
                "subdocuments",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "convert_master.interval_pages",
                &st.fixed_interval_text,
                "15",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "convert_master.go_to_page",
                &st.go_to_page_text,
                "1",
                window,
                cx,
            );
            ws.dialog_host.convert_master = st;
            Some("convert_master.target_dir")
        }
        ActiveDialog::ColorPicker => {
            let cp = ws.dialog_host.color_picker.clone();
            sync_input_pair(ws, "cp.hex", &cp.hex_text, "#4472C4", window, cx);
            sync_input_pair(ws, "cp.r", &cp.r_text, "68", window, cx);
            sync_input_pair(ws, "cp.g", &cp.g_text, "114", window, cx);
            sync_input_pair(ws, "cp.b", &cp.b_text, "196", window, cx);
            sync_input_pair(ws, "cp.h", &cp.h_text, "218", window, cx);
            sync_input_pair(ws, "cp.s", &cp.s_text, "52", window, cx);
            sync_input_pair(ws, "cp.l", &cp.l_text, "52", window, cx);
            Some("cp.hex")
        }
        ActiveDialog::EditionAction => {
            edition_action_dialog::sync_edition_action_inputs(ws, window, cx)
        }
        ActiveDialog::LibraryBatchRename => {
            super::library_rename_dialog::sync_library_rename_inputs(ws, window, cx)
        }
        ActiveDialog::RenameWorkspace => {
            super::rename_workspace_dialog::sync_rename_workspace_inputs(ws, window, cx)
        }
    }
}
