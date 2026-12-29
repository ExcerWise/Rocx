use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_i18n::{Locale, catalog};
use serde_json::json;

use super::{FindMatchMode, FindReplaceDialogState, IconName, WordCountDialogState};

#[test]
fn find_replace_and_word_count_state_drive_session_commands() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "alpha beta alpha gamma" }),
        ))
        .expect("insert text");

    let cat = catalog(Locale::En);
    let stats = WordCountDialogState::from_session(&mut session);
    assert_eq!(stats.words, 4);
    assert_eq!(stats.paragraphs, 1);

    let mut fr = FindReplaceDialogState::new(true);
    fr.find_text = "alpha".to_owned();
    fr.replace_text = "delta".to_owned();
    fr.whole_word = true;
    let found = fr.execute_find(&mut session, cat).expect("find");
    assert_eq!(found, 2);
    assert_eq!(fr.current_index, Some(0));

    fr.step_match(&mut session, true, cat).expect("next");
    assert_eq!(fr.current_index, Some(1));

    assert!(fr.execute_replace(&mut session, cat).expect("replace one"));
    assert_eq!(fr.execute_find(&mut session, cat).expect("refind"), 1);

    let count = fr
        .execute_replace_all(&mut session, cat)
        .expect("replace all");
    assert_eq!(count, 1);
    assert_eq!(
        fr.execute_find(&mut session, cat)
            .expect("empty after replace"),
        0
    );
}

#[test]
fn find_replace_and_word_count_wrap_case_regex_and_selection_edges() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Alpha beta alpha" }),
        ))
        .unwrap();
    let cat = catalog(Locale::En);
    let mut fr = FindReplaceDialogState::new(false);
    assert!(fr.execute_find(&mut session, cat).is_err());
    fr.find_text = "nonexistent".to_owned();
    assert_eq!(fr.execute_find(&mut session, cat).unwrap(), 0);
    fr.step_match(&mut session, true, cat).unwrap();
    assert_eq!(fr.current_index, None);

    fr.find_text = "Alpha".to_owned();
    fr.match_case = true;
    assert_eq!(fr.execute_find(&mut session, cat).unwrap(), 1);
    fr.step_match(&mut session, false, cat).unwrap();
    assert_eq!(fr.current_index, Some(0));

    fr.match_case = false;
    fr.wrap = true;
    fr.find_text = "alpha".to_owned();
    assert_eq!(fr.execute_find(&mut session, cat).unwrap(), 2);
    fr.step_match(&mut session, false, cat).unwrap();
    assert_eq!(fr.current_index, Some(0));
    fr.step_match(&mut session, false, cat).unwrap();
    assert_eq!(fr.current_index, Some(1));

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.selectAll").unwrap(),
            json!({}),
        ))
        .unwrap();
    let stats = WordCountDialogState::from_session(&mut session);
    assert!(stats.has_selection);
    assert_eq!(stats.selection_words, 3);

    // Toggle include_footnotes_endnotes and verify new WordCount i18n keys exist across all 14 locales.
    let mut dlg = WordCountDialogState::default();
    assert!(dlg.include_footnotes_endnotes);
    session
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::InsertNote {
                note_kind: rocx_store::NoteKind::Footnote,
                paragraph_id: session.store().body().index().paragraphs()[0],
                offset: 5,
                text: "Two words".to_owned(),
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert footnote");
    dlg.refresh(&mut session);
    assert_eq!(dlg.stats.words, 5);
    dlg.set_include_footnotes_endnotes(&mut session, false);
    assert!(!dlg.include_footnotes_endnotes);
    assert_eq!(dlg.stats.words, 3);
    assert!(dlg.stats.lines >= dlg.stats.paragraphs);

    for loc in Locale::ALL {
        let c = catalog(loc);
        for key in [
            "wordCount.lines",
            "wordCount.includeFootnotesEndnotes",
            "wordCount.cursorStats",
            "wordCount.wordsBeforeCursor",
            "wordCount.wordsAfterCursor",
            "wordCount.charsBeforeCursor",
            "wordCount.charsAfterCursor",
            "wordCount.methodLabel",
            "wordCount.method.uax29",
            "wordCount.method.uax29Desc",
            "wordCount.method.microsoftWord",
            "wordCount.method.microsoftWordDesc",
            "wordCount.method.libreOfficeWriter",
            "wordCount.method.libreOfficeWriterDesc",
            "wordCount.method.whitespace",
            "wordCount.method.whitespaceDesc",
            "wordCount.method.alphabeticOnly",
            "wordCount.method.alphabeticOnlyDesc",
            "wordCount.defaultStatusGlobal",
            "wordCount.defaultStatusWorkspaceOverride",
            "wordCount.defaultStatusWorkspaceInherited",
            "wordCount.setGlobalDefault",
            "wordCount.saveGlobalDefault",
            "wordCount.saveWorkspaceDefault",
            "wordCount.savedGlobalFeedback",
            "wordCount.savedWorkspaceFeedback",
            "dialogs.settings.wordCountMethod",
        ] {
            let text = c.translate(key);
            assert!(
                !text.is_empty() && !text.starts_with("??"),
                "{loc:?}: {key}"
            );
        }
    }
}

#[test]
fn word_count_dialog_method_preview_updates_counts_without_mutating_session() {
    // Previewing methods in WordCountDialogState updates counts live without mutating session default.
    let mut method_session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    method_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "state-of-the-art & 2026" }),
        ))
        .expect("insert");
    let mut method_dlg = WordCountDialogState::default();
    method_dlg.open_from_session(&mut method_session);
    assert_eq!(
        method_dlg.selected_method,
        rocx_contracts::WordCountMethod::Uax29
    );
    assert_eq!(method_dlg.stats.words, 5);

    method_dlg.set_method(
        &mut method_session,
        rocx_contracts::WordCountMethod::MicrosoftWord,
    );
    assert_eq!(method_dlg.stats.words, 3);
    assert_eq!(
        method_dlg.stats.method,
        rocx_contracts::WordCountMethod::MicrosoftWord
    );
    assert_eq!(
        method_session.word_count_method(),
        rocx_contracts::WordCountMethod::Uax29
    );

    method_dlg.set_method(
        &mut method_session,
        rocx_contracts::WordCountMethod::LibreOfficeWriter,
    );
    assert_eq!(method_dlg.stats.words, 2);

    method_dlg.set_method(
        &mut method_session,
        rocx_contracts::WordCountMethod::AlphabeticOnly,
    );
    assert_eq!(method_dlg.stats.words, 4);

    method_dlg.set_method(
        &mut method_session,
        rocx_contracts::WordCountMethod::Whitespace,
    );
    assert_eq!(method_dlg.stats.words, 3);
}

fn setup_search_and_comments_session() -> EditorSession {
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Item 42 ".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 8,
                    text: "BoldTarget".to_owned(),
                },
                TreeDocOp::SetRunProperties {
                    paragraph_id: p0,
                    start: 8,
                    end: 18,
                    properties: vec![rocx_store::OoxmlProperty::flag("b")],
                },
                TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000090".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "AL".to_owned(),
                    date: "2026-11-26T00:00:00Z".to_owned(),
                    text: "Review alpha token".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 0,
                    end: 4,
                },
                TreeDocOp::CreateComment {
                    comment_id: "2".to_owned(),
                    para_id: "00000091".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "BB".to_owned(),
                    date: "2026-11-26T00:01:00Z".to_owned(),
                    text: "Another alpha token".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 8,
                    end: 18,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup document and comments");
    session
}

fn verify_regex_wildcard_and_error_paths(session: &mut EditorSession, cat: &rocx_i18n::Catalog) {
    use rocx_contracts::FindMatchMode;

    let mut fr = FindReplaceDialogState::new(true);
    let default_cmd = fr.build_find_command();
    assert_eq!(default_cmd.params["matchMode"], "literal");
    assert_eq!(default_cmd.params["scope"], "activeStory");
    assert!(default_cmd.params.get("findFormat").is_none());
    assert!(default_cmd.params.get("commentAuthor").is_none());

    fr.set_match_mode(FindMatchMode::Regex);
    fr.insert_query_token(r"(\w+)\s+(\d+)");
    fr.insert_replace_token("$2-$1");
    let re_find = fr.build_find_command();
    let re_rep = fr.build_replace_command();
    let re_all = fr.build_replace_all_command();
    assert_eq!(re_find.params["matchMode"], "regex");
    assert_eq!(re_find.params["query"], r"(\w+)\s+(\d+)");
    assert_eq!(re_rep.params["replacement"], "$2-$1");
    assert_eq!(re_all.params["matchMode"], "regex");
    assert_eq!(fr.execute_find(session, cat).expect("regex find"), 1);

    fr.set_match_mode(FindMatchMode::Wildcard);
    fr.find_text.clear();
    fr.insert_query_token("<I*>");
    let wc_cmd = fr.build_find_command();
    assert_eq!(wc_cmd.params["matchMode"], "wildcard");
    assert_eq!(fr.execute_find(session, cat).expect("wildcard find"), 1);

    fr.set_match_mode(FindMatchMode::Regex);
    fr.find_text = "[unclosed".to_owned();
    let err = fr
        .execute_find(session, cat)
        .expect_err("invalid regex must error cleanly");
    assert!(!err.is_empty());
    assert_eq!(fr.error_message.as_deref(), Some(err.as_str()));
    assert!(fr.matches.is_empty());
}

fn verify_format_only_and_comment_routing_paths(
    session: &mut EditorSession,
    cat: &rocx_i18n::Catalog,
) {
    use rocx_commands::{FindFormatFilter, ReplaceFormatSpec};
    use rocx_contracts::{FindMatchMode, FindScope};
    use rocx_store::list_comments;

    let mut fr = FindReplaceDialogState::new(true);
    fr.set_match_mode(FindMatchMode::Literal);
    fr.find_format = FindFormatFilter {
        bold: Some(true),
        ..Default::default()
    };
    fr.replace_format = ReplaceFormatSpec {
        italic: Some(true),
        ..Default::default()
    };
    let fmt_cmd = fr.build_replace_all_command();
    assert_eq!(fmt_cmd.params["findFormat"], json!({ "bold": true }));
    assert_eq!(fmt_cmd.params["replaceFormat"], json!({ "italic": true }));
    assert_eq!(fr.execute_find(session, cat).expect("format-only find"), 1);
    assert_eq!(fr.matches[0].matched_text, "BoldTarget");
    assert_eq!(
        fr.execute_replace_all(session, cat)
            .expect("format-only replaceAll"),
        1
    );

    fr.clear_format_filters();
    fr.set_scope(FindScope::Comments);
    fr.comment_author = "Alice".to_owned();
    fr.find_text = "alpha".to_owned();
    fr.replace_text = "omega".to_owned();
    let c_cmd = fr.build_find_command();
    assert_eq!(c_cmd.params["scope"], "comments");
    assert_eq!(c_cmd.params["commentAuthor"], "Alice");
    assert_eq!(fr.execute_find(session, cat).expect("comment find"), 1);
    assert_eq!(fr.matches[0].comment_id.as_deref(), Some("1"));
    assert_eq!(session.active_comment_id(), Some("1"));
    assert!(fr.execute_replace(session, cat).expect("replace comment"));
    assert_eq!(
        list_comments(session.package())[0].text,
        "Review omega token"
    );
    assert_eq!(
        list_comments(session.package())[1].text,
        "Another alpha token"
    );

    fr.comment_author.clear();
    fr.set_scope(FindScope::DocumentAndComments);
    fr.find_text = "token".to_owned();
    fr.execute_find(session, cat).expect("doc+comments find");
    assert_eq!(fr.matches.len(), 2);
    assert_eq!(fr.current_index, Some(1));
    assert_eq!(session.active_comment_id(), Some("2"));
    fr.step_match(session, true, cat)
        .expect("wrap to first comment");
    assert_eq!(fr.current_index, Some(0));
    assert_eq!(session.active_comment_id(), Some("1"));

    fr.find_text = "Item".to_owned();
    fr.invalidate_matches();
    assert_eq!(fr.execute_find(session, cat).expect("body hit"), 1);
    assert!(session.active_comment_id().is_none());
}

#[test]
fn find_replace_dialog_builds_regex_wildcard_format_and_comment_commands_and_handles_errors() {
    use rocx_store::validate_package_invariants;

    let mut session = setup_search_and_comments_session();
    let cat = catalog(Locale::En);
    verify_regex_wildcard_and_error_paths(&mut session, cat);
    verify_format_only_and_comment_routing_paths(&mut session, cat);
    validate_package_invariants(session.package()).expect("valid package invariants");
}

#[test]
fn find_replace_format_inputs_chips_styles_and_validation_work_cleanly() {
    use super::FormatBoolField;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut fr = FindReplaceDialogState::new(true);
    fr.refresh_para_styles(&session);
    assert!(
        fr.available_para_styles
            .iter()
            .any(|(id, _)| id == "Normal")
    );

    fr.set_format_flag(false, FormatBoolField::Bold, Some(true));
    fr.set_format_flag(false, FormatBoolField::Italic, Some(false));
    fr.set_format_flag(false, FormatBoolField::Underline, Some(true));
    fr.set_format_flag(false, FormatBoolField::Strike, Some(false));
    fr.set_find_font_family_text("  Georgia ".to_owned());
    fr.set_find_font_size_text("14 pt".to_owned());
    fr.set_find_color_text("#1122aa".to_owned());
    fr.set_format_para_style(false, Some("Normal".to_owned()));

    fr.set_format_flag(true, FormatBoolField::Bold, Some(false));
    fr.set_format_flag(true, FormatBoolField::Underline, Some(false));
    fr.set_replace_font_family_text("Consolas".to_owned());
    fr.set_replace_font_size_text("12".to_owned());
    fr.set_replace_color_text("AUTO".to_owned());
    fr.set_format_para_style(true, Some("Normal".to_owned()));

    assert!(fr.has_any_format_criteria());
    assert_eq!(fr.find_format.font_family.as_deref(), Some("Georgia"));
    assert_eq!(fr.find_format.font_size_pt, Some(14.0));
    assert_eq!(fr.find_format.color_hex.as_deref(), Some("1122AA"));
    assert_eq!(fr.replace_format.font_size_pt, Some(12.0));
    assert_eq!(fr.replace_format.color_hex.as_deref(), Some("auto"));

    let cat_en = catalog(Locale::En);
    let chips_en = fr.format_summary_chips(cat_en);
    assert!(chips_en.iter().any(|c| c.contains("Bold")));
    assert!(chips_en.iter().any(|c| c.contains("Not italic")));
    assert!(chips_en.iter().any(|c| c.contains("Georgia")));
    assert!(chips_en.iter().any(|c| c.contains("14 pt")));
    assert!(chips_en.iter().any(|c| c.contains("#1122AA")));
    assert!(chips_en.iter().any(|c| c.contains("Not underlined")));
    assert!(chips_en.iter().any(|c| c.contains("Automatic")));

    let cat_de = catalog(Locale::De);
    let chips_de = fr.format_summary_chips(cat_de);
    assert_eq!(chips_de.len(), chips_en.len());

    // Invalid font size & invalid color reject before executing command.
    fr.set_find_font_size_text("not-a-size".to_owned());
    assert!(fr.execute_find(&mut session, cat_en).is_err());
    assert!(fr.error_message.is_some());

    fr.set_find_font_size_text("14 pt".to_owned());
    fr.set_find_color_text("ZZZZZZ".to_owned());
    assert!(fr.execute_find(&mut session, cat_en).is_err());

    fr.set_find_color_text(String::new());
    fr.set_replace_color_text("bad".to_owned());
    assert!(fr.execute_replace_all(&mut session, cat_en).is_err());

    fr.clear_format_filters();
    assert!(!fr.has_any_format_criteria());
    assert!(fr.format_summary_chips(cat_en).is_empty());
}

#[test]
fn find_replace_sync_texts_and_multi_select_para_styles() {
    let mut fr = FindReplaceDialogState::new(true);
    // Syncing texts from pre-populated format criteria fills empty text fields cleanly.
    fr.find_format.font_family = Some("Calibri".to_owned());
    fr.find_format.font_size_pt = Some(13.5);
    fr.find_format.color_hex = Some("336699".to_owned());
    fr.sync_texts_from_formats_if_empty();
    assert_eq!(fr.find_font_family_text, "Calibri");
    assert_eq!(fr.find_font_size_text, "13.5 pt");
    assert_eq!(fr.find_color_text, "336699");

    // Multi-select paragraph styles and semi-hidden style availability.
    fr.toggle_find_para_style("Heading1".to_owned());
    fr.toggle_find_para_style("Heading4".to_owned());
    assert!(fr.is_find_para_style_selected("Heading1"));
    assert!(fr.is_find_para_style_selected("Heading4"));
    assert_eq!(
        fr.find_format.para_style_ids.as_deref(),
        Some(["Heading1".to_owned(), "Heading4".to_owned()].as_slice())
    );
    let multi_cmd = fr.build_find_command();
    assert_eq!(
        multi_cmd.params["findFormat"]["paraStyleIds"],
        serde_json::json!(["Heading1", "Heading4"])
    );
    fr.clear_find_para_styles();
    assert!(!fr.has_find_para_style_filter());
    assert!(fr.find_format.para_style_ids.is_none());
}

#[test]
fn tristate_icon_cycle_and_tooltips_cover_all_three_states() {
    use std::collections::BTreeSet;

    use crate::ui::slot_widgets::slot_icon;

    use super::{FormatBoolField, cycle_tristate, tristate_tooltip};

    assert_eq!(cycle_tristate(None), Some(true));
    assert_eq!(cycle_tristate(Some(true)), Some(false));
    assert_eq!(cycle_tristate(Some(false)), None);

    assert_eq!(FormatBoolField::Bold.icon(), slot_icon("text.bold"));
    assert_eq!(FormatBoolField::Italic.icon(), slot_icon("text.italic"));
    assert_eq!(
        FormatBoolField::Underline.icon(),
        slot_icon("text.underline")
    );
    assert_eq!(FormatBoolField::Strike.icon(), slot_icon("text.strike"));

    for loc in Locale::ALL {
        let c = catalog(loc);
        for field in [
            FormatBoolField::Bold,
            FormatBoolField::Italic,
            FormatBoolField::Underline,
            FormatBoolField::Strike,
        ] {
            let mut distinct = BTreeSet::new();
            for state in [None, Some(true), Some(false)] {
                let tip = tristate_tooltip(field, state, c);
                assert!(!tip.is_empty() && !tip.contains("??"), "{tip}");
                distinct.insert(tip);
            }
            assert_eq!(distinct.len(), 3, "expected 3 distinct tooltips per field");
        }
    }
}

#[test]
fn para_style_scroll_ids_are_distinct_for_find_and_replace() {
    use super::FormatTarget;

    let find_id = FormatTarget::Find.para_style_scroll_id();
    let rep_id = FormatTarget::Replace.para_style_scroll_id();
    assert!(!find_id.is_empty());
    assert!(!rep_id.is_empty());
    assert_ne!(find_id, rep_id);
}

#[test]
fn color_picker_ids_and_display_cover_any_auto_hex_and_all_locales() {
    use super::{FormatTarget, find_color_matches_swatch, find_color_picker_display};

    let find_id = FormatTarget::Find.color_picker_id();
    let rep_id = FormatTarget::Replace.color_picker_id();
    assert!(!find_id.is_empty());
    assert!(!rep_id.is_empty());
    assert_ne!(find_id, rep_id);

    let cat_en = catalog(Locale::En);
    assert_eq!(
        find_color_picker_display(None, cat_en),
        (None, cat_en.translate("findReplace.triAny"))
    );
    assert_eq!(
        find_color_picker_display(Some(""), cat_en),
        (None, cat_en.translate("findReplace.triAny"))
    );
    assert_eq!(
        find_color_picker_display(Some("   "), cat_en),
        (None, cat_en.translate("findReplace.triAny"))
    );
    assert_eq!(
        find_color_picker_display(Some("auto"), cat_en),
        (Some(0x111827), cat_en.translate("colorPicker.automatic"))
    );
    assert_eq!(
        find_color_picker_display(Some("AUTO"), cat_en),
        (Some(0x111827), cat_en.translate("colorPicker.automatic"))
    );
    assert_eq!(
        find_color_picker_display(Some("FF0000"), cat_en),
        (Some(0xFF0000), "#FF0000".to_owned())
    );
    assert_eq!(
        find_color_picker_display(Some("#1122aa"), cat_en),
        (Some(0x1122AA), "#1122AA".to_owned())
    );
    assert_eq!(
        find_color_picker_display(Some("bad"), cat_en),
        (None, cat_en.translate("findReplace.triAny"))
    );

    assert!(find_color_matches_swatch(Some("auto"), "auto"));
    assert!(find_color_matches_swatch(Some("FF0000"), "ff0000"));
    assert!(!find_color_matches_swatch(None, "auto"));
    assert!(!find_color_matches_swatch(Some("1F4E79"), "FF0000"));

    for loc in Locale::ALL {
        let c = catalog(loc);
        for input in [None, Some("auto"), Some("4472C4")] {
            let (_, label) = find_color_picker_display(input, c);
            assert!(!label.is_empty() && !label.contains("??"), "{label}");
        }
    }
}

#[test]
fn color_picker_state_updates_chips_and_commands_and_clears_to_any() {
    let cat_en = catalog(Locale::En);
    let mut fr = FindReplaceDialogState::new(true);
    fr.set_find_color_text("auto".to_owned());
    fr.set_replace_color_text("C00000".to_owned());
    assert!(fr.has_any_format_criteria());
    assert_eq!(fr.find_format.color_hex.as_deref(), Some("auto"));
    assert_eq!(fr.replace_format.color_hex.as_deref(), Some("C00000"));

    let chips = fr.format_summary_chips(cat_en);
    assert!(chips.iter().any(|c| c.contains("Automatic")));
    assert!(chips.iter().any(|c| c.contains("#C00000")));

    let find_cmd = fr.build_find_command();
    let rep_cmd = fr.build_replace_command();
    let all_cmd = fr.build_replace_all_command();
    assert_eq!(find_cmd.params["findFormat"]["colorHex"], "auto");
    assert_eq!(rep_cmd.params["replaceFormat"]["colorHex"], "C00000");
    assert_eq!(all_cmd.params["replaceFormat"]["colorHex"], "C00000");

    fr.set_find_color_text(String::new());
    fr.set_replace_color_text(String::new());
    assert!(!fr.has_any_format_criteria());
    let cleared_find = fr.build_find_command();
    let cleared_rep = fr.build_replace_command();
    let cleared_all = fr.build_replace_all_command();
    assert!(cleared_find.params.get("findFormat").is_none());
    assert!(cleared_rep.params.get("replaceFormat").is_none());
    assert!(cleared_all.params.get("replaceFormat").is_none());
}

#[test]
fn word_count_layout_fits_dialog_height_with_and_without_selection() {
    use super::{
        WORD_COUNT_DIALOG_HEIGHT_PX, WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX,
        WORD_COUNT_ROW_GAP_PX, WORD_COUNT_SECTION_GAP_PX, word_count_dialog_height_px,
    };

    const {
        assert!(WORD_COUNT_ROW_GAP_PX < 12.0);
        assert!(WORD_COUNT_SECTION_GAP_PX < 12.0);
    }
    assert_eq!(
        word_count_dialog_height_px(false, false),
        WORD_COUNT_DIALOG_HEIGHT_PX
    );
    assert_eq!(
        word_count_dialog_height_px(true, false),
        WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX
    );
    assert!(word_count_dialog_height_px(false, true) > WORD_COUNT_DIALOG_HEIGHT_PX);
    assert!(word_count_dialog_height_px(true, true) > WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX);

    let chrome_and_footer_h = 96.0;
    let method_section_h = 186.0;
    let heading_h = 16.0;
    let stat_row_h = 18.0;
    let checkbox_h = 24.0;
    let divider_h = 1.0;

    let doc_group_h = heading_h + 6.0 * stat_row_h + 6.0 * WORD_COUNT_ROW_GAP_PX;
    let cursor_group_h = heading_h + 4.0 * stat_row_h + 4.0 * WORD_COUNT_ROW_GAP_PX;
    let body_no_selection_h = method_section_h
        + divider_h
        + doc_group_h
        + checkbox_h
        + divider_h
        + cursor_group_h
        + 5.0 * WORD_COUNT_SECTION_GAP_PX;
    assert!(body_no_selection_h + chrome_and_footer_h <= word_count_dialog_height_px(false, false));

    let selection_group_h = heading_h + 3.0 * stat_row_h + 3.0 * WORD_COUNT_ROW_GAP_PX;
    let body_with_selection_h =
        body_no_selection_h + divider_h + selection_group_h + 2.0 * WORD_COUNT_SECTION_GAP_PX;
    assert!(
        body_with_selection_h + chrome_and_footer_h <= word_count_dialog_height_px(true, false)
    );
}

#[test]
fn find_and_replace_and_sidepanel_share_distinct_match_mode_icons() {
    use gpui_kit::AssetSource as _;

    let modes = [
        FindMatchMode::Literal,
        FindMatchMode::Regex,
        FindMatchMode::Wildcard,
    ];
    let icons: Vec<IconName> = modes
        .iter()
        .copied()
        .map(crate::ui::slot_widgets::find_match_mode_icon)
        .collect();
    assert_ne!(icons[0], icons[1]);
    assert_ne!(icons[1], icons[2]);
    assert_ne!(icons[0], icons[2]);

    for icon in icons {
        let path = crate::branding::lucide_icon_15px_path(icon);
        assert!(
            crate::branding::RocxAssets
                .load(path.as_ref())
                .ok()
                .flatten()
                .is_some(),
            "missing 1.5px Lucide SVG for {icon:?} ({path})"
        );
    }

    let ribbon_src = include_str!("../../ribbon/nav_pages_body.rs");
    let strip_start = ribbon_src
        .find("fn render_nav_find_mode_strip")
        .expect("render_nav_find_mode_strip must exist");
    let strip_end = ribbon_src[strip_start..]
        .find("\n}")
        .map_or(ribbon_src.len(), |off| strip_start + off);
    let strip_body = &ribbon_src[strip_start..strip_end];
    assert!(
        strip_body.contains("find_match_mode_icon("),
        "Find sidepanel must call find_match_mode_icon"
    );

    let dialog_src = include_str!("replace_dialog.rs");
    let row_start = dialog_src
        .find("fn build_match_mode_row")
        .expect("build_match_mode_row must exist");
    let row_end = dialog_src[row_start..]
        .find("\n}")
        .map_or(dialog_src.len(), |off| row_start + off);
    let row_body = &dialog_src[row_start..row_end];
    assert!(
        row_body.contains("option_pill_with_icon("),
        "Find & Replace dialog must use option_pill_with_icon"
    );
    assert!(
        row_body.contains("find_match_mode_icon("),
        "Find & Replace dialog must call find_match_mode_icon"
    );
}

#[test]
fn find_replace_scope_hides_comment_scopes_when_reviewing_disabled() {
    use super::FindScope;

    let (eff_hidden, list_hidden) =
        super::effective_find_scope_and_options(FindScope::Comments, false);
    assert_eq!(eff_hidden, FindScope::ActiveStory);
    assert_eq!(
        list_hidden,
        vec![FindScope::ActiveStory, FindScope::AllStories]
    );

    let (eff_shown, list_shown) =
        super::effective_find_scope_and_options(FindScope::DocumentAndComments, true);
    assert_eq!(eff_shown, FindScope::DocumentAndComments);
    assert_eq!(list_shown.len(), 4);
}

#[test]
fn hiding_reviewing_drops_scope_and_author_until_explicitly_reselected() {
    let mut fr = FindReplaceDialogState::new(true);
    fr.set_scope(rocx_commands::FindScope::Comments);
    fr.comment_author = "Alex".into();
    fr.status_message = Some("3".into());
    fr.normalize_review_scope(false);
    fr.normalize_review_scope(true);
    assert_eq!(fr.scope, rocx_commands::FindScope::ActiveStory);
    assert!(fr.comment_author.is_empty() && fr.status_message.is_none());
    for command in [
        fr.build_find_command(),
        fr.build_replace_command(),
        fr.build_replace_all_command(),
    ] {
        assert_eq!(command.params["scope"], "activeStory");
        assert!(command.params.get("commentAuthor").is_none());
    }
}
