use super::*;

#[test]
fn word_count_reports_lines_cursor_split_and_footnote_toggle() {
    use rocx_contracts::CommandId;
    use rocx_store::{LifecycleOp, NoteKind};

    use super::super::word_count_with_options;
    use crate::commands::CommandRequest;

    let mut session = blank_session();
    let p0 = para_ids(&session)[0];
    let main_part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Alpha beta".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: 10,
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("insert and split");
    let p1 = para_ids(&session)[1];
    session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "Gamma delta".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert second paragraph");

    // Caret between paragraph 1 and paragraph 2 (start of p1).
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: p1,
                utf16_offset: 0,
            },
        ))
        .expect("caret at start of p1");

    let wc = word_count_with_options(&session, true);
    assert_eq!(wc.words, 4);
    assert_eq!(wc.paragraphs, 2);
    assert!(wc.lines >= wc.paragraphs);
    assert_eq!(wc.words_before_cursor, 2);
    assert_eq!(wc.words_after_cursor, 2);
    assert_eq!(wc.words_before_cursor + wc.words_after_cursor, wc.words);
    assert_eq!(
        wc.chars_before_cursor + wc.chars_after_cursor,
        wc.chars_with_spaces
    );

    // Mid-paragraph cursor after "Alpha " splits within p0.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: p0,
                utf16_offset: 6,
            },
        ))
        .expect("caret after Alpha ");
    let wc_mid = word_count_with_options(&session, true);
    assert_eq!(wc_mid.words_before_cursor, 1);
    assert_eq!(wc_mid.words_after_cursor, 3);
    assert_eq!(
        wc_mid.chars_before_cursor + wc_mid.chars_after_cursor,
        wc_mid.chars_with_spaces
    );

    // Add a footnote and verify toggle changes totals.
    session
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Footnote,
                paragraph_id: p0,
                offset: 5,
                text: "Footnote extra words".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert footnote");

    let with_notes = word_count_with_options(&session, true);
    assert!(with_notes.include_footnotes_endnotes);
    assert_eq!(with_notes.words, 7);
    assert_eq!(with_notes.paragraphs, 3);
    assert!(with_notes.lines >= with_notes.paragraphs);

    let without_notes = word_count_with_options(&session, false);
    assert!(!without_notes.include_footnotes_endnotes);
    assert_eq!(without_notes.words, 4);
    assert_eq!(without_notes.paragraphs, 2);
    assert_ne!(with_notes.words, without_notes.words);

    // Command wiring accepts optional `includeNotes`.
    let cmd_out = session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.wordCount").unwrap(),
            serde_json::json!({ "includeNotes": false }),
        ))
        .expect("doc.wordCount");
    assert_eq!(cmd_out.data["words"], 4);
    assert_eq!(cmd_out.data["includeFootnotesEndnotes"], false);

    // Endnote + layout lines + cursor inside footnote edge cases.
    assert_endnote_layout_and_note_cursor(&mut session, p1);
}

#[test]
fn word_count_method_override_and_session_default_commands() {
    use rocx_contracts::{CommandId, WordCountMethod};

    use super::super::{compute_selection_word_count, compute_word_count, word_count_with_method};
    use crate::commands::CommandRequest;

    let mut session = blank_session();
    let p0 = para_ids(&session)[0];
    session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "state-of-the-art & 2026 コンピュータ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert");

    // Default session method is UAX #29.
    assert_eq!(session.word_count_method(), WordCountMethod::Uax29);
    assert_eq!(session.snapshot().word_count_method, WordCountMethod::Uax29);
    assert_eq!(session.snapshot().word_count, 6); // state, of, the, art, 2026, コンピュータ

    // Previewing another method via doc.wordCount does not mutate session default.
    let ms_out = session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.wordCount").unwrap(),
            serde_json::json!({ "method": "microsoftWord" }),
        ))
        .expect("doc.wordCount microsoftWord");
    assert_eq!(ms_out.data["method"], "microsoftWord");
    assert_eq!(ms_out.data["words"], 9); // state-of-the-art(1) + &(1) + 2026(1) + 6 Katakana
    assert_eq!(session.word_count_method(), WordCountMethod::Uax29);

    let lo_stats = word_count_with_method(&session, true, WordCountMethod::LibreOfficeWriter);
    assert_eq!(lo_stats.method, WordCountMethod::LibreOfficeWriter);
    assert_eq!(lo_stats.words, 8); // state-of-the-art(1) + 2026(1) + 6 Katakana (& ignored)

    let ws_stats = word_count_with_method(&session, true, WordCountMethod::Whitespace);
    assert_eq!(ws_stats.words, 4);

    let alpha_stats = word_count_with_method(&session, true, WordCountMethod::AlphabeticOnly);
    assert_eq!(alpha_stats.words, 5); // 2026 excluded

    // Invalid method is rejected cleanly.
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.wordCount").unwrap(),
                serde_json::json!({ "method": "bogus" }),
            ))
            .is_err()
    );

    // Changing session default via view.setWordCountMethod updates snapshot immediately without marking dirty.
    let was_dirty = session.snapshot().dirty;
    let set_out = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setWordCountMethod").unwrap(),
            serde_json::json!({ "method": "libreOfficeWriter" }),
        ))
        .expect("view.setWordCountMethod");
    assert!(set_out.changed);
    assert_eq!(set_out.data["method"], "libreOfficeWriter");
    assert_eq!(
        session.word_count_method(),
        WordCountMethod::LibreOfficeWriter
    );
    assert_eq!(session.snapshot().dirty, was_dirty);
    assert_eq!(session.snapshot().word_count, 8);
    assert_eq!(
        session.snapshot().word_count_method,
        WordCountMethod::LibreOfficeWriter
    );
    assert_eq!(compute_word_count(&session).words, 8);

    // Selection recomputation preserves base.method.
    let base = compute_word_count(&session);
    let main_part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: p0,
                    utf16_offset: 16,
                },
            )
            .expect("selection"),
        )
        .expect("select state-of-the-art");
    let sel_stats = compute_selection_word_count(&session, &base);
    assert!(sel_stats.has_selection);
    assert_eq!(sel_stats.selection_words, 1);

    // Invalid method on view.setWordCountMethod returns BadRequest.
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setWordCountMethod").unwrap(),
                serde_json::json!({ "method": "invalid" }),
            ))
            .is_err()
    );
}

#[test]
fn find_replace_regex_and_wildcard_expand_captures_atomically_with_tracked_changes() {
    use rocx_contracts::FindMatchMode;
    use rocx_store::{serialize_ooxml_part, validate_package_invariants};

    use super::super::{FindFormatFilter, ReplaceFormatSpec};

    let mut session = blank_session();
    let p0 = para_ids(&session)[0];
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "alpha 10 beta 20; Smith, Jane".to_owned(),
                },
                TreeDocOp::SetTrackRevisions { enabled: true },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup text and tracking");

    // 1. Regex find & replace with capture expansion ($2-$1) under Track Changes.
    let regex_opts = FindOptions {
        match_mode: FindMatchMode::Regex,
        find_format: Some(FindFormatFilter::default()),
        replace_format: Some(ReplaceFormatSpec::default()),
        ..Default::default()
    };
    let hits = find_all(&session, r"(\w+)\s+(\d+)", &regex_opts).expect("regex find");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].captures, vec!["alpha".to_owned(), "10".to_owned()]);
    assert_eq!(hits[1].captures, vec!["beta".to_owned(), "20".to_owned()]);

    let report =
        replace_all(&mut session, r"(\w+)\s+(\d+)", "$2-$1", &regex_opts).expect("regex replace");
    assert_eq!(report.replaced_count, 2);
    assert_eq!(para_text(&session, 0), "10-alpha 20-beta; Smith, Jane");
    let xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml.contains("<w:del "));
    assert!(xml.contains("<w:ins "));
    validate_package_invariants(session.package()).expect("valid package after regex replace");

    // Single undo restores all regex replacements atomically.
    assert!(session.undo().is_some());
    assert_eq!(para_text(&session, 0), "alpha 10 beta 20; Smith, Jane");

    // 2. Wildcard find & replace with capture expansion (\2 \1) under Track Changes.
    let wc_opts = FindOptions {
        match_mode: FindMatchMode::Wildcard,
        ..Default::default()
    };
    let wc_report =
        replace_all(&mut session, "(Smith), (Jane)", r"\2 \1", &wc_opts).expect("wildcard replace");
    assert_eq!(wc_report.replaced_count, 1);
    assert_eq!(para_text(&session, 0), "alpha 10 beta 20; Jane Smith");
    validate_package_invariants(session.package()).expect("valid package after wildcard replace");

    assert!(session.undo().is_some());
    assert_eq!(para_text(&session, 0), "alpha 10 beta 20; Smith, Jane");
}

#[test]
fn find_replace_by_formatting_and_style_works_with_and_without_query_text() {
    use rocx_store::validate_package_invariants;

    use super::super::{FindFormatFilter, ReplaceFormatSpec};

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                  <w:r><w:t xml:space="preserve">Note: </w:t></w:r>
                  <w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> plain</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading2"/></w:pPr>
                  <w:r><w:t>Note section two</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                  <w:r><w:rPr><w:b/></w:rPr><w:t>bold2</w:t></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
        rocx_store::WML_NS
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#,
        rocx_store::WML_NS
    );
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
        ),
    ])
    .expect("zip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).expect("pkg");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let ids = para_ids(&session);

    // 1. Empty query + find_format { bold: true } locates both bold spans.
    let bold_opts = FindOptions {
        find_format: Some(FindFormatFilter {
            bold: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    let bold_hits = find_all(&session, "", &bold_opts).expect("bold format scan");
    assert_eq!(bold_hits.len(), 2);
    assert_eq!(bold_hits[0].matched_text, "bold");
    assert_eq!(bold_hits[1].matched_text, "bold2");

    // 2. Non-empty query "Note" filtered by para_style_id = Heading1 finds only p0.
    let h1_opts = FindOptions {
        find_format: Some(FindFormatFilter {
            para_style_id: Some("Heading1".to_owned()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let h1_hits = find_all(&session, "Note", &h1_opts).expect("Heading1 Note scan");
    assert_eq!(h1_hits.len(), 1);
    assert_eq!(h1_hits[0].paragraph_id, ids[0]);

    // 3. Format-only replacement: Heading2 -> Heading3 + italic (empty query + empty replacement).
    let h2_to_h3_opts = FindOptions {
        find_format: Some(FindFormatFilter {
            para_style_id: Some("Heading2".to_owned()),
            ..Default::default()
        }),
        replace_format: Some(ReplaceFormatSpec {
            para_style_id: Some("Heading3".to_owned()),
            italic: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rep = replace_all(&mut session, "", "", &h2_to_h3_opts).expect("Heading2 -> Heading3");
    assert_eq!(rep.replaced_count, 1);
    assert_eq!(para_text(&session, 1), "Note section two");
    validate_package_invariants(session.package()).expect("valid package after format replace");

    let cascade = session.style_cascade();
    let p1 =
        rocx_store::ops::find_element_in_part(session.package().main_part(), ids[1]).expect("p1");
    let p1_ppr = p1
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")));
    let resolved_p1 = cascade.resolve_paragraph(None, p1_ppr.map(|v| &**v), None);
    assert_eq!(resolved_p1.style_id.as_deref(), Some("Heading3"));
    let r0 = p1
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.kind == rocx_store::NodeKind::Run)
        .expect("run");
    let rpr = r0
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")));
    let resolved_r0 = cascade.resolve_run(&resolved_p1.default_run_style, None, rpr.map(|v| &**v));
    assert!(resolved_r0.is_italic());

    // Single undo restores Heading2 and removes italic.
    assert!(session.undo().is_some());
    let p1_after_undo =
        rocx_store::ops::find_element_in_part(session.package().main_part(), ids[1])
            .expect("p1 undo");
    let p1_ppr_undo = p1_after_undo
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")));
    let resolved_undo =
        session
            .style_cascade()
            .resolve_paragraph(None, p1_ppr_undo.map(|v| &**v), None);
    assert_eq!(resolved_undo.style_id.as_deref(), Some("Heading2"));
}

#[test]
fn find_replace_in_comments_filters_by_author_replaces_atomically_and_respects_readonly() {
    use rocx_contracts::FindScope;
    use rocx_store::{
        DocumentProtectionEdit, LifecycleOp, StoreRejection, list_comments,
        validate_package_invariants,
    };

    let mut session = blank_session();
    let p0 = para_ids(&session)[0];
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Body todo text".to_owned(),
                },
                TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000010".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "AL".to_owned(),
                    date: "2026-11-26T00:00:00Z".to_owned(),
                    text: "Alice todo one and todo two".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 0,
                    end: 4,
                },
                TreeDocOp::CreateComment {
                    comment_id: "2".to_owned(),
                    para_id: "00000011".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "BB".to_owned(),
                    date: "2026-11-26T00:01:00Z".to_owned(),
                    text: "Bob todo note".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 5,
                    end: 9,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup body and comments");

    // 1. FindScope::Comments with author filter finds only Alice's comment matches.
    let alice_opts = FindOptions {
        scope: FindScope::Comments,
        comment_author: Some("Alice".to_owned()),
        ..Default::default()
    };
    let alice_hits = find_all(&session, "todo", &alice_opts).expect("find Alice comments");
    assert_eq!(alice_hits.len(), 2);
    assert!(
        alice_hits
            .iter()
            .all(|h| h.comment_id.as_deref() == Some("1")
                && h.comment_author.as_deref() == Some("Alice"))
    );

    // 2. FindScope::DocumentAndComments finds body + all comment matches.
    let both_opts = FindOptions {
        scope: FindScope::DocumentAndComments,
        ..Default::default()
    };
    let both_hits = find_all(&session, "todo", &both_opts).expect("find doc and comments");
    assert_eq!(both_hits.len(), 4);
    assert!(both_hits[0].comment_id.is_none());
    assert_eq!(both_hits[1].comment_id.as_deref(), Some("1"));
    assert_eq!(both_hits[3].comment_id.as_deref(), Some("2"));

    // 3. Replace all in Alice's comments updates both occurrences in one atomic undo step.
    let rep = replace_all(&mut session, "todo", "done", &alice_opts).expect("replace comments");
    assert_eq!(rep.replaced_count, 2);
    let comments_after = list_comments(session.package());
    assert_eq!(comments_after[0].text, "Alice done one and done two");
    assert_eq!(comments_after[1].text, "Bob todo note");
    assert_eq!(para_text(&session, 0), "Body todo text");
    validate_package_invariants(session.package()).expect("valid package after comment replace");

    // Single undo restores Alice's original comment text.
    assert!(session.undo().is_some());
    assert_eq!(
        list_comments(session.package())[0].text,
        "Alice todo one and todo two"
    );

    // 4. ReadOnly document protection rejects comment replacement cleanly.
    session
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("enable ReadOnly");
    let err = replace_all(&mut session, "todo", "done", &alice_opts)
        .expect_err("ReadOnly must reject comment replacement");
    assert!(matches!(
        err,
        CommandError::Rejected(StoreRejection::DocumentProtected)
    ));
}

#[test]
fn find_format_filter_and_replace_format_cover_all_fields_and_preserve_existing() {
    use rocx_contracts::FindMatchMode;
    use rocx_store::validate_package_invariants;

    use super::super::{FindFormatFilter, ReplaceFormatSpec};

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:pPr><w:pStyle w:val="Normal"/><w:jc w:val="center"/></w:pPr>
                  <w:r>
                    <w:rPr>
                      <w:rStyle w:val="Emph"/>
                      <w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/>
                      <w:sz w:val="28"/>
                      <w:color w:val="FF0000"/>
                      <w:highlight w:val="yellow"/>
                      <w:b/>
                      <w:u w:val="single"/>
                      <w:strike/>
                    </w:rPr>
                    <w:t>PartOne</w:t>
                  </w:r>
                  <w:r>
                    <w:rPr>
                      <w:rStyle w:val="Emph"/>
                      <w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/>
                      <w:sz w:val="28"/>
                      <w:color w:val="FF0000"/>
                      <w:highlight w:val="yellow"/>
                      <w:b/>
                      <w:u w:val="single"/>
                      <w:strike/>
                    </w:rPr>
                    <w:t>PartTwo</w:t>
                  </w:r>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:t>Hidden</w:t></w:r>
                  <w:r>
                    <w:rPr><w:b/><w:color w:val="FF0000"/></w:rPr>
                    <w:t>AfterVanish</w:t>
                  </w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="EmptyH2"/></w:pPr></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
        rocx_store::WML_NS
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="EmptyH2"><w:name w:val="EmptyH2"/></w:style>
              <w:style w:type="paragraph" w:styleId="TargetH3"><w:name w:val="TargetH3"/><w:rPr><w:b/></w:rPr></w:style>
              <w:style w:type="character" w:styleId="Emph"><w:name w:val="Emph"/><w:rPr><w:i/></w:rPr></w:style>
              <w:style w:type="character" w:styleId="StrongChar"><w:name w:val="StrongChar"/></w:style>
            </w:styles>"#,
        rocx_store::WML_NS
    );
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
        ),
    ])
    .expect("zip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).expect("pkg");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");

    // 1. Validate all-fields FindFormatFilter coalesces adjacent PartOne+PartTwo across runs.
    let full_filter = FindFormatFilter {
        bold: Some(true),
        italic: Some(true),
        underline: Some(true),
        strike: Some(true),
        font_family: Some("georgia".to_owned()),
        font_size_pt: Some(14.0),
        color_hex: Some("#ff0000".to_owned()),
        highlight: Some("yellow".to_owned()),
        para_style_id: Some("Normal".to_owned()),
        para_style_ids: None,
        char_style_id: Some("Emph".to_owned()),
        alignment: Some("center".to_owned()),
    };
    assert!(!full_filter.is_empty());
    full_filter.validate().expect("valid filter");

    let hits = find_all(
        &session,
        "",
        &FindOptions {
            match_mode: FindMatchMode::Regex,
            find_format: Some(full_filter),
            ..Default::default()
        },
    )
    .expect("coalesced format find");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].matched_text, "PartOnePartTwo");

    // 2. Bold scan splits cleanly across <w:vanish/> sentinel into two separate matches!
    let bold_hits = find_all(
        &session,
        "",
        &FindOptions {
            find_format: Some(FindFormatFilter {
                bold: Some(true),
                color_hex: Some("FF0000".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .expect("bold across vanish");
    assert_eq!(bold_hits.len(), 2);
    assert_eq!(bold_hits[0].matched_text, "PartOnePartTwo");
    assert_eq!(bold_hits[1].matched_text, "AfterVanish");

    // 3. Replace text + all ReplaceFormatSpec fields preserves non-overridden bold and clears highlight="none".
    let repl_spec = ReplaceFormatSpec {
        bold: Some(false),
        italic: Some(false),
        underline: Some(false),
        strike: Some(false),
        font_family: Some("Calibri".to_owned()),
        font_size_pt: Some(11.5),
        color_hex: Some("auto".to_owned()),
        highlight: Some("none".to_owned()),
        para_style_id: Some("TargetH3".to_owned()),
        char_style_id: Some("StrongChar".to_owned()),
        alignment: Some("justify".to_owned()),
    };
    assert!(!repl_spec.is_empty());
    repl_spec.validate().expect("valid replace spec");
    let rep = replace_match(
        &mut session,
        "Part(One)",
        "Item-$1",
        &FindOptions {
            match_mode: FindMatchMode::Regex,
            find_format: Some(FindFormatFilter {
                char_style_id: Some("Emph".to_owned()),
                ..Default::default()
            }),
            replace_format: Some(repl_spec),
            ..Default::default()
        },
    )
    .expect("replace with full spec")
    .expect("matched PartOne");
    assert_eq!(rep.matched_text, "PartOne");
    assert_eq!(para_text(&session, 0), "Item-OnePartTwoHiddenAfterVanish");
    validate_package_invariants(session.package()).expect("valid package");

    // Verify TargetH3 inherited bold was explicitly negated (bold=false), alignment=Both, color=None, highlight=None.
    let hits_auto = find_all(
        &session,
        "Item-One",
        &FindOptions {
            find_format: Some(FindFormatFilter {
                bold: Some(false),
                italic: Some(false),
                underline: Some(false),
                strike: Some(false),
                font_family: Some("Calibri".to_owned()),
                font_size_pt: Some(11.5),
                color_hex: Some("auto".to_owned()),
                highlight: Some("none".to_owned()),
                para_style_id: Some("TargetH3".to_owned()),
                para_style_ids: None,
                char_style_id: Some("StrongChar".to_owned()),
                alignment: Some("both".to_owned()),
            }),
            ..Default::default()
        },
    )
    .expect("find replaced formatting");
    assert_eq!(hits_auto.len(), 1);

    // 4. Empty paragraph style-only search & replace works too.
    let empty_rep = replace_all(
        &mut session,
        "",
        "",
        &FindOptions {
            find_format: Some(FindFormatFilter {
                para_style_id: Some("EmptyH2".to_owned()),
                ..Default::default()
            }),
            replace_format: Some(ReplaceFormatSpec {
                para_style_id: Some("TargetH3".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .expect("empty para style replace");
    assert_eq!(empty_rep.replaced_count, 1);

    // 5. Validation rejects malformed criteria cleanly.
    assert!(
        FindFormatFilter {
            font_size_pt: Some(0.0),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        FindFormatFilter {
            color_hex: Some("XYZ".to_owned()),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        ReplaceFormatSpec {
            highlight: Some("neon".to_owned()),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        ReplaceFormatSpec {
            alignment: Some("diagonal".to_owned()),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
}
