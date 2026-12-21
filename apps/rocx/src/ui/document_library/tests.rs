use std::path::PathBuf;

use rocx_commands::{EditorSession, SessionConfig};
use rocx_i18n::{Locale, catalog};

use super::{
    format_content_search_percent_label, format_content_search_progress_label,
    resolve_library_context_menu_spec,
};
use crate::document_library::DocumentLibraryState;
use crate::feature_groups::FeatureGroup;
use crate::profile::{DesktopSettings, ProfilePaths};
use crate::state::DocumentWindowState;

#[test]
fn drag_scrolls_only_near_edges_inside_the_grid() {
    use super::drag_scroll_step;
    assert_eq!(drag_scroll_step(5.0, 100.0), -drag_scroll_step(95.0, 100.0));
    assert!(drag_scroll_step(5.0, 100.0) > 0.0);
    for y in [-1.0, 50.0, 101.0] {
        assert_eq!(drag_scroll_step(y, 100.0), 0.0);
    }
}

fn test_state() -> DocumentWindowState {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx_doc_lib_ui_test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
}

#[test]
fn virtual_rows_cover_each_document_once_and_reflow_on_resize() {
    use super::{DocumentPreviewSize, LibraryLayout, LibraryRow};
    use crate::document_library::{
        ScannedLibraryRoot, ScannedSubfolder, build_document_library_model,
    };
    use std::rc::Rc;
    let root = ScannedLibraryRoot {
        root_path: "books".into(),
        unavailable: false,
        direct_documents: vec!["books/root.txt".into()],
        subfolders: vec![ScannedSubfolder {
            relative_label: "notes".into(),
            folder_path: "books/notes".into(),
            depth: 1,
            total_documents: 2050,
            documents: (0..2050)
                .map(|i| PathBuf::from(format!("books/notes/{i}.txt")))
                .collect(),
        }],
        document_meta: Default::default(),
    };
    let model = Rc::new(build_document_library_model(
        &[root],
        &Default::default(),
        &Default::default(),
        None,
    ));
    assert_eq!(model.sections[0].total_unfiltered_docs, 2051);
    assert_eq!(model.sections[0].subsections[0].total_unfiltered_docs, 2050);
    let mut cache = None;
    let mut layout = |width| {
        LibraryLayout::resolve(
            &mut cache,
            model.clone(),
            DocumentPreviewSize::Medium,
            width,
        )
    };
    let wide = layout(1200.);
    assert!(Rc::ptr_eq(&wide, &layout(1200.)));
    assert_eq!(wide.sizes.len(), wide.rows.len());
    let narrow = layout(300.);
    assert!(wide.rows.len() < narrow.rows.len());
    assert_eq!(narrow.rows.len(), 2053);
    for grid in [wide, narrow] {
        let mut cursor = 0;
        for row in &grid.rows {
            if let LibraryRow::Cards(paths, _) = row {
                assert_eq!(paths.start, cursor);
                cursor = paths.end;
            }
        }
        assert_eq!(cursor, model.visible_paths_order.len());
    }
}

#[test]
fn context_menu_spec_controls_create_master_and_hide_show_visibility() {
    let mut state = test_state();
    state
        .chrome
        .feature_visibility
        .set_enabled(FeatureGroup::LargeDocuments, true);

    let a = PathBuf::from("C:\\Docs\\a.docx");
    let b = PathBuf::from("C:\\Docs\\b.docx");
    let c = PathBuf::from("C:\\Docs\\notes.md");
    state
        .settings
        .document_library
        .hidden_documents
        .push(b.clone());

    // Single visible selection: no Create Master Document, Hide only.
    state.chrome.document_library.select_single(a.clone());
    let single_vis = resolve_library_context_menu_spec(&state, &a);
    assert_eq!(single_vis.targets, vec![a.clone()]);
    assert!(!single_vis.show_create_master);
    assert!(single_vis.show_hide);
    assert!(!single_vis.show_unhide);

    // Right-clicking an unselected hidden item resolves to that item: Show only.
    let single_hid = resolve_library_context_menu_spec(&state, &b);
    assert_eq!(single_hid.targets, vec![b.clone()]);
    assert!(!single_hid.show_create_master);
    assert!(!single_hid.show_hide);
    assert!(single_hid.show_unhide);

    // Multi-selection with mixed visibility + .docx: shows Create Master Document + Hide + Show.
    state.chrome.document_library.selected_paths = vec![a.clone(), b.clone()];
    let multi = resolve_library_context_menu_spec(&state, &a);
    assert!(multi.show_create_master);
    assert!(multi.enable_create_master);
    assert!(multi.show_hide);
    assert!(multi.show_unhide);

    // Multi-selection with no .docx files shows Create Master Document disabled.
    let d = PathBuf::from("C:\\Docs\\readme.txt");
    state.chrome.document_library.selected_paths = vec![c.clone(), d];
    let no_docx = resolve_library_context_menu_spec(&state, &c);
    assert!(no_docx.show_create_master);
    assert!(!no_docx.enable_create_master);
}

#[test]
fn content_search_progress_label_and_percent_formatting() {
    let cat_en = catalog(Locale::En);
    let mut state = DocumentLibraryState::default();
    assert_eq!(
        format_content_search_progress_label(cat_en, &state),
        "Searching contents…"
    );
    assert_eq!(format_content_search_percent_label(&state), None);

    state.begin_content_search(12);
    assert_eq!(
        format_content_search_progress_label(cat_en, &state),
        "Searching contents… 0 / 12"
    );
    assert_eq!(
        format_content_search_percent_label(&state).as_deref(),
        Some("0%")
    );

    state.update_content_search_progress(3, 12);
    assert_eq!(
        format_content_search_progress_label(cat_en, &state),
        "Searching contents… 3 / 12"
    );
    assert_eq!(
        format_content_search_percent_label(&state).as_deref(),
        Some("25%")
    );

    state.update_content_search_progress(12, 12);
    assert_eq!(
        format_content_search_percent_label(&state).as_deref(),
        Some("100%")
    );

    let cat_de = catalog(Locale::De);
    state.update_content_search_progress(4, 8);
    assert_eq!(
        format_content_search_progress_label(cat_de, &state),
        "Inhalte werden durchsucht… 4 / 8"
    );
}
