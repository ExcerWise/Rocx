use rocx_commands::{EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_i18n::{Locale, catalog};
use serde_json::json;

use super::{LanguagesOverviewDialogState, cmd_req};

#[test]
fn overview_lists_foreign_spans_jumps_and_fixes_one_or_all_to_main() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(cmd_req(
            "edit.insertText",
            json!({ "text": "Hello Bom dia Bonjour" }),
        ))
        .expect("insert text");
    let pid = session.selection().anchor().paragraph_id.0;
    session
        .execute_command(cmd_req(
            "proof.setRunLanguage",
            json!({ "paragraphId": pid, "start": 6, "end": 13, "lang": "pt-BR" }),
        ))
        .expect("tag pt-BR");
    session
        .execute_command(cmd_req(
            "proof.setRunLanguage",
            json!({ "paragraphId": pid, "start": 14, "end": 21, "lang": "fr-FR" }),
        ))
        .expect("tag fr-FR");

    let mut st = LanguagesOverviewDialogState::from_session(&mut session);
    assert_eq!(st.foreign_spans.len(), 2);
    assert_eq!(st.foreign_spans[0].short_tag, "BR");
    assert_eq!(st.foreign_spans[1].short_tag, "FR");

    st.jump_to_span(&mut session, &st.foreign_spans[0])
        .expect("jump to first foreign span");
    assert_eq!(session.selection().anchor().utf16_offset, 6);
    assert_eq!(session.selection().focus().utf16_offset, 13);

    let cat = catalog(Locale::En);
    let first = st.foreign_spans[0].clone();
    st.change_span_to_main(&mut session, &first, cat)
        .expect("change first span to main");
    assert_eq!(st.foreign_spans.len(), 1);
    assert_eq!(st.foreign_spans[0].language, "fr-FR");

    st.change_all_to_main(&mut session, cat)
        .expect("change all remaining to main");
    assert!(st.foreign_spans.is_empty());

    // Ensure command id usage stays valid across builds.
    let _ = CommandId::new("proof.listLanguageSpans").unwrap();
}

#[test]
fn language_filter_chips_filter_list_and_scope_change_all() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(cmd_req(
            "edit.insertText",
            json!({ "text": "Hello Bom dia Bonjour Oi" }),
        ))
        .expect("insert text");
    let pid = session.selection().anchor().paragraph_id.0;
    session
        .execute_command(cmd_req(
            "proof.setRunLanguage",
            json!({ "paragraphId": pid, "start": 6, "end": 13, "lang": "pt-BR" }),
        ))
        .expect("tag pt-BR 1");
    session
        .execute_command(cmd_req(
            "proof.setRunLanguage",
            json!({ "paragraphId": pid, "start": 14, "end": 21, "lang": "fr-FR" }),
        ))
        .expect("tag fr-FR");
    session
        .execute_command(cmd_req(
            "proof.setRunLanguage",
            json!({ "paragraphId": pid, "start": 22, "end": 24, "lang": "pt-BR" }),
        ))
        .expect("tag pt-BR 2");

    let mut st = LanguagesOverviewDialogState::from_session(&mut session);
    assert_eq!(st.foreign_spans.len(), 3);
    assert!(st.selected_language_filter.is_none());
    assert_eq!(st.visible_spans().len(), 3);

    st.toggle_language_filter("pt-BR");
    assert_eq!(st.selected_language_filter.as_deref(), Some("pt-BR"));
    assert_eq!(st.visible_spans().len(), 2);
    assert!(st.visible_spans().iter().all(|sp| sp.language == "pt-BR"));

    // Toggling same filter clears back to all spans.
    st.toggle_language_filter("pt-BR");
    assert!(st.selected_language_filter.is_none());
    assert_eq!(st.visible_spans().len(), 3);

    // Switching directly between foreign filters works, and main language clears filter.
    st.toggle_language_filter("fr-FR");
    assert_eq!(st.selected_language_filter.as_deref(), Some("fr-FR"));
    assert_eq!(st.visible_spans().len(), 1);
    let main = st.main_language.clone();
    st.toggle_language_filter(&main);
    assert!(st.selected_language_filter.is_none());

    // Selecting pt-BR scopes Change All strictly to pt-BR and leaves fr-FR intact.
    st.toggle_language_filter("pt-BR");
    let cat = catalog(Locale::En);
    st.change_all_to_main(&mut session, cat)
        .expect("change filtered pt-BR to main");
    assert!(st.selected_language_filter.is_none());
    assert_eq!(st.foreign_spans.len(), 1);
    assert_eq!(st.foreign_spans[0].language, "fr-FR");
    assert!(
        st.status_message
            .as_deref()
            .is_some_and(|m| m.contains("pt-BR")),
        "expected filtered status message mentioning pt-BR: {:?}",
        st.status_message
    );

    // With no filter selected, Change All converts remaining foreign spans.
    st.change_all_to_main(&mut session, cat)
        .expect("change remaining all to main");
    assert!(st.foreign_spans.is_empty());
}

#[test]
fn change_all_clears_whitespace_only_foreign_fragments() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(cmd_req(
            "edit.insertText",
            json!({ "text": "Bom dia English  " }),
        ))
        .expect("insert text");
    let pid = session.selection().anchor().paragraph_id.0;
    session
        .execute_command(cmd_req(
            "proof.setRunLanguage",
            json!({ "paragraphId": pid, "start": 0, "end": 7, "lang": "pt-BR" }),
        ))
        .expect("tag prefix pt-BR");
    session
        .execute_command(cmd_req(
            "proof.setRunLanguage",
            json!({ "paragraphId": pid, "start": 15, "end": 17, "lang": "pt-BR" }),
        ))
        .expect("tag trailing whitespace pt-BR");

    let mut st = LanguagesOverviewDialogState::from_session(&mut session);
    assert_eq!(st.foreign_spans.len(), 2);
    assert_eq!(st.foreign_spans[0].text_fragment, "Bom dia");
    assert_eq!(st.foreign_spans[1].text_fragment, "");
    assert_eq!(st.foreign_spans[1].utf16_start, 15);
    assert_eq!(st.foreign_spans[1].utf16_end, 17);

    st.toggle_language_filter("pt-BR");
    let cat = catalog(Locale::En);
    st.change_all_to_main(&mut session, cat)
        .expect("change all pt-BR spans including trailing whitespace");
    assert!(st.foreign_spans.is_empty());

    session.ensure_layout().expect("ensure layout");
    let layout = session.cached_layout().expect("cached layout");
    let has_foreign_in_layout = layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            rocx_layout::BlockBox::Paragraph(para) => Some(para),
            _ => None,
        })
        .flat_map(|para| para.lines.iter())
        .flat_map(|line| line.language_spans.iter())
        .any(|sp| rocx_layout::normalize_bcp47_tag(sp.lang.as_ref()) != "en-US");
    assert!(
        !has_foreign_in_layout,
        "expected no remaining foreign language spans in layout"
    );
}

#[test]
fn overview_footer_and_filter_keys_translate_across_all_locales() {
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in [
            "common.close",
            "common.cancel",
            "languagesOverview.changeAllLangToMain",
            "languagesOverview.changedFiltered",
            "languagesOverview.whitespaceFragment",
        ] {
            let translated = cat.translate(key);
            assert_ne!(
                translated, key,
                "missing translation for {key} in {:?}",
                locale
            );
            assert!(!translated.trim().is_empty());
        }
    }
}
