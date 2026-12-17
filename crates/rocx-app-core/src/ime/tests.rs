use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use serde_json::json;

use super::{DocumentImeController, Utf16SelectionRange};

#[test]
fn ime_bridge_updates_commits_and_cancels_preedit_cleanly_with_selection_restore() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!session.snapshot().dirty);

    // Cancel on clean doc must keep dirty == false and restore selection cleanly.
    DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "に", Some(1..1))
        .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(0..1)
    );
    DocumentImeController::unmark_text(&mut session).unwrap();
    assert_eq!(DocumentImeController::marked_text_range(&session), None);
    assert!(!session.snapshot().dirty);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("")
    );

    // Full composition update -> commit -> undo cycle.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello " }),
        ))
        .unwrap();

    DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "に", Some(1..1))
        .unwrap();
    DocumentImeController::replace_and_mark_text_in_range(
        &mut session,
        Some(6..7),
        "にほん",
        Some(3..3),
    )
    .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(6..9)
    );
    let mut adjusted = None;
    assert_eq!(
        DocumentImeController::text_for_range(&session, 6..9, &mut adjusted).as_deref(),
        Some("にほん")
    );
    assert_eq!(adjusted, Some(6..9));
    assert_eq!(
        DocumentImeController::selected_text_range(&session),
        Some(Utf16SelectionRange {
            range: 9..9,
            reversed: false,
        })
    );
    assert_eq!(DocumentImeController::text_length_utf16(&session), Some(9));

    DocumentImeController::replace_text_in_range(&mut session, Some(6..9), "日本").unwrap();
    assert_eq!(DocumentImeController::marked_text_range(&session), None);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("Hello 日本")
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("Hello ")
    );
}

fn build_ime_test_session(body_inner: &str, settings_inner: &str) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(
        r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
        rocx_store::WML_NS,
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

#[test]
fn ime_bridge_enforces_tracked_changes_and_locked_sdt_guards() {
    for settings in [
        "<w:trackRevisions/>",
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    ] {
        let mut tracked = build_ime_test_session("<w:p><w:r><w:t>Hi</w:t></w:r></w:p>", settings);
        assert!(DocumentImeController::set_selected_text_range(
            &mut tracked,
            2..2
        ));
        DocumentImeController::replace_and_mark_text_in_range(&mut tracked, None, "に", Some(1..1))
            .unwrap();
        assert!(tracked.ime().is_active());
        assert_eq!(
            DocumentImeController::active_paragraph_text(&tracked).as_deref(),
            Some("Hiに")
        );
        DocumentImeController::replace_text_in_range(&mut tracked, None, "日").unwrap();
        assert!(!tracked.ime().is_active());
        assert_eq!(
            DocumentImeController::active_paragraph_text(&tracked).as_deref(),
            Some("Hi日")
        );
        let p0 = tracked.store().body().index().paragraphs()[0];
        let para_tracked =
            rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
        assert!(para_tracked.children.iter().any(|c| {
            c.as_element()
                .is_some_and(|e| e.kind == rocx_store::NodeKind::RevisionInsert)
        }));
        tracked
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let para_undone =
            rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
        assert_eq!(rocx_store::project_final_paragraph_text(para_undone), "Hi");
    }

    for blocked_edit in ["readOnly", "comments", "forms"] {
        let mut protected = build_ime_test_session(
            "<w:p><w:r><w:t>Protected</w:t></w:r></w:p>",
            &format!(r#"<w:documentProtection w:edit="{blocked_edit}" w:enforcement="1"/>"#),
        );
        assert!(
            DocumentImeController::replace_and_mark_text_in_range(
                &mut protected,
                None,
                "に",
                Some(1..1),
            )
            .is_err(),
            "{blocked_edit} must refuse IME start"
        );
        assert!(!protected.ime().is_active());
        assert_eq!(
            DocumentImeController::active_paragraph_text(&protected).as_deref(),
            Some("Protected")
        );
    }

    let mut locked = build_ime_test_session(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        "",
    );
    assert!(
        DocumentImeController::replace_and_mark_text_in_range(&mut locked, None, "に", Some(1..1),)
            .is_err()
    );
    assert!(!locked.ime().is_active());
    assert_eq!(
        DocumentImeController::active_paragraph_text(&locked).as_deref(),
        Some("Locked")
    );
}

#[test]
fn ime_bridge_aligns_offsets_in_all_markup_and_original_modes_under_track_changes() {
    let body = r#"<w:p><w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:r><w:t>Hello</w:t></w:r></w:p>"#;
    let mut all_markup = build_ime_test_session(body, "<w:trackRevisions/>");
    all_markup.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&all_markup).as_deref(),
        Some("old Hello")
    );
    assert!(DocumentImeController::set_selected_text_range(
        &mut all_markup,
        9..9
    ));
    DocumentImeController::replace_and_mark_text_in_range(&mut all_markup, None, "´", Some(1..1))
        .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&all_markup),
        Some(9..10)
    );
    let mut adjusted = None;
    assert_eq!(
        DocumentImeController::text_for_range(&all_markup, 9..10, &mut adjusted).as_deref(),
        Some("´")
    );
    DocumentImeController::replace_text_in_range(&mut all_markup, Some(9..10), "é").unwrap();
    assert_eq!(
        DocumentImeController::active_paragraph_text(&all_markup).as_deref(),
        Some("old Helloé")
    );
    let p0 = all_markup.store().body().index().paragraphs()[0];
    let para_all =
        rocx_store::ops::find_element_in_part(all_markup.package().main_part(), p0).unwrap();
    assert_eq!(rocx_store::project_final_paragraph_text(para_all), "Helloé");

    let mut original = build_ime_test_session(body, "<w:trackRevisions/>");
    original.set_markup_mode(rocx_contracts::MarkupViewMode::Original);
    assert!(DocumentImeController::set_selected_text_range(
        &mut original,
        9..9
    ));
    DocumentImeController::replace_and_mark_text_in_range(&mut original, None, "に", Some(1..1))
        .unwrap();
    DocumentImeController::replace_text_in_range(&mut original, None, "日本").unwrap();
    assert_eq!(
        DocumentImeController::active_paragraph_text(&original).as_deref(),
        Some("old Hello")
    );
    let p0_orig = original.store().body().index().paragraphs()[0];
    let para_orig =
        rocx_store::ops::find_element_in_part(original.package().main_part(), p0_orig).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(para_orig),
        "Hello日本"
    );
}

#[test]
fn ime_bridge_non_marked_replace_after_preedit_remaps_utf16_offsets_cleanly() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "ab cd" }),
        ))
        .unwrap();
    assert!(DocumentImeController::set_selected_text_range(
        &mut session,
        2..2
    ));
    DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "XYZ", Some(3..3))
        .unwrap();
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("abXYZ cd")
    );
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(2..5)
    );

    // Replace `"cd"` at active UTF-16 range 6..8 (after the 3-unit preedit at 2..5).
    DocumentImeController::replace_text_in_range(&mut session, Some(6..8), "EF").unwrap();
    assert_eq!(DocumentImeController::marked_text_range(&session), None);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("ab EF")
    );
}

#[test]
fn ime_cancel_maps_suffix_to_restored_second_paragraph() {
    let mut s = build_ime_test_session(
        "<w:p><w:r><w:t>abX</w:t></w:r></w:p><w:p><w:r><w:t>Ycd</w:t></w:r></w:p>",
        "",
    );
    let paragraphs = s.store().body().index().paragraphs();
    let mut start = s.selection().focus();
    start.paragraph_id = paragraphs[0];
    start.utf16_offset = 2;
    let mut end = start.clone();
    end.paragraph_id = paragraphs[1];
    end.utf16_offset = 1;
    s.set_selection(
        super::DocumentSelection::new(s.selection().story().clone(), end.clone(), start).unwrap(),
    )
    .unwrap();
    DocumentImeController::replace_and_mark_text_in_range(&mut s, None, "Z", None).unwrap();
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).unwrap(),
        "abZcd"
    );
    assert!(DocumentImeController::set_selected_text_range(&mut s, 3..5));
    assert_eq!(s.selection().anchor(), end);
    assert_eq!(s.selection().focus().utf16_offset, 3);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).unwrap(),
        "Ycd"
    );
    assert!(!s.lifecycle().dirty);
}

#[test]
fn ime_cancel_preserves_projected_suffix_with_tracking() {
    let mut s = build_ime_test_session(
        "<w:p><w:r><w:t>abXXcd</w:t></w:r></w:p>",
        "<w:trackRevisions/>",
    );
    s.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "Z", None).unwrap();
    let suffix = DocumentImeController::active_paragraph_text(&s)
        .unwrap()
        .find("cd")
        .unwrap();
    assert!(DocumentImeController::set_selected_text_range(
        &mut s,
        suffix..suffix + 2
    ));
    assert_eq!(
        DocumentImeController::selected_text_range(&s)
            .unwrap()
            .range,
        4..6
    );
    assert!(!s.lifecycle().dirty);
}

#[test]
fn ime_cancel_keeps_prefix_and_collapses_interior_to_restored_start() {
    for (requested, expected) in [(0..1, 0..1), (2..4, 2..2), (1..5, 1..4)] {
        let mut s = build_ime_test_session("<w:p><w:r><w:t>abXXcd</w:t></w:r></w:p>", "");
        DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "XYZ", None)
            .unwrap();
        assert!(DocumentImeController::set_selected_text_range(
            &mut s, requested
        ));
        assert_eq!(
            DocumentImeController::selected_text_range(&s)
                .unwrap()
                .range,
            expected
        );
        assert!(!s.lifecycle().dirty);
    }
}

#[test]
fn ime_cancel_maps_suffix_past_restored_selection() {
    for original in ["XX", "😀", "a\u{301}"] {
        let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let text = format!("ab{original}cd");
        DocumentImeController::replace_text_in_range(&mut s, None, &text).unwrap();
        DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "한", None)
            .unwrap();
        assert!(DocumentImeController::set_selected_text_range(
            &mut s,
            std::ops::Range { start: 5, end: 3 }
        ));
        assert_eq!(
            DocumentImeController::selected_text_range(&s).unwrap(),
            Utf16SelectionRange {
                range: 4..6,
                reversed: true
            }
        );
        DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "한", None)
            .unwrap();
        DocumentImeController::replace_text_in_range(&mut s, Some(3..5), "EF").unwrap();
        assert_eq!(
            DocumentImeController::active_paragraph_text(&s).unwrap(),
            format!("ab{original}EF")
        );
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
        assert_eq!(
            DocumentImeController::active_paragraph_text(&s).unwrap(),
            text
        );
    }
}

#[test]
fn hangul_ime_composes_syllables_in_place_and_commits_cleanly() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // First syllable: ㅎ -> 하 -> 한, then commit "한".
    DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "ㅎ", Some(1..1))
        .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(0..1)
    );
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("ㅎ")
    );

    DocumentImeController::replace_and_mark_text_in_range(
        &mut session,
        Some(0..1),
        "하",
        Some(1..1),
    )
    .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(0..1)
    );
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("하")
    );

    DocumentImeController::replace_and_mark_text_in_range(
        &mut session,
        Some(0..1),
        "한",
        Some(1..1),
    )
    .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(0..1)
    );
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("한")
    );

    DocumentImeController::replace_text_in_range(&mut session, Some(0..1), "한").unwrap();
    assert_eq!(DocumentImeController::marked_text_range(&session), None);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("한")
    );

    // Immediately compose next syllable: ㄱ -> 그 -> 글, then commit "글".
    DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "ㄱ", Some(1..1))
        .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(1..2)
    );
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("한ㄱ")
    );

    DocumentImeController::replace_and_mark_text_in_range(
        &mut session,
        Some(1..2),
        "그",
        Some(1..1),
    )
    .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(1..2)
    );
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("한그")
    );

    DocumentImeController::replace_and_mark_text_in_range(
        &mut session,
        Some(1..2),
        "글",
        Some(1..1),
    )
    .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(1..2)
    );
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("한글")
    );

    DocumentImeController::replace_text_in_range(&mut session, Some(1..2), "글").unwrap();
    assert_eq!(DocumentImeController::marked_text_range(&session), None);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("한글")
    );
}

#[test]
fn hangul_ime_cancel_on_clean_document_restores_clean_state() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!session.snapshot().dirty);

    DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "ㅎ", Some(1..1))
        .unwrap();
    DocumentImeController::replace_and_mark_text_in_range(
        &mut session,
        Some(0..1),
        "하",
        Some(1..1),
    )
    .unwrap();
    assert_eq!(
        DocumentImeController::marked_text_range(&session),
        Some(0..1)
    );

    DocumentImeController::unmark_text(&mut session).unwrap();
    assert_eq!(DocumentImeController::marked_text_range(&session), None);
    assert!(!session.snapshot().dirty);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&session).as_deref(),
        Some("")
    );
}

#[test]
fn hangul_ime_track_changes_wraps_commit_in_ins_and_undo_reverts_cleanly() {
    let mut tracked = build_ime_test_session(
        r#"<w:p><w:r><w:t xml:space="preserve">Hi </w:t></w:r></w:p>"#,
        "<w:trackRevisions/>",
    );
    assert!(DocumentImeController::set_selected_text_range(
        &mut tracked,
        3..3
    ));

    DocumentImeController::replace_and_mark_text_in_range(&mut tracked, None, "ㅎ", Some(1..1))
        .unwrap();
    DocumentImeController::replace_and_mark_text_in_range(
        &mut tracked,
        Some(3..4),
        "하",
        Some(1..1),
    )
    .unwrap();
    DocumentImeController::replace_and_mark_text_in_range(
        &mut tracked,
        Some(3..4),
        "한",
        Some(1..1),
    )
    .unwrap();
    DocumentImeController::replace_and_mark_text_in_range(
        &mut tracked,
        Some(3..4),
        "한ㄱ",
        Some(2..2),
    )
    .unwrap();
    DocumentImeController::replace_and_mark_text_in_range(
        &mut tracked,
        Some(3..5),
        "한글",
        Some(2..2),
    )
    .unwrap();
    assert!(tracked.ime().is_active());

    DocumentImeController::replace_text_in_range(&mut tracked, Some(3..5), "한글").unwrap();
    assert!(!tracked.ime().is_active());
    assert_eq!(DocumentImeController::marked_text_range(&tracked), None);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&tracked).as_deref(),
        Some("Hi 한글")
    );

    let p0 = tracked.store().body().index().paragraphs()[0];
    let para_tracked =
        rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
    let ins_el = para_tracked
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.kind == rocx_store::NodeKind::RevisionInsert)
        .expect("expected <w:ins> wrapping Hangul commit");
    assert_eq!(rocx_store::project_final_paragraph_text(ins_el), "한글");

    tracked
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let para_undone =
        rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
    assert_eq!(rocx_store::project_final_paragraph_text(para_undone), "Hi ");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&tracked).as_deref(),
        Some("Hi ")
    );
}
