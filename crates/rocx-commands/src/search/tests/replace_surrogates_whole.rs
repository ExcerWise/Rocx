use super::*;

#[test]
fn find_replace_all_handles_surrogates_whole_word_and_single_undo() {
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
                    text: "😀 foo foo_bar Foo hidden".to_owned(),
                },
                TreeDocOp::SetRunProperties {
                    paragraph_id: p0,
                    start: 2,
                    end: 20,
                    properties: vec![OoxmlProperty::flag("b")],
                },
                TreeDocOp::InsertTable {
                    anchor_block_id: p0,
                    insert_after: true,
                    rows: 1,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup text and table");

    let ids = para_ids(&session);
    let cell_p = ids[1];
    let cell2_p = ids[2];
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: cell_p,
                    offset: 0,
                    text: "😀 FOO in cell".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: cell2_p,
                    offset: 0,
                    text: "SecretText".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("populate table cells");

    let p_vanish_id = ids[2];
    assert!(
        find_all(&session, "SecretText", &FindOptions::default())
            .expect("find cell2")
            .iter()
            .all(|m| m.paragraph_id == p_vanish_id)
    );

    // 1. Emoji + UTF-16 offset accuracy: "😀 " = 3 UTF-16 units, so first "foo" starts at 3..6.
    let matches_case = find_all(
        &session,
        "Foo",
        &FindOptions {
            match_case: true,
            whole_word: true,
            ..Default::default()
        },
    )
    .expect("case-sensitive whole word find");
    assert_eq!(matches_case.len(), 1);
    assert_eq!(matches_case[0].paragraph_id, p0);
    // "😀 foo foo_bar " = 2 + 1 + 3 + 1 + 7 + 1 = 15 -> "Foo" at 15..18
    assert_eq!(
        (matches_case[0].start_utf16, matches_case[0].end_utf16),
        (15, 18)
    );

    // 2. Case-insensitive whole word across body paragraph + table cell paragraph.
    let matches_ci_ww = find_all(
        &session,
        "foo",
        &FindOptions {
            match_case: false,
            whole_word: true,
            ..Default::default()
        },
    )
    .expect("case-insensitive whole word find");
    assert_eq!(matches_ci_ww.len(), 3);
    assert_eq!(
        (matches_ci_ww[0].start_utf16, matches_ci_ww[0].end_utf16),
        (3, 6)
    );
    assert_eq!(
        (matches_ci_ww[1].start_utf16, matches_ci_ww[1].end_utf16),
        (15, 18)
    );
    assert_eq!(matches_ci_ww[2].paragraph_id, cell_p);
    assert_eq!(
        (matches_ci_ww[2].start_utf16, matches_ci_ww[2].end_utf16),
        (3, 6)
    );

    // 3. Emoji search checks exact UTF-16 surrogate lengths.
    let emoji_matches = find_all(&session, "😀", &FindOptions::default()).expect("emoji search");
    assert_eq!(emoji_matches.len(), 2);
    assert_eq!(
        (emoji_matches[0].start_utf16, emoji_matches[0].end_utf16),
        (0, 2)
    );

    // 4. Atomic single-undo replace_all across same paragraph (2 matches) + table cell (1 match).
    let report = replace_all(
        &mut session,
        "foo",
        "BAR",
        &FindOptions {
            match_case: false,
            whole_word: true,
            ..Default::default()
        },
    )
    .expect("replace_all");
    assert_eq!(report.replaced_count, 3);
    assert!(!report.truncated);
    assert_eq!(para_text(&session, 0), "😀 BAR foo_bar BAR hidden");
    assert_eq!(para_text(&session, 1), "😀 BAR in cell");

    // Single undo restores ALL 3 replacements at once!
    assert!(session.undo().is_some());
    assert_eq!(para_text(&session, 0), "😀 foo foo_bar Foo hidden");
    assert_eq!(para_text(&session, 1), "😀 FOO in cell");

    // 5. find_next wrap-around + replace_match.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 16,
            },
        ))
        .expect("caret near end of p0");
    let next = find_next(
        &session,
        "foo",
        &FindOptions {
            match_case: false,
            whole_word: true,
            wrap: true,
            story: None,
            ..Default::default()
        },
    )
    .expect("find_next")
    .expect("should match table cell");
    assert_eq!(next.paragraph_id, cell_p);
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id.clone(),
                    paragraph_id: cell_p,
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: cell_p,
                    utf16_offset: 6,
                },
            )
            .expect("selection"),
        )
        .expect("caret after cell match");
    let wrapped = find_next(
        &session,
        "foo",
        &FindOptions {
            match_case: false,
            whole_word: true,
            wrap: true,
            story: None,
            ..Default::default()
        },
    )
    .expect("find_next wrap")
    .expect("wraps to first match");
    assert_eq!(wrapped.paragraph_id, p0);
    assert_eq!(wrapped.start_utf16, 3);

    // replace_match replaces next match cleanly.
    let replaced = replace_match(
        &mut session,
        "foo",
        "QUX",
        &FindOptions {
            match_case: true,
            whole_word: true,
            wrap: true,
            story: None,
            ..Default::default()
        },
    )
    .expect("replace_match")
    .expect("replaced first lowercase foo");
    assert_eq!(replaced.start_utf16, 3);
    assert_eq!(para_text(&session, 0), "😀 QUX foo_bar Foo hidden");
}

#[test]
fn find_caps_matches_and_rejects_empty_or_oversized_patterns() {
    let mut session = blank_session();
    let p0 = para_ids(&session)[0];
    let repeated = "x ".repeat(MAX_FIND_MATCHES + 50);
    session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: repeated,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert many words");

    assert!(matches!(
        find_all(&session, "", &FindOptions::default()),
        Err(CommandError::BadRequest(_))
    ));
    let too_big = "a".repeat(MAX_FIND_PATTERN_BYTES + 1);
    assert!(matches!(
        find_all(&session, &too_big, &FindOptions::default()),
        Err(CommandError::BadRequest(_) | CommandError::PayloadTooLarge(_))
    ));

    let found = find_all(&session, "x", &FindOptions::default()).expect("capped find");
    assert_eq!(found.len(), MAX_FIND_MATCHES);

    let report =
        replace_all(&mut session, "x", "y", &FindOptions::default()).expect("capped replace");
    assert_eq!(report.replaced_count, MAX_FIND_MATCHES);
    assert!(report.truncated);
}

#[test]
fn word_count_counts_document_selection_and_excludes_vanish() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">One two </w:t></w:r>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:t xml:space="preserve">HiddenWord </w:t></w:r>
                  <w:r><w:t>three</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>four</w:t></w:r></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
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
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS);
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
    .expect("zip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).expect("pkg");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let p0 = para_ids(&session)[0];
    let main_part_id = session.package().main_part_id().clone();

    let wc = compute_word_count(&session);
    assert_eq!(wc.words, 4);
    assert_eq!(wc.paragraphs, 2);
    assert!(!wc.has_selection);

    // Hidden text is excluded from find_all and visible offsets after <w:vanish/> stay exact.
    assert!(
        find_all(&session, "HiddenWord", &FindOptions::default())
            .expect("find hidden")
            .is_empty()
    );
    let visible_after_vanish =
        find_all(&session, "three", &FindOptions::default()).expect("find visible after vanish");
    assert_eq!(visible_after_vanish.len(), 1);
    assert_eq!(
        (
            visible_after_vanish[0].start_utf16,
            visible_after_vanish[0].end_utf16
        ),
        (19, 24)
    );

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
                    utf16_offset: 24,
                },
            )
            .expect("selection"),
        )
        .expect("select p0 including vanish run");
    let wc_sel = compute_word_count(&session);
    assert!(wc_sel.has_selection);
    assert_eq!(wc_sel.selection_words, 3);
    assert_eq!(wc_sel.selection_chars_no_spaces, 11);
    assert_eq!(wc_sel.selection_paragraphs, 1);

    let base_collapsed = crate::WordCountStats {
        has_selection: false,
        selection_words: 0,
        selection_chars_with_spaces: 0,
        selection_chars_no_spaces: 0,
        selection_paragraphs: 0,
        ..wc_sel
    };
    let fast_sel = super::super::compute_selection_word_count(&session, &base_collapsed);
    assert_eq!(fast_sel.words, wc_sel.words);
    assert_eq!(fast_sel.chars_with_spaces, wc_sel.chars_with_spaces);
    assert_eq!(fast_sel.chars_no_spaces, wc_sel.chars_no_spaces);
    assert_eq!(fast_sel.paragraphs, wc_sel.paragraphs);
    assert_eq!(fast_sel.has_selection, wc_sel.has_selection);
    assert_eq!(fast_sel.selection_words, wc_sel.selection_words);
    assert_eq!(
        fast_sel.selection_chars_with_spaces,
        wc_sel.selection_chars_with_spaces
    );
    assert_eq!(
        fast_sel.selection_chars_no_spaces,
        wc_sel.selection_chars_no_spaces
    );
    assert_eq!(fast_sel.selection_paragraphs, wc_sel.selection_paragraphs);

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .expect("collapse selection");
    let full_collapsed = compute_word_count(&session);
    let fast_collapsed = super::super::compute_selection_word_count(&session, &wc_sel);
    assert!(!fast_collapsed.has_selection);
    assert_eq!(
        fast_collapsed.selection_words,
        full_collapsed.selection_words
    );
    assert_eq!(
        fast_collapsed.selection_chars_with_spaces,
        full_collapsed.selection_chars_with_spaces
    );
    assert_eq!(
        fast_collapsed.selection_chars_no_spaces,
        full_collapsed.selection_chars_no_spaces
    );
    assert_eq!(
        fast_collapsed.selection_paragraphs,
        full_collapsed.selection_paragraphs
    );
}

#[test]
fn replace_all_clamps_collapsed_caret_when_text_shrinks() {
    let mut session = blank_session();
    let p0 = para_ids(&session)[0];
    let main_part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "longword longword".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert text");
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: p0,
                utf16_offset: 17,
            },
        ))
        .expect("collapsed caret at end");

    let report = replace_all(&mut session, "longword", "x", &FindOptions::default())
        .expect("shrinking replace_all");
    assert_eq!(report.replaced_count, 2);
    assert_eq!(para_text(&session, 0), "x x");
    assert!(session.selection().is_caret_collapsed());
    assert_eq!(session.selection().focus().utf16_offset, 3);
}

#[test]
fn nested_vanish_pict_page_break_and_greek_sigma_folding_align() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Alpha </w:t></w:r>
                  <w:hyperlink w:anchor="top"><w:r><w:rPr><w:vanish/></w:rPr><w:t xml:space="preserve">LinkHidden </w:t></w:r><w:r><w:t>Beta</w:t></w:r></w:hyperlink>
                  <w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:rPr><w:vanish/></w:rPr><w:t>InsHidden</w:t></w:r></w:ins>
                  <w:sdt><w:sdtContent><w:r><w:rPr><w:vanish/></w:rPr><w:t>SdtHidden</w:t></w:r><w:r><w:t xml:space="preserve"> Gamma</w:t></w:r></w:sdtContent></w:sdt>
                  <w:r><w:pict/></w:r>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:br w:type="page"/></w:r>
                  <w:r><w:t xml:space="preserve"> ΛΟΓΟΣ </w:t></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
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
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
        ),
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
    let p0 = para_ids(&session)[0];
    let main_part_id = session.package().main_part_id().clone();
    let full_u16 = para_text(&session, 0).encode_utf16().count();

    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: p0,
                    utf16_offset: u32::try_from(full_u16).unwrap(),
                },
            )
            .expect("selection"),
        )
        .expect("select entire paragraph");

    let wc = compute_word_count(&session);
    // Visible words: Alpha, Beta, Gamma, ΛΟΓΟΣ -> 4 (nested vanish runs excluded in both doc and selection!).
    assert_eq!(wc.words, 4);
    assert_eq!(wc.selection_words, 4);
    assert_eq!(wc.chars_no_spaces, wc.selection_chars_no_spaces);

    // Case-insensitive search for uppercase Greek word ending in Σ matches ΛΟΓΟΣ at exact offset!
    let greek_hits = find_all(&session, "ΛΟΓΟΣ", &FindOptions::default()).expect("greek find");
    assert_eq!(greek_hits.len(), 1);
    assert_eq!(greek_hits[0].matched_text, "ΛΟΓΟΣ");
    let projected = para_text(&session, 0);
    let expected_u16 = projected
        .find("ΛΟΓΟΣ")
        .map(|b| projected[..b].encode_utf16().count())
        .unwrap();
    assert_eq!(greek_hits[0].start_utf16, expected_u16);
}

#[test]
fn find_and_replace_align_with_markup_mode_and_tracked_authoring() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">alpha </w:delText></w:r></w:del>
                  <w:ins w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">beta </w:t></w:r></w:ins>
                  <w:r><w:t>alpha</w:t></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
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
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(
                r#"<w:settings xmlns:w="{}"><w:trackRevisions/></w:settings>"#,
                rocx_store::WML_NS
            )
            .as_bytes(),
        ),
    ])
    .expect("zip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).expect("pkg");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let p0 = para_ids(&session)[0];

    // Default SessionConfig uses NoMarkup: only live "alpha" at 10..15 ("Keep " + "beta ").
    let no_markup_hits =
        find_all(&session, "alpha", &FindOptions::default()).expect("find nomarkup");
    assert_eq!(no_markup_hits.len(), 1);
    assert_eq!(
        (no_markup_hits[0].start_utf16, no_markup_hits[0].end_utf16),
        (10, 15)
    );

    // In AllMarkup, find_all locates BOTH deleted "alpha" (at 5..10) and live "alpha" (at 16..21).
    session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let all_hits = find_all(&session, "alpha", &FindOptions::default()).expect("find all");
    assert_eq!(all_hits.len(), 2);
    assert_eq!((all_hits[0].start_utf16, all_hits[0].end_utf16), (5, 10));
    assert_eq!((all_hits[1].start_utf16, all_hits[1].end_utf16), (16, 21));

    // In Original mode, <w:ins> is hidden so live "alpha" moves left to offset 11..16.
    session.set_markup_mode(rocx_contracts::MarkupViewMode::Original);
    let orig_hits = find_all(&session, "alpha", &FindOptions::default()).expect("find orig");
    assert_eq!(orig_hits.len(), 2);
    assert_eq!((orig_hits[0].start_utf16, orig_hits[0].end_utf16), (5, 10));
    assert_eq!((orig_hits[1].start_utf16, orig_hits[1].end_utf16), (11, 16));

    // Switching back to AllMarkup, replace_all skips deleted-only "alpha" and tracks replacing live "alpha".
    session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let report =
        replace_all(&mut session, "alpha", "gamma", &FindOptions::default()).expect("replace_all");
    assert_eq!(report.replaced_count, 1);
    assert_eq!(para_text(&session, 0), "Keep beta gamma");
    let para = rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    let proj_all = session.project_paragraph_text(para);
    assert!(proj_all.contains("alpha "));
    assert!(proj_all.contains("gamma"));

    // Undo restores the tracked replacement cleanly.
    assert!(session.undo().is_some());
    assert_eq!(para_text(&session, 0), "Keep beta alpha");
}

#[test]
fn block_deleted_paragraphs_project_and_search_across_markup_modes() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p><w:r><w:t>KeepLive</w:t></w:r></w:p>
                <w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z">
                  <w:p><w:r><w:delText>DeletedBlockWord</w:delText></w:r></w:p>
                </w:del>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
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
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
        ),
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
    let del_pid = para_ids(&session)[1];

    for hidden_mode in [
        rocx_contracts::MarkupViewMode::NoMarkup,
        rocx_contracts::MarkupViewMode::SimpleMarkup,
    ] {
        session.set_markup_mode(hidden_mode);
        let del_para =
            rocx_store::ops::find_element_in_part(session.package().main_part(), del_pid).unwrap();
        assert_eq!(session.project_paragraph_text(del_para), "");
        assert!(
            find_all(&session, "DeletedBlockWord", &FindOptions::default())
                .expect("find hidden")
                .is_empty()
        );
    }

    for visible_mode in [
        rocx_contracts::MarkupViewMode::AllMarkup,
        rocx_contracts::MarkupViewMode::Original,
    ] {
        session.set_markup_mode(visible_mode);
        let del_para =
            rocx_store::ops::find_element_in_part(session.package().main_part(), del_pid).unwrap();
        assert_eq!(session.project_paragraph_text(del_para), "DeletedBlockWord");
        let hits = find_all(&session, "DeletedBlockWord", &FindOptions::default())
            .expect("find block del");
        assert_eq!(hits.len(), 1, "expected hit in {visible_mode:?}");
        assert_eq!(hits[0].paragraph_id, del_pid);
        assert_eq!((hits[0].start_utf16, hits[0].end_utf16), (0, 16));
        assert_eq!(hits[0].matched_text, "DeletedBlockWord");
    }

    // Hidden author filter in AllMarkup hides the deleted paragraph again.
    session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let mut hide_bob = rocx_contracts::MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    session.set_markup_filter(hide_bob);
    let del_para =
        rocx_store::ops::find_element_in_part(session.package().main_part(), del_pid).unwrap();
    assert_eq!(session.project_paragraph_text(del_para), "");
    assert!(
        find_all(&session, "DeletedBlockWord", &FindOptions::default())
            .expect("find filtered")
            .is_empty()
    );
}
