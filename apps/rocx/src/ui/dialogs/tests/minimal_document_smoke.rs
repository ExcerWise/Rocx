use std::sync::Arc;

use rocx_commands::{
    EditorSession, PathSandbox, SessionConfig, SplitStrategy,
    assess_document_for_master_conversion_opt,
};
use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::{Locale, catalog};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, TemplateUpdateOutcome, WML_NS, write_zip_deterministic,
};

use super::super::compare_dialog::{
    CompareDialogState, MergeDialogState, SaveNamedVersionDialogState,
};
use super::super::compliance_dialog::ComplianceDialogState;
use super::super::convert_master_dialog::{
    ConvertToMasterDialogState, ConvertToMasterPromptDialogState, PreviewViewMode,
};
use super::super::formatting_dialogs::{
    BarcodeDialogState, BookmarkDialogState, BordersShadingDialogState, CaptionDialogState,
    CompressImageDialogState, ContentControlDialogState, ConvertTextTableDialogState,
    CrossReferenceDialogState, DropCapDialogState, EquationDialogState, FontDialogState,
    HyperlinkDialogState, ImageDialogState, ImageDialogTab, InsertCitationDialogState,
    InsertIndexDialogState, InsertShapeDialogState, InsertShapeSection, InsertTableDialogState,
    LineNumbersDialogState, ManageSourcesDialogState, MarkIndexEntryDialogState,
    MarkTocEntryDialogState, MasterDocumentDialogState, MediaOleDialogState, MediaOleTab,
    MultilevelListDialogState, PageBordersDialogState, PageSetupDialogState, ParagraphDialogState,
    ParagraphDialogTab, ShapePropertiesDialogState, SmartArtDialogState, SplitCellDialogState,
    TableFormulaDialogState, TableOfFiguresDialogState, TablePropertiesDialogState,
    TableSortDialogState, WatermarkDialogState,
};
use super::super::languages_overview_dialog::LanguagesOverviewDialogState;
use super::super::master_template_dialog::MasterApplyTemplateDialogState;
use super::super::multi_open_dialog::MultiOpenPromptDialogState;
use super::super::onboarding_dialog::OnboardingWizardDialogState;
use super::super::print_dialog::PrintDialogState;
use super::super::privacy_dialogs::{PrivacyInspectorDialogState, RedactionDialogState};
use super::super::proofing_templates::{
    AboutDialogState, HyphenationDialogState, LanguageDialogState, SpellingDialogState,
    TemplatesDialogState, ThesaurusDialogState,
};
use super::super::protect_dialog::ProtectDocumentDialogState;
use super::super::shell_dialogs::{
    BatchExportDialogState, DocumentPropertiesDialogState, GoToDialogState,
    ImportNoticesDialogState, InsertSymbolDialogState, SettingsDialogState,
};
use super::super::style_dialogs::{
    ManageStylesDialogState, ModifyStyleDialogState, NewStyleDialogState, TableStyleDialogState,
};
use super::super::{
    DialogHost, prepare_find_replace_state_on_open, prepare_paste_special_state_on_open,
};
use super::dialog_titles_validation::all_dialogs;
use crate::profile::{DesktopSettings, ProfilePaths};
use crate::state::{ActiveDialog, DocumentWindowState};
use crate::ui::object_navigator::collect_object_navigator;

pub(super) fn build_single_heading_package() -> OoxmlPackage {
    let body =
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter 1</w:t></w:r></w:p>"#;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
        </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("build single-heading zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse single-heading pkg")
        .0
}

fn make_confined_config(root: &std::path::Path) -> SessionConfig {
    SessionConfig {
        discovery_mode: DiscoveryMode::BundledOnly,
        sandbox: PathSandbox::confined(vec![root.to_path_buf()], vec![root.to_path_buf()]),
        ..SessionConfig::default()
    }
}

fn make_window_state(session: EditorSession, root: &std::path::Path) -> DocumentWindowState {
    DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(root.join("profile")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
}

pub(super) fn populate_dialog_host_for_dialog(
    state: &mut DocumentWindowState,
    host: &mut DialogHost,
    kind: ActiveDialog,
) {
    // Exhaustive match ensures every future ActiveDialog variant gets a smoke-test decision.
    match kind {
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
        | ActiveDialog::Watermark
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
        | ActiveDialog::MasterDocument => populate_formatting_and_insert_state(state, host, kind),
        ActiveDialog::NewStyle
        | ActiveDialog::ModifyStyle
        | ActiveDialog::ManageStyles
        | ActiveDialog::TableStyle
        | ActiveDialog::Spelling
        | ActiveDialog::Compliance
        | ActiveDialog::ComplianceCorrect
        | ActiveDialog::LanguagesOverview
        | ActiveDialog::Thesaurus
        | ActiveDialog::Hyphenation
        | ActiveDialog::Language => populate_proofing_and_style_state(state, host, kind),
        ActiveDialog::None
        | ActiveDialog::FindReplace { .. }
        | ActiveDialog::WordCount
        | ActiveDialog::ProtectDocument
        | ActiveDialog::Settings
        | ActiveDialog::InsertSymbol
        | ActiveDialog::GoTo
        | ActiveDialog::DocumentProperties
        | ActiveDialog::BatchExport
        | ActiveDialog::Print
        | ActiveDialog::CompareDocuments
        | ActiveDialog::MergeDocuments
        | ActiveDialog::PrivacyInspector
        | ActiveDialog::ExportRedactedPdf
        | ActiveDialog::SaveNamedVersion
        | ActiveDialog::PasteSpecial
        | ActiveDialog::ImportNotices
        | ActiveDialog::FontViewer
        | ActiveDialog::MailMerge
        | ActiveDialog::ZoteroCitation
        | ActiveDialog::ZoteroPrefs
        | ActiveDialog::ZoteroUnlinkConfirm
        | ActiveDialog::About
        | ActiveDialog::OnboardingWizard
        | ActiveDialog::UpdateCheck
        | ActiveDialog::RecoveryPrompt
        | ActiveDialog::UnsavedChangesPrompt
        | ActiveDialog::MarkdownSaveLossPrompt
        | ActiveDialog::OdtSaveLossPrompt
        | ActiveDialog::ExportLossPrompt
        | ActiveDialog::ConvertToMasterPrompt
        | ActiveDialog::ConvertToMasterDocument
        | ActiveDialog::MultiOpenPrompt
        | ActiveDialog::MasterApplyTemplate
        | ActiveDialog::ColorPicker
        | ActiveDialog::EditionAction
        | ActiveDialog::LibraryBatchRename
        | ActiveDialog::RenameWorkspace => populate_shell_and_workflow_state(state, host, kind),
    }
}

fn populate_formatting_and_insert_state(
    state: &mut DocumentWindowState,
    host: &mut DialogHost,
    kind: ActiveDialog,
) {
    let sys = state.measurement_system;
    match kind {
        ActiveDialog::Font => {
            let mut st = FontDialogState::from_session(&state.session);
            st.refresh_capabilities(&mut state.session);
            host.font = st;
        }
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            let mut st = ParagraphDialogState::from_session_with_system(&state.session, sys);
            if kind == ActiveDialog::Tabs {
                st.active_tab = ParagraphDialogTab::Tabs;
            }
            host.paragraph = st;
        }
        ActiveDialog::BordersAndShading => {
            host.borders = BordersShadingDialogState::from_session(&state.session);
        }
        ActiveDialog::PageBorders => {
            host.page_borders = PageBordersDialogState::from_session(&state.session);
        }
        ActiveDialog::PageSetup => {
            host.page_setup = PageSetupDialogState::from_session_with_system(&state.session, sys);
        }
        ActiveDialog::TableProperties => {
            host.table_props =
                TablePropertiesDialogState::from_session_with_system(&state.session, sys);
        }
        ActiveDialog::InsertTable => {
            host.insert_table = InsertTableDialogState::from_system(sys);
        }
        ActiveDialog::SplitCell => host.split_cell = SplitCellDialogState::default(),
        ActiveDialog::TableFormula => {
            host.table_formula = TableFormulaDialogState::from_session(&state.session);
        }
        ActiveDialog::TableSort => {
            host.table_sort = TableSortDialogState::from_session(&state.session);
        }
        ActiveDialog::ConvertTextTable { table_to_text } => {
            host.convert_text_table =
                ConvertTextTableDialogState::from_session(&state.session, table_to_text);
        }
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => populate_image_state(state, host, kind),
        ActiveDialog::CompressImage => {
            host.compress_image = CompressImageDialogState::from_session(&state.session);
        }
        ActiveDialog::InsertShape => {
            host.insert_shape = InsertShapeDialogState {
                active_section: InsertShapeSection::default_for_recent(
                    !state.settings.recent_shapes.is_empty(),
                ),
                ..InsertShapeDialogState::default()
            };
        }
        ActiveDialog::ShapeProperties => {
            host.shape_properties = ShapePropertiesDialogState::from_session(&state.session);
        }
        ActiveDialog::SmartArt => {
            host.smart_art = SmartArtDialogState::from_session(&state.session);
        }
        ActiveDialog::InsertBarcode => {
            host.barcode = BarcodeDialogState::from_session_with_system(&state.session, sys);
        }
        ActiveDialog::InsertMediaOle => {
            host.media_ole =
                MediaOleDialogState::from_session(&state.session, MediaOleTab::default());
        }
        ActiveDialog::ContentControl => {
            host.content_control = ContentControlDialogState::from_session(&state.session, None);
        }
        ActiveDialog::Hyperlink => {
            host.hyperlink = HyperlinkDialogState::from_session(&state.session);
        }
        ActiveDialog::Bookmark => {
            host.bookmark = BookmarkDialogState::from_session(&state.session);
        }
        ActiveDialog::Equation => {
            host.equation = EquationDialogState::from_session(&mut state.session, None, None);
        }
        ActiveDialog::Watermark => host.watermark = WatermarkDialogState::default(),
        ActiveDialog::DropCap => {
            host.drop_cap = DropCapDialogState::from_session(&state.session);
        }
        ActiveDialog::LineNumbers => {
            host.line_numbers = LineNumbersDialogState::from_session(&state.session);
        }
        ActiveDialog::MultilevelList => {
            host.multilevel_list = MultilevelListDialogState::from_session(&state.session);
        }
        ActiveDialog::Caption => {
            host.caption = CaptionDialogState::from_session(&mut state.session);
        }
        ActiveDialog::TableOfFigures => {
            host.table_of_figures = TableOfFiguresDialogState::from_session(&mut state.session);
        }
        ActiveDialog::CrossReference => {
            host.cross_reference = CrossReferenceDialogState::from_session(&mut state.session);
        }
        ActiveDialog::MarkIndexEntry => {
            host.mark_index_entry = MarkIndexEntryDialogState::from_session(&state.session);
        }
        ActiveDialog::MarkTocEntry => {
            host.mark_toc_entry = MarkTocEntryDialogState::from_session(&state.session);
        }
        ActiveDialog::InsertIndex => {
            host.insert_index = InsertIndexDialogState::from_session(&mut state.session);
        }
        ActiveDialog::ManageSources => {
            host.manage_sources = ManageSourcesDialogState::from_session(&state.session);
        }
        ActiveDialog::InsertCitation => {
            host.insert_citation = InsertCitationDialogState::from_session(&mut state.session);
        }
        ActiveDialog::MasterDocument => {
            host.master_document = MasterDocumentDialogState::from_session(&state.session);
        }
        _ => {}
    }
}

fn populate_image_state(state: &DocumentWindowState, host: &mut DialogHost, kind: ActiveDialog) {
    let mut st =
        ImageDialogState::from_session_with_system(&state.session, state.measurement_system);
    if kind == ActiveDialog::ShapeResize {
        st.is_shape = true;
    }
    st.tab = if st.is_shape {
        ImageDialogTab::SizeAndWrap
    } else {
        match kind {
            ActiveDialog::ImageCrop => ImageDialogTab::Crop,
            ActiveDialog::ImageProperties => ImageDialogTab::Metadata,
            _ => ImageDialogTab::SizeAndWrap,
        }
    };
    host.image = st;
}

fn populate_proofing_and_style_state(
    state: &mut DocumentWindowState,
    host: &mut DialogHost,
    kind: ActiveDialog,
) {
    match kind {
        ActiveDialog::NewStyle => {
            host.new_style = NewStyleDialogState::from_session(&state.session);
        }
        ActiveDialog::ModifyStyle => {
            host.modify_style = ModifyStyleDialogState::from_session(&state.session, None);
        }
        ActiveDialog::ManageStyles => {
            host.manage_styles = ManageStylesDialogState::from_session(&state.session);
            host.templates = TemplatesDialogState::from_session(&state.session, &state.profile);
        }
        ActiveDialog::TableStyle => {
            host.table_style = TableStyleDialogState::from_session(&state.session, None);
        }
        ActiveDialog::Spelling => {
            host.spelling = SpellingDialogState::from_session(&mut state.session);
        }
        ActiveDialog::Compliance => {
            host.compliance = ComplianceDialogState::from_session(&mut state.session);
        }
        ActiveDialog::ComplianceCorrect => {
            host.compliance_correct.replacement_text.clear();
        }
        ActiveDialog::LanguagesOverview => {
            host.languages_overview =
                LanguagesOverviewDialogState::from_session(&mut state.session);
        }
        ActiveDialog::Thesaurus => {
            host.thesaurus = ThesaurusDialogState::from_session(&mut state.session);
        }
        ActiveDialog::Hyphenation => {
            host.hyphenation = HyphenationDialogState::from_session(&state.session);
        }
        ActiveDialog::Language => {
            host.language = LanguageDialogState::from_session(&state.session);
        }
        _ => {}
    }
}

fn populate_shell_and_workflow_state(
    state: &mut DocumentWindowState,
    host: &mut DialogHost,
    kind: ActiveDialog,
) {
    let cat = catalog(state.session.locale());
    match kind {
        ActiveDialog::FindReplace { replace } => {
            prepare_find_replace_state_on_open(host, replace, &state.session);
        }
        ActiveDialog::WordCount => host.word_count.open_from_session(&mut state.session),
        ActiveDialog::ProtectDocument => {
            host.protect_document = ProtectDocumentDialogState::from_session(&state.session);
        }
        ActiveDialog::Settings => host.settings = SettingsDialogState::from_state(state),
        ActiveDialog::InsertSymbol => {
            host.insert_symbol = InsertSymbolDialogState::from_settings(&state.settings);
        }
        ActiveDialog::GoTo => {
            let mut st = GoToDialogState::prepare_from_session(
                &state.session,
                &host.go_to_last_values,
                host.go_to_last_target,
            );
            let layout = state.session.cached_layout().cloned();
            let nav = collect_object_navigator(&mut state.session, layout.as_deref());
            st.populate_from_navigator(&nav);
            host.go_to = st;
        }
        ActiveDialog::DocumentProperties => {
            host.document_properties =
                DocumentPropertiesDialogState::from_session(&mut state.session);
        }
        ActiveDialog::BatchExport => {
            host.batch_export = BatchExportDialogState::from_session(&state.session);
        }
        ActiveDialog::Print => {
            let next = PrintDialogState::from_session_with_system(
                &mut state.session,
                state.measurement_system,
                cat,
            );
            host.replace_print_state(next);
        }
        ActiveDialog::CompareDocuments => {
            host.compare = CompareDialogState::from_session(&state.session);
        }
        ActiveDialog::MergeDocuments => {
            host.merge = MergeDialogState::from_session(&state.session);
        }
        ActiveDialog::PrivacyInspector => {
            host.privacy = PrivacyInspectorDialogState::from_session(&state.session);
        }
        ActiveDialog::ExportRedactedPdf => {
            host.redaction = RedactionDialogState::from_session(
                &state.session,
                state.chrome.show_redaction_preview,
            );
        }
        ActiveDialog::SaveNamedVersion => {
            host.save_named_version = SaveNamedVersionDialogState::default();
        }
        ActiveDialog::PasteSpecial => prepare_paste_special_state_on_open(host, &state.settings),
        ActiveDialog::ImportNotices => {
            host.import_notices = ImportNoticesDialogState::from_session(&state.session);
        }
        ActiveDialog::FontViewer => host.font_viewer.prepare_on_open(&[], cat),
        ActiveDialog::MailMerge => host.mail_merge.sync_from_session(&mut state.session),
        ActiveDialog::ZoteroPrefs => {
            let cfg = state.session.zotero_config().clone();
            let pdir = state.session.zotero_profile_dir();
            let registry = rocx_zotero::CslStyleRegistry::from_config(&cfg, pdir);
            host.zotero.styles = registry.list_available_styles();
        }
        ActiveDialog::About => {
            host.about = AboutDialogState {
                edition_lines: state.edition_hooks.about_info_lines(&state.profile),
                license_prompt: state.edition_hooks.about_license_prompt(&state.profile),
                ..AboutDialogState::default()
            };
        }
        ActiveDialog::OnboardingWizard => {
            host.onboarding = OnboardingWizardDialogState::from_visibility(
                state.chrome.feature_visibility,
                state.session.locale(),
                !state.chrome.feature_visibility.onboarding_completed,
            );
        }
        ActiveDialog::MasterApplyTemplate => {
            host.master_apply_template = MasterApplyTemplateDialogState::from_session_and_profile(
                &state.session,
                &state.profile,
            );
        }
        ActiveDialog::ConvertToMasterPrompt => {
            let layout = state.session.cached_layout().cloned();
            let assessment = assess_document_for_master_conversion_opt(
                state.session.package(),
                layout.as_deref(),
            );
            host.convert_master_prompt =
                ConvertToMasterPromptDialogState::from_assessment(&assessment);
        }
        ActiveDialog::ConvertToMasterDocument => {
            host.convert_master = ConvertToMasterDialogState::from_session(&state.session);
        }
        ActiveDialog::MultiOpenPrompt => {
            host.multi_open_prompt = MultiOpenPromptDialogState::from_paths(Vec::new());
        }
        ActiveDialog::ZoteroCitation
        | ActiveDialog::ZoteroUnlinkConfirm
        | ActiveDialog::None
        | ActiveDialog::UpdateCheck
        | ActiveDialog::RecoveryPrompt
        | ActiveDialog::UnsavedChangesPrompt
        | ActiveDialog::MarkdownSaveLossPrompt
        | ActiveDialog::OdtSaveLossPrompt
        | ActiveDialog::ExportLossPrompt
        | ActiveDialog::ColorPicker
        | ActiveDialog::EditionAction
        | ActiveDialog::LibraryBatchRename
        | ActiveDialog::RenameWorkspace => {}
        _ => {}
    }
}

fn exercise_convert_master_boundaries(
    state: &mut ConvertToMasterDialogState,
    layout_pages: Option<usize>,
) {
    let cat = catalog(Locale::En);
    for strategy in [
        SplitStrategy::Heading1,
        SplitStrategy::Heading2,
        SplitStrategy::Heading3,
        SplitStrategy::Sections,
        SplitStrategy::PageInterval(1),
        SplitStrategy::Custom,
    ] {
        state.select_strategy(strategy);
        for mode in [PreviewViewMode::AllPages, PreviewViewMode::SplitBoundaries] {
            state.view_mode = mode;
            let _ = state.selected_boundary_pages();
            let wanted = state.wanted_thumbnail_pages();
            if let Some(total) = layout_pages {
                assert!(wanted.iter().all(|&p| p < total), "thumbnail out of bounds");
            } else {
                assert!(wanted.is_empty());
            }
            let _ = state.subdoc_page_range(0);
            let _ = state.front_matter_page_range();
            let _ = state.split_index_for_page(0);
        }
    }
    let _ = state.toggle_split_at_page(0, cat);
    state.remove_split(0);
    let _ = state.selected_boundary_pages();
    let _ = state.wanted_thumbnail_pages();
}

#[test]
fn all_dialog_states_initialize_without_panicking_on_minimal_documents() {
    let root = tempfile::tempdir().expect("tempdir");
    let cfg = make_confined_config(root.path());

    let blank_no_layout = EditorSession::new_blank(cfg.clone()).expect("blank");
    assert!(blank_no_layout.cached_layout().is_none());

    let mut blank_with_layout = EditorSession::new_blank(cfg.clone()).expect("blank");
    assert_eq!(
        blank_with_layout
            .ensure_layout()
            .expect("layout")
            .pages
            .len(),
        1
    );

    let mut single_heading = EditorSession::from_package(build_single_heading_package(), None, cfg)
        .expect("single heading");
    assert_eq!(
        single_heading.ensure_layout().expect("layout").pages.len(),
        1
    );
    let heading_cm = ConvertToMasterDialogState::from_session(&single_heading);
    assert_eq!(
        heading_cm.splits.first().map(|s| s.page_index),
        Some(0),
        "single-heading fixture must exercise page_index == 0"
    );

    let kinds = all_dialogs();
    for (label, session) in [
        ("blank_no_layout", blank_no_layout),
        ("blank_with_layout", blank_with_layout),
        ("single_heading_1page", single_heading),
    ] {
        let mut state = make_window_state(session, root.path());
        let mut host = DialogHost::default();
        let revision = state.session.store().revision();
        for &kind in &kinds {
            populate_dialog_host_for_dialog(&mut state, &mut host, kind);
            assert_eq!(
                state.session.store().revision(),
                revision,
                "dialog state init mutated document for {label} / {kind:?}"
            );
        }
    }
}

#[test]
fn convert_master_dialog_state_survives_blank_and_single_page_boundaries() {
    let root = tempfile::tempdir().expect("tempdir");
    let cfg = make_confined_config(root.path());
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));

    let mut blank_no_layout = ConvertToMasterDialogState::from_parts(
        Arc::new(OoxmlPackage::new_blank()),
        None,
        Arc::clone(&fonts),
        None,
        false,
        false,
    );
    exercise_convert_master_boundaries(&mut blank_no_layout, None);

    let mut blank_session = EditorSession::new_blank(cfg.clone()).expect("blank");
    let blank_layout = Arc::new(blank_session.ensure_layout().expect("layout").clone());
    let mut blank_with_layout = ConvertToMasterDialogState::from_parts(
        Arc::new(OoxmlPackage::new_blank()),
        Some(Arc::clone(&blank_layout)),
        Arc::clone(&fonts),
        None,
        false,
        false,
    );
    exercise_convert_master_boundaries(&mut blank_with_layout, Some(blank_layout.pages.len()));

    let mut heading_session =
        EditorSession::from_package(build_single_heading_package(), None, cfg)
            .expect("single heading");
    let heading_layout = Arc::new(heading_session.ensure_layout().expect("layout").clone());
    assert_eq!(heading_layout.pages.len(), 1);
    let mut heading_state = ConvertToMasterDialogState::from_session(&heading_session);
    assert_eq!(
        heading_state.splits.first().map(|s| s.page_index),
        Some(0),
        "single-heading fixture must exercise page_index == 0"
    );
    assert_eq!(heading_state.selected_boundary_pages(), Some((None, 0)));
    exercise_convert_master_boundaries(&mut heading_state, Some(heading_layout.pages.len()));
}
