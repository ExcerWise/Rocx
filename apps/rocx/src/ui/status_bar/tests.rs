use std::sync::Arc;

#[test]
fn status_bar_uses_physical_resolution_independent_of_orientation() {
    use super::above_full_hd;
    assert!(!above_full_hd(1920.0, 1080.0, 1.0));
    assert!(!above_full_hd(720.0, 1280.0, 1.5));
    assert!(!above_full_hd(1366.0, 768.0, 1.0));
    assert!(above_full_hd(1920.0, 1080.0, 2.0));
    assert!(above_full_hd(1440.0, 2560.0, 1.0));
    assert!(above_full_hd(2560.0, 1080.0, 1.0));
    assert!(!above_full_hd(2560.0, 1440.0, f32::NAN));
}

use rocx_commands::{ChromeMode, CommandRequest, EditorSession, SessionConfig, execute_slot};
use rocx_contracts::{CommandId, DocumentViewMode, PageSpreadMode, ResourceLimits};
use rocx_i18n::Locale;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, TemplateUpdateOutcome, WarningCollector,
    build_ooxml_part, embedded_default_normal_dotx, ensure_part, new_document_from_template,
    read_xml_bounded,
};
use serde_json::json;

use crate::profile::{DesktopSettings, ProfilePaths};
use crate::state::DocumentWindowState;

use super::{CaretFormattingCache, StatusBarModel, resolve_caret_formatting};

#[test]
fn status_bar_model_formats_page_word_selection_language_chrome_mode_and_zoom_percentage() {
    let tpl = embedded_default_normal_dotx();
    let pkg = new_document_from_template(&tpl, None, false).expect("doc");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello world from desktop" }),
        ))
        .expect("insert text");
    execute_slot(&mut session, "view.zoom", Some(json!(1.25))).expect("zoom 125%");
    let words = rocx_commands::compute_word_count(&session);

    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-status-bar-test"));
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let caret_fmt = resolve_caret_formatting(&state.session);
    let model = StatusBarModel::from_state(&state, &words, &caret_fmt, 2, 5);
    assert_eq!(model.page_label, "2 of 5");
    assert!(model.word_count_words >= 4);
    assert!(model.word_count_label.contains("4"));
    assert!(!model.language_label.is_empty());
    assert_eq!(model.chrome_mode, ChromeMode::ModernRibbon);
    assert!(!model.chrome_mode_label.is_empty());
    assert_eq!(model.zoom_pct, 125);
    assert_eq!(model.zoom_label, "125%");

    let mut min_state = state;
    execute_slot(&mut min_state.session, "view.zoom", Some(json!(0.20))).expect("zoom 20%");
    let min_model = StatusBarModel::from_state(&min_state, &words, &caret_fmt, 1, 5);
    assert_eq!(min_model.zoom_pct, 20);
    assert_eq!(min_model.zoom_label, "20%");

    execute_slot(&mut min_state.session, "view.zoom", Some(json!(6.0))).expect("zoom 600%");
    let max_model = StatusBarModel::from_state(&min_state, &words, &caret_fmt, 1, 5);
    assert_eq!(max_model.zoom_pct, 600);
    assert_eq!(max_model.zoom_label, "600%");
}

#[test]
fn status_bar_model_displays_selection_words_and_all_locales_without_missing_keys() {
    for loc in Locale::ALL {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        execute_slot(&mut session, "view.setLocale", Some(json!(loc.bcp47_tag()))).expect("locale");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "One two three" }),
            ))
            .expect("text");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.selectAll").unwrap(),
                json!({}),
            ))
            .expect("selectAll");
        let words = rocx_commands::compute_word_count(&session);
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-status-bar-i18n"));
        let state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let caret_fmt = resolve_caret_formatting(&state.session);
        let model = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
        assert!(model.has_selection);
        assert_eq!(model.selection_words, 3);
        assert!(!model.page_label.starts_with("??"));
        assert!(!model.word_count_label.starts_with("??"));
        assert!(!model.chrome_mode_label.starts_with("??"));
        assert!(!model.zoom_aria_label.starts_with("??"));
    }
}

#[test]
fn caret_formatting_cache_reuses_cascade_across_caret_moves_and_pending_props() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello world" }),
        ))
        .expect("insert");

    let mut cache = CaretFormattingCache::default();
    let (cascade_ptr_1, _) = {
        let (cascade, fmt) = cache.sync(&session);
        assert!(!fmt.run_style.is_bold());
        (Arc::as_ptr(cascade), fmt.font_family.clone())
    };
    assert_eq!(cache.counts(), (1, 1));

    // Repeated sync at unchanged revision/caret/pending must not rebuild cascade or re-resolve.
    {
        let (cascade, _) = cache.sync(&session);
        assert_eq!(Arc::as_ptr(cascade), cascade_ptr_1);
    }
    assert_eq!(cache.counts(), (1, 1));

    // Toggling collapsed pending_run_props updates CaretResolvedFormatting without rebuilding StyleCascade.
    execute_slot(&mut session, "text.bold", Some(json!(true))).expect("pending bold");
    execute_slot(&mut session, "font.family", Some(json!("Georgia"))).expect("pending font");
    execute_slot(&mut session, "font.size", Some(json!(18.0))).expect("pending size");
    {
        let (cascade, fmt) = cache.sync(&session);
        assert_eq!(Arc::as_ptr(cascade), cascade_ptr_1);
        assert!(fmt.run_style.is_bold());
        assert_eq!(fmt.font_family, "Georgia");
        assert!((fmt.font_size_pt - 18.0).abs() < 0.05);
    }
    assert_eq!(cache.counts(), (1, 2));

    // Moving caret clears pending_run_props and re-resolves using the same cached StyleCascade.
    session
        .move_caret(
            rocx_commands::CaretMoveUnit::Char,
            rocx_commands::CaretDirection::Left,
            false,
        )
        .expect("move left");
    {
        let (cascade, fmt) = cache.sync(&session);
        assert_eq!(Arc::as_ptr(cascade), cascade_ptr_1);
        assert!(!fmt.run_style.is_bold());
    }
    assert_eq!(cache.counts(), (1, 3));

    // Structural/content revision rebuilds StyleCascade once.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "!" }),
        ))
        .expect("edit");
    let _ = cache.sync(&session);
    assert_eq!(cache.counts(), (2, 4));
}

#[test]
fn resolve_caret_formatting_handles_nested_runs_and_empty_paragraph_mark_rpr() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut pkg = session.package().clone();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:hyperlink w:anchor="top">
                    <w:r>
                      <w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New"/><w:sz w:val="28"/><w:b/><w:lang w:val="de-DE"/></w:rPr>
                      <w:t>LinkText</w:t>
                    </w:r>
                  </w:hyperlink>
                </w:p>
                <w:p>
                  <w:pPr>
                    <w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/><w:sz w:val="32"/><w:i/><w:lang w:val="fr-FR"/></w:rPr>
                  </w:pPr>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(16);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    session = EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();

    let paras = session.store().body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 2);

    // Nested hyperlink run at offset 2 resolves Courier New, 14pt, bold, de-DE.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[0],
                utf16_offset: 2,
            },
        ))
        .unwrap();
    let nested_fmt = resolve_caret_formatting(&session);
    assert_eq!(nested_fmt.font_family, "Courier New");
    assert!((nested_fmt.font_size_pt - 14.0).abs() < 0.05);
    assert!(nested_fmt.run_style.is_bold());
    assert_eq!(nested_fmt.proofing_lang.as_deref(), Some("de-DE"));

    // Empty paragraph with pPr/rPr resolves Georgia, 16pt, italic, fr-FR.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let empty_fmt = resolve_caret_formatting(&session);
    assert_eq!(empty_fmt.font_family, "Georgia");
    assert!((empty_fmt.font_size_pt - 16.0).abs() < 0.05);
    assert!(empty_fmt.run_style.is_italic());
    assert_eq!(empty_fmt.proofing_lang.as_deref(), Some("fr-FR"));
}

#[test]
fn status_bar_model_tracks_track_revisions_indicator() {
    for loc in Locale::ALL {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        execute_slot(&mut session, "view.setLocale", Some(json!(loc.bcp47_tag()))).expect("locale");
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-status-track-test"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let words = rocx_commands::compute_word_count(&state.session);
        let caret_fmt = resolve_caret_formatting(&state.session);

        let off_model = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
        assert!(!off_model.track_revisions);
        assert!(!off_model.track_changes_label.trim().is_empty());
        assert!(!off_model.track_changes_label.starts_with("??"));

        execute_slot(
            &mut state.session,
            "review.track_changes",
            Some(json!(true)),
        )
        .expect("enable tracking");
        let on_model = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
        assert!(on_model.track_revisions);
        assert_eq!(on_model.track_changes_label, off_model.track_changes_label);

        execute_slot(
            &mut state.session,
            "review.track_changes",
            Some(json!(false)),
        )
        .expect("disable tracking");
        let off_again = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
        assert!(!off_again.track_revisions);
    }
}

#[test]
fn active_run_at_caret_and_cache_sync_invalidate_edges() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello" }),
        ))
        .unwrap();
    let pid = session.store().body().index().paragraphs()[0];
    let para = rocx_store::ops::find_element_in_part(session.package().main_part(), pid).unwrap();
    assert!(super::active_run_at_caret(para, 0).is_some());
    assert!(super::active_run_at_caret(para, 5).is_some());

    let mut cache = super::CaretFormattingCache::default();
    assert!(cache.formatting().is_none());
    let (_, first) = cache.sync(&session);
    assert_eq!(first.font_family, "Calibri");
    let first_sz = first.font_size_pt;
    let (_, second) = cache.sync(&session);
    assert_eq!(second.font_size_pt, first_sz);
    cache.invalidate();
    assert!(cache.formatting().is_none());
}

#[test]
fn status_bar_view_switcher_reflects_active_mode_and_spread() {
    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).expect("blank"),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx_status_view_test")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let words = rocx_commands::compute_word_count(&state.session);
    let caret_fmt = resolve_caret_formatting(&state.session);

    let initial = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
    assert_eq!(initial.view_mode, DocumentViewMode::PrintLayout);
    assert_eq!(initial.page_spread_mode, PageSpreadMode::SinglePage);

    execute_slot(&mut state.session, "view.webLayout", None).expect("switch to webLayout");
    execute_slot(&mut state.session, "view.multiPage", None).expect("switch to multiPage");

    let updated = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
    assert_eq!(updated.view_mode, DocumentViewMode::WebLayout);
    assert_eq!(updated.page_spread_mode, PageSpreadMode::MultiPage);

    execute_slot(&mut state.session, "view.readMode", None).expect("switch to readMode");
    execute_slot(&mut state.session, "view.bookView", None).expect("switch to bookView");

    let read_book = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
    assert_eq!(read_book.view_mode, DocumentViewMode::ReadMode);
    assert_eq!(read_book.page_spread_mode, PageSpreadMode::BookView);

    for (slot_id, expected_mode) in [
        ("view.draftView", DocumentViewMode::Draft),
        ("view.outlineView", DocumentViewMode::Outline),
        ("view.printPreview", DocumentViewMode::PrintPreview),
        ("view.printLayout", DocumentViewMode::PrintLayout),
    ] {
        execute_slot(&mut state.session, slot_id, None).expect("switch view mode");
        let model = StatusBarModel::from_state(&state, &words, &caret_fmt, 1, 1);
        assert_eq!(model.view_mode, expected_mode);
        assert!(!model.view_mode_label.trim().is_empty());
        assert!(!model.view_mode_label.starts_with("??"));
    }
}
