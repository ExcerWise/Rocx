use rocx_commands::{EditorSession, SessionConfig};
use rocx_i18n::{Locale, catalog};

use super::{FontViewerDialogState, collect_system_fonts};

#[test]
fn collect_system_fonts_deduplicates_trims_and_sorts_case_insensitively() {
    let raw = vec![
        String::new(),
        "   ".to_owned(),
        "Times New Roman".to_owned(),
        "arial".to_owned(),
        "  Arial ".to_owned(),
        "Courier New".to_owned(),
        "calibri".to_owned(),
    ];
    assert_eq!(
        collect_system_fonts(&raw),
        vec![
            "arial".to_owned(),
            "calibri".to_owned(),
            "Courier New".to_owned(),
            "Times New Roman".to_owned(),
        ]
    );
}

#[test]
fn font_viewer_prepare_selection_and_new_style_prefill_work_cleanly() {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let sys = vec!["Georgia".to_owned(), "Arial".to_owned()];

    for loc in Locale::ALL {
        let mut st = FontViewerDialogState::default();
        let c = catalog(loc);
        st.prepare_on_open(&sys, c);
        assert!(!st.sample_text.is_empty() && !st.sample_text.contains("??"));
        assert_eq!(st.effective_sample_text(c), st.sample_text);
    }

    let cat_en = catalog(Locale::En);
    let mut st = FontViewerDialogState::default();
    st.prepare_on_open(&sys, cat_en);
    assert_eq!(
        st.fonts.as_ref(),
        &["Arial".to_owned(), "Georgia".to_owned()]
    );
    assert!(!st.can_create_style());
    assert!(st.build_new_style_state(&session).is_none());

    st.select_font("Georgia".to_owned());
    assert!(st.can_create_style());
    let new_st = st
        .build_new_style_state(&session)
        .expect("new style prefill");
    assert_eq!(new_st.font_family, "Georgia");
    let cmd = new_st.to_command(cat_en).expect("valid style.create cmd");
    assert_eq!(cmd.params["rPr"][0]["attributes"]["ascii"], "Georgia");

    st.sample_text = "Custom pangram".to_owned();
    st.prepare_on_open(&sys, cat_en);
    assert_eq!(st.sample_text, "Custom pangram");
    assert!(!st.can_create_style());
    assert!(st.selected_font.is_none());
}
