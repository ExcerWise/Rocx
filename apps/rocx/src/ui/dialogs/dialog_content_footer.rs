use super::*;

pub(crate) fn prepare_paste_special_state_on_open(
    host: &mut DialogHost,
    settings: &crate::profile::DesktopSettings,
) {
    host.paste_special = formatting_dialogs::PasteSpecialDialogState::from_saved(
        settings.default_paste_mode,
        settings.last_paste_special_mode,
        settings.has_custom_default_paste_mode,
    );
}

pub(crate) fn prepare_find_replace_state_on_open(
    host: &mut DialogHost,
    replace: bool,
    session: &EditorSession,
) {
    let target = ActiveDialog::FindReplace { replace };
    if host.pending_preserve_dialog.take() == Some(target) {
        host.find_replace.replace_mode = replace;
        return;
    }
    host.find_replace.prepare_for_dialog_open(replace, session);
}

pub(super) fn sync_find_replace_from_navigation(ws: &mut AppWorkspaceView, replace: bool) {
    let from_navigation = ws.state.chrome.active_panel == crate::state::ActivePanel::Navigation
        && ws.nav_tab == crate::ui::NavigationTabKind::Find
        && !ws.find_query.is_empty()
        && ws.dialog_host.pending_preserve_dialog.is_none();
    prepare_find_replace_state_on_open(&mut ws.dialog_host, replace, &ws.state.session);
    let fr = &mut ws.dialog_host.find_replace;
    if from_navigation {
        fr.find_text.clone_from(&ws.find_query);
        fr.match_case = ws.find_match_case;
        fr.match_mode = ws.find_match_mode;
        fr.whole_word = ws.find_whole_word;
        fr.comment_author.clear();
        fr.set_scope(if ws.find_search_comments {
            rocx_commands::FindScope::DocumentAndComments
        } else {
            rocx_commands::FindScope::ActiveStory
        });
        fr.clear_format_filters();
    }
    fr.normalize_review_scope(
        ws.state
            .chrome
            .feature_visibility
            .is_enabled(crate::feature_groups::FeatureGroup::Reviewing),
    );
}

pub(super) fn prepare_find_replace_dialog(
    ws: &mut AppWorkspaceView,
    replace: bool,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let cat = catalog(ws.state.session.locale());
    sync_find_replace_from_navigation(ws, replace);
    let fr = &ws.dialog_host.find_replace;
    let fq = fr.find_text.clone();
    let rq = fr.replace_text.clone();
    let author = fr.comment_author.clone();
    let fmt_font = fr.find_font_family_text.clone();
    let fmt_size = fr.find_font_size_text.clone();
    let rep_font = fr.replace_font_family_text.clone();
    let rep_size = fr.replace_font_size_text.clone();

    let author_ph = cat.translate("findReplace.commentAuthorPlaceholder");
    sync_input_pair(ws, "find.query", &fq, "", window, cx);
    sync_input_pair(ws, "find.replace", &rq, "", window, cx);
    sync_input_pair(ws, "find.comment_author", &author, &author_ph, window, cx);
    sync_input_pair(ws, "find.fmt_font", &fmt_font, "", window, cx);
    sync_input_pair(ws, "find.fmt_size", &fmt_size, "11 pt", window, cx);
    sync_input_pair(ws, "find.rep_font", &rep_font, "", window, cx);
    sync_input_pair(ws, "find.rep_size", &rep_size, "11 pt", window, cx);
    Some("find.query")
}

pub(super) fn apply_find_text_edit(
    fr: &mut find_replace::FindReplaceDialogState,
    key: &str,
    val: String,
) {
    match key {
        "find.query" => {
            fr.find_text = val;
            fr.invalidate_matches();
        }
        "find.replace" => fr.replace_text = val,
        "find.comment_author" => {
            fr.comment_author = val;
            fr.invalidate_matches();
        }
        "find.fmt_font" => fr.set_find_font_family_text(val),
        "find.fmt_size" => fr.set_find_font_size_text(val),
        "find.fmt_color" => fr.set_find_color_text(val),
        "find.rep_font" => fr.set_replace_font_family_text(val),
        "find.rep_size" => fr.set_replace_font_size_text(val),
        "find.rep_color" => fr.set_replace_color_text(val),
        _ => {}
    }
}

pub(crate) fn apply_compare_text_edit(
    compare: &mut compare_dialog::CompareDialogState,
    key: &str,
    val: String,
) {
    match key {
        "compare.orig" => compare.original_path = val,
        "compare.rev" => compare.revised_path = val,
        "compare.author" => compare.author = val,
        _ => return,
    }
    compare.validation_error = None;
    compare.status_message = None;
}

pub(crate) fn apply_merge_text_edit(
    merge: &mut compare_dialog::MergeDialogState,
    key: &str,
    val: String,
) {
    match key {
        "merge.base" => merge.base_path = val,
        "merge.ours" => merge.ours_path = val,
        "merge.theirs" => merge.theirs_path = val,
        "merge.ours_author" => merge.ours_author = val,
        "merge.theirs_author" => merge.theirs_author = val,
        _ => return,
    }
    merge.validation_error = None;
    merge.status_message = None;
}

pub(crate) fn apply_print_text_edit(
    print: &mut print_dialog::PrintDialogState,
    key: &str,
    val: String,
    cat: &Catalog,
) -> bool {
    match key {
        "print.range" => {
            print.range_all = false;
            print.page_range_text = val;
            true
        }
        "print.copies" => {
            print.copies_text = val;
            print.validate_copies_input(cat);
            false
        }
        _ => false,
    }
}

/// Returns the localized modal title for `dialog` using `cat`.
#[must_use]
pub fn dialog_title_for_kind(dialog: &ActiveDialog, cat: &Catalog) -> String {
    match dialog {
        ActiveDialog::Font => cat.translate("desktop.formatFont"),
        ActiveDialog::Paragraph => cat.translate("dialogs.paragraph.title"),
        ActiveDialog::Tabs => cat.translate("dialogs.tabs.title"),
        ActiveDialog::BordersAndShading => cat.translate("desktop.formatBordersAndShading"),
        ActiveDialog::PageBorders => cat.translate("dialogs.pageBorders.title"),
        ActiveDialog::PageSetup => cat.translate("dialogs.pageSetup.title"),
        ActiveDialog::TableProperties => cat.translate("tableAdvanced.tableProperties"),
        ActiveDialog::SplitCell => cat.translate("dialogs.splitCell.title"),
        ActiveDialog::TableFormula => cat.translate("dialogs.tableFormula.title"),
        ActiveDialog::TableSort => cat.translate("dialogs.tableSort.title"),
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        } => cat.translate("dialogs.convertTextTable.convertTextTitle"),
        ActiveDialog::ConvertTextTable {
            table_to_text: true,
        } => cat.translate("dialogs.convertTextTable.convertTableTitle"),
        ActiveDialog::ImageCrop => cat.translate("dialogs.imageProperties.cropTitle"),
        ActiveDialog::ImageProperties => cat.translate("dialogs.imageProperties.title"),
        ActiveDialog::ImageResize => cat.translate("dialogs.imageProperties.sizeTitle"),
        ActiveDialog::ShapeResize => cat.translate("dialogs.shapeResize.title"),
        ActiveDialog::CompressImage => cat.translate("dialogs.compressImage.title"),
        ActiveDialog::InsertShape => cat.translate("dialogs.insertShape.title"),
        ActiveDialog::ShapeProperties => cat.translate("dialogs.shapeProperties.title"),
        ActiveDialog::SmartArt => cat.translate("dialogs.smartArt.title"),
        ActiveDialog::InsertBarcode => cat.translate("dialogs.barcode.title"),
        ActiveDialog::InsertMediaOle => cat.translate("dialogs.mediaOle.title"),
        ActiveDialog::ContentControl => cat.translate("dialogs.contentControl.title"),
        ActiveDialog::Hyperlink => cat.translate("dialogs.hyperlink.title"),
        ActiveDialog::Bookmark => cat.translate("dialogs.bookmark.title"),
        ActiveDialog::Equation => cat.translate("dialogs.equation.title"),
        ActiveDialog::Watermark => cat.translate("dialogs.watermark.title"),
        ActiveDialog::DropCap => cat.translate("dropCap.title"),
        ActiveDialog::LineNumbers => cat.translate("dialogs.lineNumbers.title"),
        ActiveDialog::MultilevelList => cat.translate("dialogs.multilevelList.title"),
        ActiveDialog::Caption => cat.translate("dialogs.caption.title"),
        ActiveDialog::TableOfFigures => cat.translate("dialogs.tableOfFigures.title"),
        ActiveDialog::CrossReference => cat.translate("dialogs.crossReference.title"),
        ActiveDialog::MarkIndexEntry => cat.translate("dialogs.markIndexEntry.title"),
        ActiveDialog::MarkTocEntry => cat.translate("dialogs.markTocEntry.title"),
        ActiveDialog::InsertIndex => cat.translate("dialogs.insertIndex.title"),
        ActiveDialog::ManageSources => cat.translate("dialogs.manageSources.title"),
        ActiveDialog::InsertCitation => cat.translate("dialogs.insertCitation.title"),
        ActiveDialog::MasterDocument => cat.translate("dialogs.masterDocument.title"),
        ActiveDialog::MasterApplyTemplate => cat.translate("dialogs.masterTemplate.title"),
        ActiveDialog::ConvertToMasterPrompt => cat.translate("dialogs.convertMasterPrompt.title"),
        ActiveDialog::ConvertToMasterDocument => cat.translate("dialogs.convertMaster.title"),
        ActiveDialog::MultiOpenPrompt => cat.translate("dialogs.multiOpenPrompt.title"),
        ActiveDialog::FindReplace { .. } => cat.translate("findReplace.title"),
        ActiveDialog::WordCount => cat.translate("desktop.wordCountTitle"),
        ActiveDialog::NewStyle => cat.translate("stylesDialog.newStyleTitle"),
        ActiveDialog::ModifyStyle => cat.translate("stylesDialog.modifyStyleTitle"),
        ActiveDialog::ManageStyles => cat.translate("stylesDialog.manageTitle"),
        ActiveDialog::TableStyle => cat.translate("stylesDialog.tableStyleTitle"),
        ActiveDialog::Spelling => cat.translate("proofing.spellingTitle"),
        ActiveDialog::Compliance => cat.translate("compliance.dialogTitle"),
        ActiveDialog::ComplianceCorrect => cat.translate("compliance.correctDialog.title"),
        ActiveDialog::LanguagesOverview => cat.translate("languagesOverview.title"),
        ActiveDialog::Thesaurus => cat.translate("dialogs.thesaurus.title"),
        ActiveDialog::Hyphenation => cat.translate("dialogs.hyphenation.title"),
        ActiveDialog::Language => cat.translate("proofing.titleLanguage"),
        ActiveDialog::Print => cat.translate("print.title"),
        ActiveDialog::About => cat.translate("about.title"),
        ActiveDialog::RecoveryPrompt => cat.translate("recovery.restoreTitle"),
        ActiveDialog::UnsavedChangesPrompt => cat.translate("savePrompt.title"),
        ActiveDialog::CompareDocuments => cat.translate("compare.title"),
        ActiveDialog::MergeDocuments => cat.translate("dialogs.merge.title"),
        ActiveDialog::PrivacyInspector => cat.translate("dialogs.privacy.title"),
        ActiveDialog::ExportRedactedPdf => cat.translate("dialogs.redaction.exportDialogTitle"),
        ActiveDialog::SaveNamedVersion => cat.translate("versionHistory.saveNamed"),
        ActiveDialog::MarkdownSaveLossPrompt => cat.translate("markdownSave.title"),
        ActiveDialog::OdtSaveLossPrompt => cat.translate("odtSave.title"),
        ActiveDialog::ExportLossPrompt => cat.translate("exportLoss.title"),
        ActiveDialog::PasteSpecial => cat.translate("pasteSpecial.title"),
        ActiveDialog::ProtectDocument => cat.translate("protectDocument.title"),
        ActiveDialog::Settings => cat.translate("dialogs.settings.dialogTitle"),
        ActiveDialog::OnboardingWizard => cat.translate("onboarding.title"),
        ActiveDialog::InsertSymbol => cat.translate("dialogs.insertSymbol.dialogTitle"),
        ActiveDialog::GoTo => cat.translate("dialogs.goTo.dialogTitle"),
        ActiveDialog::DocumentProperties => cat.translate("dialogs.docProps.dialogTitle"),
        ActiveDialog::BatchExport => cat.translate("dialogs.batchExport.title"),
        ActiveDialog::ImportNotices => cat.translate("dialogs.importNotices.title"),
        ActiveDialog::FontViewer => cat.translate("fontViewer.title"),
        ActiveDialog::MailMerge => cat.translate("dialogs.mailMerge.title"),
        ActiveDialog::ZoteroCitation => cat.translate("dialogs.zotero.citationTitle"),
        ActiveDialog::ZoteroPrefs => cat.translate("dialogs.zotero.prefsTitle"),
        ActiveDialog::ZoteroUnlinkConfirm => cat.translate("dialogs.zotero.unlinkTitle"),
        ActiveDialog::InsertTable => cat.translate("dialogs.insertTable.dialogTitle"),
        ActiveDialog::ColorPicker => cat.translate("colorPicker.dialogTitle"),
        ActiveDialog::UpdateCheck => cat.translate("update.title"),
        ActiveDialog::LibraryBatchRename => cat.translate("documentLibrary.rename.title"),
        ActiveDialog::RenameWorkspace => cat.translate("documentLibrary.rename.applyButton"),
        ActiveDialog::EditionAction => "Edition Action".to_owned(),
        ActiveDialog::None => String::new(),
    }
}

pub(super) const fn dialog_width_for_kind(dialog: &ActiveDialog) -> f32 {
    match dialog {
        ActiveDialog::Settings => 960.0,
        ActiveDialog::ManageSources => 920.0,
        ActiveDialog::ConvertToMasterDocument => {
            convert_master_dialog::CONVERT_MASTER_DIALOG_WIDTH_PX
        }
        ActiveDialog::Print => 860.0,
        ActiveDialog::FindReplace { .. } => 840.0,
        ActiveDialog::TableProperties | ActiveDialog::Paragraph | ActiveDialog::Tabs => 800.0,
        ActiveDialog::Equation => 780.0,
        ActiveDialog::OnboardingWizard => 800.0,
        ActiveDialog::DocumentProperties => 740.0,
        ActiveDialog::SmartArt | ActiveDialog::InsertBarcode => 720.0,
        ActiveDialog::PageSetup => 710.0,
        ActiveDialog::Hyphenation => 700.0,
        ActiveDialog::InsertShape
        | ActiveDialog::Thesaurus
        | ActiveDialog::ImageProperties
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize
        | ActiveDialog::ImageCrop => 680.0,
        ActiveDialog::MultilevelList
        | ActiveDialog::MasterDocument
        | ActiveDialog::ContentControl
        | ActiveDialog::InsertMediaOle => 660.0,
        ActiveDialog::ModifyStyle => style_dialogs::MODIFY_STYLE_DIALOG_WIDTH_PX,
        ActiveDialog::NewStyle => style_dialogs::NEW_STYLE_DIALOG_WIDTH_PX,
        ActiveDialog::ShapeProperties
        | ActiveDialog::MergeDocuments
        | ActiveDialog::PageBorders
        | ActiveDialog::BordersAndShading
        | ActiveDialog::Font
        | ActiveDialog::ManageStyles
        | ActiveDialog::CompressImage
        | ActiveDialog::CompareDocuments
        | ActiveDialog::PrivacyInspector => 640.0,
        ActiveDialog::ExportRedactedPdf => 520.0,
        ActiveDialog::DropCap
        | ActiveDialog::LineNumbers
        | ActiveDialog::MarkTocEntry
        | ActiveDialog::InsertTable => 630.0,
        ActiveDialog::InsertSymbol
        | ActiveDialog::BatchExport
        | ActiveDialog::CrossReference
        | ActiveDialog::MarkIndexEntry
        | ActiveDialog::InsertIndex
        | ActiveDialog::InsertCitation
        | ActiveDialog::TableSort
        | ActiveDialog::GoTo => 580.0,
        ActiveDialog::WordCount => 560.0,
        ActiveDialog::SplitCell
        | ActiveDialog::PasteSpecial
        | ActiveDialog::UnsavedChangesPrompt => 520.0,
        ActiveDialog::About => 560.0,
        ActiveDialog::UpdateCheck => 540.0,
        ActiveDialog::ColorPicker => color_picker::COLOR_PICKER_DIALOG_WIDTH_PX,
        ActiveDialog::FontViewer => font_viewer::FONT_VIEWER_DIALOG_WIDTH_PX,
        ActiveDialog::MailMerge => mail_merge_dialog::MAIL_MERGE_DIALOG_WIDTH_PX,
        ActiveDialog::ZoteroCitation => zotero_dialogs::ZOTERO_CITATION_DIALOG_WIDTH_PX,
        ActiveDialog::ZoteroPrefs => zotero_dialogs::ZOTERO_PREFS_DIALOG_WIDTH_PX,
        ActiveDialog::ZoteroUnlinkConfirm => zotero_dialogs::ZOTERO_UNLINK_DIALOG_WIDTH_PX,
        ActiveDialog::Compliance => compliance_dialog::COMPLIANCE_DIALOG_WIDTH_PX,
        ActiveDialog::ComplianceCorrect => compliance_dialog::COMPLIANCE_CORRECT_DIALOG_WIDTH_PX,
        ActiveDialog::LanguagesOverview => {
            languages_overview_dialog::LANGUAGES_OVERVIEW_DIALOG_WIDTH_PX
        }
        ActiveDialog::EditionAction => edition_action_dialog::EDITION_ACTION_DIALOG_WIDTH_PX,
        ActiveDialog::LibraryBatchRename => library_rename_dialog::LIBRARY_RENAME_DIALOG_WIDTH_PX,
        ActiveDialog::RenameWorkspace => rename_workspace_dialog::RENAME_WORKSPACE_DIALOG_WIDTH_PX,
        ActiveDialog::ImportNotices => 640.0,
        ActiveDialog::Language => 660.0,
        ActiveDialog::ConvertTextTable { .. } => 500.0,
        ActiveDialog::ConvertToMasterPrompt => {
            convert_master_dialog::CONVERT_MASTER_PROMPT_WIDTH_PX
        }
        ActiveDialog::MasterApplyTemplate => master_template_dialog::MASTER_APPLY_TEMPLATE_WIDTH_PX,
        ActiveDialog::MultiOpenPrompt => multi_open_dialog::MULTI_OPEN_PROMPT_WIDTH_PX,
        _ => 600.0,
    }
}

pub(in super::super) const fn tabbed_dialog_panel_height_px(dialog: ActiveDialog) -> Option<f32> {
    match dialog {
        ActiveDialog::Settings | ActiveDialog::Paragraph | ActiveDialog::Tabs => Some(590.0),
        ActiveDialog::TableProperties => Some(510.0),
        ActiveDialog::FindReplace { .. } => Some(430.0),
        ActiveDialog::Font => Some(420.0),
        ActiveDialog::InsertBarcode => Some(440.0),
        ActiveDialog::ImageProperties | ActiveDialog::ImageCrop | ActiveDialog::ImageResize => {
            Some(260.0)
        }
        ActiveDialog::ShapeResize => Some(220.0),
        ActiveDialog::InsertSymbol => Some(310.0),
        ActiveDialog::InsertMediaOle => Some(360.0),
        ActiveDialog::Watermark => Some(220.0),
        ActiveDialog::GoTo => Some(240.0),
        _ => None,
    }
}

pub(in super::super) const fn tabbed_dialog_chrome_height_px(dialog: ActiveDialog) -> f32 {
    match dialog {
        ActiveDialog::Font => 290.0,
        ActiveDialog::InsertMediaOle => 220.0,
        ActiveDialog::FindReplace { .. } => 190.0,
        ActiveDialog::Settings
        | ActiveDialog::Paragraph
        | ActiveDialog::Tabs
        | ActiveDialog::TableProperties
        | ActiveDialog::ShapeResize => 130.0,
        _ => 150.0,
    }
}

/// Wraps a dialog form body in a bounded vertical scroll container with focus-halo padding and
/// reserved right scrollbar gutter so pinned banners stay visible and controls never clip.
pub(in super::super) fn scrollable_dialog_body(
    id: impl Into<gpui_kit::ElementId>,
    children: Vec<AnyElement>,
) -> AnyElement {
    v_flex()
        .id(id)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pl(px(3.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_2()
        .children(children)
        .into_any_element()
}

pub(in super::super) fn scrollable_tab_panel(
    id: impl Into<gpui_kit::ElementId>,
    children: Vec<AnyElement>,
) -> AnyElement {
    scrollable_dialog_body(id, children)
}

pub(super) fn build_dialog_content_and_footer(
    ws: &AppWorkspaceView,
    dialog: ActiveDialog,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    match dialog {
        ActiveDialog::Font => formatting_dialogs::build_font_dialog(ws, weak, cat, cx),
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            formatting_dialogs::build_paragraph_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::BordersAndShading => {
            formatting_dialogs::build_borders_shading_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::PageBorders => {
            formatting_dialogs::build_page_borders_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::PageSetup => formatting_dialogs::build_page_setup_dialog(ws, weak, cat, cx),
        ActiveDialog::TableProperties => {
            formatting_dialogs::build_table_properties_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::SplitCell => formatting_dialogs::build_split_cell_dialog(ws, weak, cat, cx),
        ActiveDialog::TableFormula => {
            formatting_dialogs::build_table_formula_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::TableSort => formatting_dialogs::build_table_sort_dialog(ws, weak, cat, cx),
        ActiveDialog::ConvertTextTable { .. } => {
            formatting_dialogs::build_convert_text_table_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => formatting_dialogs::build_image_dialog(ws, weak, cat, cx),
        ActiveDialog::CompressImage => {
            formatting_dialogs::build_compress_image_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertShape => {
            formatting_dialogs::build_insert_shape_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ShapeProperties => {
            formatting_dialogs::build_shape_properties_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::SmartArt => formatting_dialogs::build_smartart_dialog(ws, weak, cat, cx),
        ActiveDialog::InsertBarcode => formatting_dialogs::build_barcode_dialog(ws, weak, cat, cx),
        ActiveDialog::InsertMediaOle => {
            formatting_dialogs::build_media_ole_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ContentControl => {
            formatting_dialogs::build_content_control_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Hyperlink => formatting_dialogs::build_hyperlink_dialog(ws, weak, cat, cx),
        ActiveDialog::Bookmark => formatting_dialogs::build_bookmark_dialog(ws, weak, cat, cx),
        ActiveDialog::Equation => formatting_dialogs::build_equation_dialog(ws, weak, cat, cx),
        ActiveDialog::Watermark => formatting_dialogs::build_watermark_dialog(ws, weak, cat, cx),
        ActiveDialog::DropCap => formatting_dialogs::build_drop_cap_dialog(ws, weak, cat, cx),
        ActiveDialog::LineNumbers => {
            formatting_dialogs::build_line_numbers_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MultilevelList => {
            formatting_dialogs::build_multilevel_list_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Caption => formatting_dialogs::build_caption_dialog(ws, weak, cat, cx),
        ActiveDialog::TableOfFigures => {
            formatting_dialogs::build_table_of_figures_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::CrossReference => {
            formatting_dialogs::build_cross_reference_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MarkIndexEntry => {
            formatting_dialogs::build_mark_index_entry_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MarkTocEntry => {
            formatting_dialogs::build_mark_toc_entry_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertIndex => {
            formatting_dialogs::build_insert_index_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ManageSources => {
            formatting_dialogs::build_manage_sources_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertCitation => {
            formatting_dialogs::build_insert_citation_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MasterDocument => {
            formatting_dialogs::build_master_document_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MasterApplyTemplate => {
            master_template_dialog::build_master_apply_template_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ConvertToMasterPrompt => {
            convert_master_dialog::build_convert_master_prompt_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ConvertToMasterDocument => {
            convert_master_dialog::build_convert_master_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MultiOpenPrompt => {
            multi_open_dialog::build_multi_open_prompt_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::PasteSpecial => {
            formatting_dialogs::build_paste_special_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::FindReplace { .. } => {
            find_replace::build_find_replace_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::WordCount => find_replace::build_word_count_dialog(ws, weak, cat, cx),
        ActiveDialog::NewStyle => style_dialogs::build_new_style_dialog(ws, weak, cat, cx),
        ActiveDialog::ModifyStyle => style_dialogs::build_modify_style_dialog(ws, weak, cat, cx),
        ActiveDialog::ManageStyles => style_dialogs::build_manage_styles_dialog(ws, weak, cat, cx),
        ActiveDialog::TableStyle => style_dialogs::build_table_style_dialog(ws, weak, cat, cx),
        ActiveDialog::Spelling => proofing_templates::build_spelling_dialog(ws, weak, cat, cx),
        ActiveDialog::Compliance => compliance_dialog::build_compliance_dialog(ws, weak, cat, cx),
        ActiveDialog::ComplianceCorrect => {
            compliance_dialog::build_compliance_correct_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::LanguagesOverview => {
            languages_overview_dialog::build_languages_overview_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Thesaurus => proofing_templates::build_thesaurus_dialog(ws, weak, cat, cx),
        ActiveDialog::Hyphenation => {
            proofing_templates::build_hyphenation_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Language => proofing_templates::build_language_dialog(ws, weak, cat, cx),
        ActiveDialog::Print => print_dialog::build_print_dialog(ws, weak, cat, cx),
        ActiveDialog::RecoveryPrompt => {
            proofing_templates::build_recovery_prompt_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::About => proofing_templates::build_about_dialog(ws, weak, cat, cx),
        ActiveDialog::CompareDocuments => {
            compare_dialog::build_compare_documents_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MergeDocuments => compare_dialog::build_merge_dialog(ws, weak, cat, cx),
        ActiveDialog::PrivacyInspector => {
            privacy_dialogs::build_privacy_inspector_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ExportRedactedPdf => {
            privacy_dialogs::build_export_redacted_pdf_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::SaveNamedVersion => {
            compare_dialog::build_save_named_version_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MarkdownSaveLossPrompt => {
            proofing_templates::build_markdown_save_loss_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::OdtSaveLossPrompt => {
            proofing_templates::build_odt_save_loss_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ExportLossPrompt => {
            proofing_templates::build_export_loss_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ProtectDocument => {
            protect_dialog::build_protect_document_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Settings => shell_dialogs::build_settings_dialog(ws, weak, cat, cx),
        ActiveDialog::OnboardingWizard => {
            onboarding_dialog::build_onboarding_wizard_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertSymbol => shell_dialogs::build_insert_symbol_dialog(ws, weak, cat, cx),
        ActiveDialog::GoTo => shell_dialogs::build_go_to_dialog(ws, weak, cat, cx),
        ActiveDialog::DocumentProperties => {
            shell_dialogs::build_document_properties_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::BatchExport => shell_dialogs::build_batch_export_dialog(ws, weak, cat, cx),
        ActiveDialog::ImportNotices => {
            shell_dialogs::build_import_notices_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::FontViewer => font_viewer::build_font_viewer_dialog(ws, weak, cat, cx),
        ActiveDialog::MailMerge => mail_merge_dialog::build_mail_merge_dialog(ws, weak, cat, cx),
        ActiveDialog::ZoteroCitation => {
            zotero_dialogs::build_zotero_citation_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ZoteroPrefs => zotero_dialogs::build_zotero_prefs_dialog(ws, weak, cat, cx),
        ActiveDialog::ZoteroUnlinkConfirm => {
            zotero_dialogs::build_zotero_unlink_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertTable => {
            formatting_dialogs::build_insert_table_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ColorPicker => color_picker::build_color_picker_dialog(ws, weak, cat, cx),
        ActiveDialog::UnsavedChangesPrompt => {
            proofing_templates::build_unsaved_changes_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::EditionAction => {
            edition_action_dialog::build_edition_action_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::LibraryBatchRename => {
            library_rename_dialog::build_library_rename_dialog(ws, &weak, cat, cx)
        }
        ActiveDialog::RenameWorkspace => {
            rename_workspace_dialog::build_rename_workspace_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::UpdateCheck => update_dialog::build_update_check_dialog(ws, weak, cat, cx),
        ActiveDialog::None => (Vec::new(), div().into_any_element()),
    }
}

pub(super) fn cancel_pending_prompt_state_for_dialog(
    ws: &mut AppWorkspaceView,
    closed_dialog: ActiveDialog,
    cx: &mut Context<AppWorkspaceView>,
) {
    if closed_dialog == ActiveDialog::RecoveryPrompt {
        ws.dialog_host.discard_candidate = None;
    }
    if proofing_templates::should_cancel_unsaved_on_close(closed_dialog)
        && ws.state.chrome.active_dialog == ActiveDialog::UnsavedChangesPrompt
    {
        ws.state.cancel_pending_lifecycle_action();
    }
    if closed_dialog == ActiveDialog::RecoveryPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::RecoveryPrompt
    {
        ws.dismiss_recovery_prompt(cx);
    }
    if closed_dialog == ActiveDialog::MarkdownSaveLossPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::MarkdownSaveLossPrompt
    {
        ws.state.cancel_pending_markdown_save();
        ws.state.pending_lifecycle_action = None;
    }
    if closed_dialog == ActiveDialog::OdtSaveLossPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::OdtSaveLossPrompt
    {
        ws.state.cancel_pending_odt_save();
        ws.state.pending_lifecycle_action = None;
    }
    if closed_dialog == ActiveDialog::LanguagesOverview
        && ws.state.chrome.active_dialog == ActiveDialog::LanguagesOverview
        && ws.state.pending_language_save.is_some()
    {
        ws.state.cancel_pending_language_save();
        ws.state.pending_lifecycle_action = None;
    }
    if closed_dialog == ActiveDialog::ExportLossPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::ExportLossPrompt
    {
        ws.state.cancel_pending_export_loss();
        ws.state.pending_lifecycle_action = None;
    }
    if closed_dialog == ActiveDialog::EditionAction {
        ws.pending_edition_panel_callback = None;
    }
    if closed_dialog == ActiveDialog::MergeDocuments {
        ws.dialog_host.merge_browse_target = None;
    }
    if closed_dialog == ActiveDialog::Language {
        ws.dialog_host.language.pending_template_switch = None;
    }
    if closed_dialog == ActiveDialog::MasterApplyTemplate {
        ws.dialog_host.pending_return_to_master_dialog = false;
        ws.dialog_host.master_apply_template.return_to_master_dialog = false;
    }
    if closed_dialog == ActiveDialog::OnboardingWizard && !ws.dialog_host.onboarding.applied {
        let committed = onboarding_dialog::OnboardingWizardDialogState::finalize_skip(
            ws.state.chrome.feature_visibility,
        );
        onboarding_dialog::commit_onboarding_visibility(ws, committed);
    }
    if closed_dialog == ActiveDialog::UpdateCheck {
        ws.dialog_host.update.cancel_active_download();
    }
}

pub(super) fn cleanup_closed_dialog(
    ws: &mut AppWorkspaceView,
    closed_dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    cancel_pending_prompt_state_for_dialog(ws, closed_dialog, cx);
    if ws.state.chrome.active_dialog == closed_dialog {
        ws.state.chrome.active_dialog = ActiveDialog::None;
    }
    if ws.dialog_host.mounted_dialog == closed_dialog {
        ws.dialog_host.mounted_dialog = ActiveDialog::None;
    }
    if closed_dialog == ActiveDialog::Print {
        ws.dialog_host.release_print_preview();
    }
    if closed_dialog == ActiveDialog::SmartArt {
        ws.dialog_host.release_smartart_preview();
    }
    if closed_dialog == ActiveDialog::Equation {
        ws.dialog_host.release_equation_preview();
    }
    if closed_dialog == ActiveDialog::InsertBarcode {
        ws.dialog_host.release_barcode_preview();
    }
    if closed_dialog == ActiveDialog::ConvertToMasterDocument {
        ws.dialog_host.release_convert_master_previews();
    }
    if closed_dialog == ActiveDialog::EditionAction {
        ws.dialog_host.edition_action.stop_background_action();
        ws.dialog_host.edition_action.forget_thumbnails();
    }
    focus_after_modal_dialog_close(ws, window, cx);
    cx.notify();
    maybe_open_pending_startup_update(ws, closed_dialog, cx);
}

pub(super) fn maybe_open_pending_startup_update(
    ws: &mut AppWorkspaceView,
    closed_dialog: ActiveDialog,
    cx: &mut Context<AppWorkspaceView>,
) {
    if closed_dialog != ActiveDialog::UpdateCheck
        && ws.state.chrome.active_dialog == ActiveDialog::None
        && let Some(update) = ws.dialog_host.update.pending_startup_update.take()
    {
        ws.dialog_host.update.phase = update_dialog::UpdateDialogPhase::Available(update);
        ws.dialog_host.update.triggered_manually = false;
        run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
            view.open_dialog_for_kind(ActiveDialog::UpdateCheck, ws_win, ws_cx);
        });
    }
}

pub(in super::super) fn close_active_modal(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let closing_dialog = ws.dialog_host.mounted_dialog;
    if closing_dialog == ActiveDialog::RecoveryPrompt {
        ws.dialog_host.discard_candidate = None;
        ws.dialog_host.recovery_error = None;
    }
    ws.state.chrome.active_dialog = ActiveDialog::None;
    ws.dialog_host.release_print_preview();
    ws.dialog_host.release_smartart_preview();
    ws.dialog_host.release_equation_preview();
    ws.dialog_host.release_barcode_preview();
    ws.dialog_host.release_convert_master_previews();
    ws.dialog_host.edition_action.stop_background_action();
    ws.dialog_host.edition_action.forget_thumbnails();
    persist_and_close_dialog_window(ws, window, cx);
    focus_after_modal_dialog_close(ws, window, cx);
    cx.notify();
    maybe_open_pending_startup_update(ws, closing_dialog, cx);
}

pub(super) fn execute_dialog_command_batch(
    cmds: &[CommandRequest],
    mut run_one: impl FnMut(&CommandRequest) -> Result<bool, String>,
    mut on_dirty: impl FnMut(),
) -> Result<(), String> {
    let mut dirty_layout = false;
    let mut result = Ok(());
    for req in cmds {
        match run_one(req) {
            Ok(changed) => {
                if changed {
                    dirty_layout = true;
                }
            }
            Err(err) => {
                result = Err(err);
                break;
            }
        }
    }
    if dirty_layout {
        on_dirty();
    }
    result
}

pub(in super::super) fn apply_dialog_commands(
    ws: &mut AppWorkspaceView,
    cmds: &[CommandRequest],
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Result<(), String> {
    let mut dirty_layout = false;
    let result = execute_dialog_command_batch(
        cmds,
        |req| {
            let mut prepared = req.clone();
            if prepared.command.as_str() == "edit.paste"
                && !crate::ui::canvas::inject_os_clipboard_if_needed(ws, &mut prepared, cx)
            {
                return Err(ws
                    .state
                    .chrome
                    .last_status_banner
                    .clone()
                    .unwrap_or_else(|| "clipboard unavailable".to_owned()));
            }
            let out = ws
                .state
                .session
                .execute_command(prepared)
                .map_err(|e| e.to_string())?;
            Ok(out.changed)
        },
        || dirty_layout = true,
    );
    if dirty_layout {
        notify_workspace_document_mutated(ws, window, cx);
    }
    result
}
