use rocx_layout::CaretPosition;
use rocx_store::{
    OoxmlPackage, OoxmlProperty, StoryScope, TransactionOptions, TreeDocOp,
    project_final_paragraph_text,
};

use super::{FindOptions, compute_word_count, find_all, find_next, replace_all, replace_match};
use crate::error::CommandError;
use crate::limits::{MAX_FIND_MATCHES, MAX_FIND_PATTERN_BYTES};
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

fn blank_session() -> EditorSession {
    EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
        .expect("blank session")
}

fn para_ids(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
    session.store().body().index().paragraphs().to_vec()
}

fn para_text(session: &EditorSession, idx: usize) -> String {
    let part = session.package().main_part();
    let pid = para_ids(session)[idx];
    let elem = rocx_store::ops::find_element_in_part(part, pid).expect("paragraph");
    project_final_paragraph_text(elem)
}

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
    let fast_sel = super::compute_selection_word_count(&session, &base_collapsed);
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
    let fast_collapsed = super::compute_selection_word_count(&session, &wc_sel);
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

#[test]
fn word_count_reports_lines_cursor_split_and_footnote_toggle() {
    use rocx_contracts::CommandId;
    use rocx_store::{LifecycleOp, NoteKind};

    use super::word_count_with_options;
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

fn assert_endnote_layout_and_note_cursor(session: &mut EditorSession, p1: rocx_contracts::NodeId) {
    use rocx_store::{LifecycleOp, NoteKind};

    use super::word_count_with_options;

    session
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Endnote,
                paragraph_id: p1,
                offset: 5,
                text: "Endnote tail".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert endnote");
    let _ = session.ensure_layout().expect("layout");
    let laid_out = word_count_with_options(session, true);
    assert!(laid_out.pages >= 1);
    assert!(laid_out.lines >= laid_out.paragraphs);
    assert_eq!(laid_out.words, 9);

    let fn_part_id = rocx_contracts::PartId::new("word/footnotes.xml").unwrap();
    let fn_part = session.package().part(&fn_part_id).expect("footnotes part");
    let fn_note = fn_part
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|el| super::is_countable_note_element(el, "footnote"))
        .expect("countable footnote");
    let fn_para = fn_note
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|el| el.kind == rocx_store::NodeKind::Paragraph)
        .expect("footnote paragraph")
        .id;
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::NotesPart {
                note_kind: NoteKind::Footnote,
            },
            CaretPosition {
                part_id: fn_part_id,
                paragraph_id: fn_para,
                utf16_offset: 0,
            },
        ))
        .expect("caret in footnote");
    let in_note = word_count_with_options(session, true);
    assert_eq!(in_note.words_before_cursor, 4);
    assert_eq!(in_note.words_after_cursor, 5);
    assert_eq!(
        in_note.words_before_cursor + in_note.words_after_cursor,
        in_note.words
    );
    assert_eq!(
        in_note.chars_before_cursor + in_note.chars_after_cursor,
        in_note.chars_with_spaces
    );
}

#[test]
fn find_replace_regex_and_wildcard_expand_captures_atomically_with_tracked_changes() {
    use rocx_contracts::FindMatchMode;
    use rocx_store::{serialize_ooxml_part, validate_package_invariants};

    use super::{FindFormatFilter, ReplaceFormatSpec};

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

    use super::{FindFormatFilter, ReplaceFormatSpec};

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

    use super::{FindFormatFilter, ReplaceFormatSpec};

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

#[test]
fn find_replace_all_stories_and_comments_protection_work_atomically() {
    use rocx_contracts::{FindMatchMode, FindScope};
    use rocx_store::{
        DocumentProtectionEdit, LifecycleOp, NoteKind, StoreRejection, list_comments,
        validate_package_invariants,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{}" xmlns:r="{}">
              <w:body>
                <w:p><w:r><w:t>Body key here</w:t></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rId3"/><w:footerReference w:type="default" r:id="rId4"/></w:sectPr>
              </w:body>
            </w:document>"#,
        rocx_store::WML_NS,
        rocx_store::OPC_RELS_NS
    );
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{}"><w:p><w:r><w:t>Header key here</w:t></w:r></w:p></w:hdr>"#,
        rocx_store::WML_NS
    );
    let ftr_xml = format!(
        r#"<w:ftr xmlns:w="{}"><w:p><w:r><w:t>Footer key here</w:t></w:r></w:p></w:ftr>"#,
        rocx_store::WML_NS
    );
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/><Override PartName="/word/header1.xml" ContentType="{}"/><Override PartName="/word/footer1.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS,
        rocx_store::CONTENT_TYPE_HEADER,
        rocx_store::CONTENT_TYPE_FOOTER
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/><Relationship Id="rId3" Type="{}" Target="header1.xml"/><Relationship Id="rId4" Type="{}" Target="footer1.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS,
        rocx_store::REL_TYPE_HEADER,
        rocx_store::REL_TYPE_FOOTER
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
        ("word/footer1.xml".to_owned(), ftr_xml.as_bytes()),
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
    session
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Footnote,
                paragraph_id: p0,
                offset: 4,
                text: "Footnote key".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert footnote");
    session
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Endnote,
                paragraph_id: p0,
                offset: 4,
                text: "Endnote key".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert endnote");
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000020".to_owned(),
                author: "Alice".to_owned(),
                initials: "AL".to_owned(),
                date: "2026-11-26T00:00:00Z".to_owned(),
                text: "Comment key line1\nComment key line2".to_owned(),
                anchor_paragraph_id: p0,
                start: 0,
                end: 4,
            }],
            TransactionOptions::interactive(),
        )
        .expect("create multiline comment");

    // AllStories finds Body + Header + Footer + Footnote + Endnote (5 hits, excluding comments).
    let all_stories_opts = FindOptions {
        scope: FindScope::AllStories,
        whole_word: true,
        ..Default::default()
    };
    let story_hits = find_all(&session, "key", &all_stories_opts).expect("find all stories");
    assert_eq!(story_hits.len(), 5);

    let all_report =
        replace_all(&mut session, "key", "VAL", &all_stories_opts).expect("replace all stories");
    assert_eq!(all_report.replaced_count, 5);
    validate_package_invariants(session.package()).expect("valid package");
    assert!(session.undo().is_some());
    assert_eq!(
        find_all(&session, "key", &all_stories_opts)
            .expect("after undo")
            .len(),
        5
    );

    // Comments-only protection allows FindScope::Comments replacement, while rejecting story scopes.
    session
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::Comments,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("enable comments protection");
    assert!(matches!(
        replace_all(&mut session, "key", "VAL", &all_stories_opts),
        Err(CommandError::Rejected(StoreRejection::DocumentProtected))
    ));
    assert!(matches!(
        replace_all(
            &mut session,
            "key",
            "VAL",
            &FindOptions {
                scope: FindScope::DocumentAndComments,
                ..Default::default()
            }
        ),
        Err(CommandError::Rejected(StoreRejection::DocumentProtected))
    ));

    let comment_opts = FindOptions {
        scope: FindScope::Comments,
        match_mode: FindMatchMode::Regex,
        ..Default::default()
    };
    let c_next = find_next(&session, "key", &comment_opts)
        .expect("find_next comment")
        .expect("comment hit");
    assert_eq!(c_next.comment_id.as_deref(), Some("1"));

    let c_rep = replace_all(&mut session, r"(key)", "$1-OK", &comment_opts)
        .expect("comments protection allows comment edit");
    assert_eq!(c_rep.replaced_count, 2);
    assert_eq!(
        list_comments(session.package())[0].text,
        "Comment key-OK line1\nComment key-OK line2"
    );
}

#[test]
fn find_next_and_replace_match_document_and_comments_track_active_comment_and_wrap() {
    use rocx_contracts::FindScope;
    use rocx_store::{list_comments, validate_package_invariants};

    use super::ReplaceFormatSpec;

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
                    text: "alpha one alpha two".to_owned(),
                },
                TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000040".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "AL".to_owned(),
                    date: "2026-11-26T00:00:00Z".to_owned(),
                    text: "Comment alpha one".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 0,
                    end: 5,
                },
                TreeDocOp::CreateComment {
                    comment_id: "2".to_owned(),
                    para_id: "00000041".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "BB".to_owned(),
                    date: "2026-11-26T00:01:00Z".to_owned(),
                    text: "Comment alpha two".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 10,
                    end: 15,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup body and two comments");

    let opts_wrap = FindOptions {
        scope: FindScope::DocumentAndComments,
        wrap: true,
        ..Default::default()
    };
    let opts_no_wrap = FindOptions {
        scope: FindScope::DocumentAndComments,
        wrap: false,
        ..Default::default()
    };

    // Simulate cursor at start of body with a stale active_comment_id; after selecting first
    // story match, active_comment_id is cleared and stepping walks story -> comment 1 -> comment 2 -> wrap.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .expect("caret at 0");
    let h0 = find_next(&session, "alpha", &opts_wrap)
        .expect("find h0")
        .expect("story hit 0");
    assert!(h0.comment_id.is_none());
    assert_eq!(h0.start_utf16, 0);

    // Advance past story hit 0 -> story hit 1 -> comment 1 -> comment 2.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 15,
            },
        ))
        .expect("caret past story hits");
    let c1 = find_next(&session, "alpha", &opts_wrap)
        .expect("find c1")
        .expect("comment 1 hit");
    assert_eq!(c1.comment_id.as_deref(), Some("1"));

    session.set_active_comment_id(Some("1".to_owned()));
    let c2 = find_next(&session, "alpha", &opts_wrap)
        .expect("find c2")
        .expect("comment 2 hit");
    assert_eq!(c2.comment_id.as_deref(), Some("2"));

    // At last comment, wrap: false returns None while wrap: true wraps back to story hit 0!
    session.set_active_comment_id(Some("2".to_owned()));
    assert!(
        find_next(&session, "alpha", &opts_no_wrap)
            .expect("find_next no wrap at end")
            .is_none()
    );
    let wrapped = find_next(&session, "alpha", &opts_wrap)
        .expect("find_next wrap")
        .expect("wraps to story hit 0");
    assert!(wrapped.comment_id.is_none());
    assert_eq!(wrapped.start_utf16, 0);

    // replace_match under DocumentAndComments replaces the active comment match cleanly!
    session.set_active_comment_id(Some("1".to_owned()));
    let replaced_c1 = replace_match(&mut session, "alpha", "omega", &opts_wrap)
        .expect("replace active comment in DocumentAndComments")
        .expect("replaced comment 1");
    assert_eq!(replaced_c1.comment_id.as_deref(), Some("1"));
    assert_eq!(
        list_comments(session.package())[0].text,
        "Comment omega one"
    );
    assert_eq!(para_text(&session, 0), "alpha one alpha two");

    // Format-only replace_match skips active comment (unformattable) and formats story hit instead.
    let fmt_only_opts = FindOptions {
        scope: FindScope::DocumentAndComments,
        replace_format: Some(ReplaceFormatSpec {
            bold: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    session.set_active_comment_id(Some("2".to_owned()));
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .expect("caret at 0");
    let fmt_hit = replace_match(&mut session, "alpha", "", &fmt_only_opts)
        .expect("format-only skips comment")
        .expect("formats story match");
    assert!(fmt_hit.comment_id.is_none());
    assert!(session.active_comment_id().is_none());
    validate_package_invariants(session.package()).expect("valid package");
}

#[test]
fn whole_run_find_replace_preserves_base_run_formatting_and_overlays_partial_format() {
    use rocx_contracts::{FontVariationCoord, OpenTypeLigatures};
    use rocx_store::{
        MC_NS, OoxmlNode, ROCX_EXT_NS, W14_NS, WML_NS, ops::find_element_in_part,
        read_rpr_opentype, read_rpr_variations, validate_package_invariants,
    };

    use super::{ReplaceFormatSpec, extract_run_elem_d8_props};

    let build_session = |doc_xml: &str, settings_xml: &str| -> EditorSession {
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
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
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
    };

    // 1. Whole-run replacement with replace_format: None preserves bold, color, Georgia, OpenType, and variations.
    let doc1 = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}" mc:Ignorable="w14 rocx">
  <w:body>
    <w:p>
      <w:r><w:t xml:space="preserve">Prefix </w:t></w:r>
      <w:r>
        <w:rPr>
          <w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/>
          <w:b/>
          <w:color w:val="FF0000"/>
          <w14:ligatures w14:val="standard"/>
          <rocx:fontVars><rocx:axis tag="wght" val="650"/></rocx:fontVars>
        </w:rPr>
        <w:t>TODO</w:t>
      </w:r>
    </w:p>
  </w:body>
</w:document>"#
    );
    let settings_plain = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let mut s1 = build_session(&doc1, &settings_plain);
    replace_match(&mut s1, "TODO", "DONE", &FindOptions::default())
        .expect("replace TODO")
        .expect("matched TODO");
    assert_eq!(para_text(&s1, 0), "Prefix DONE");
    let p0 = para_ids(&s1)[0];
    let p0_el = find_element_in_part(s1.package().main_part(), p0).unwrap();
    let done_run = p0_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.is_wml("r"))
        .unwrap();
    let done_rpr = done_run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .expect("DONE run must preserve rPr");
    let d8 = extract_run_elem_d8_props(done_run);
    assert!(
        d8.iter().any(|p| p.local_name == "b"),
        "missing bold: {d8:?}"
    );
    assert!(
        d8.iter().any(|p| p.local_name == "color"
            && p.attributes
                .iter()
                .any(|(k, v)| k == "val" && v == "FF0000")),
        "missing FF0000 color: {d8:?}"
    );
    assert!(
        d8.iter().any(|p| p.local_name == "rFonts"
            && p.attributes
                .iter()
                .any(|(k, v)| k == "ascii" && v == "Georgia")),
        "missing Georgia rFonts: {d8:?}"
    );
    assert_eq!(
        read_rpr_opentype(done_rpr).ligatures,
        Some(OpenTypeLigatures::Standard)
    );
    assert_eq!(
        read_rpr_variations(done_rpr),
        vec![FontVariationCoord::new(*b"wght", 650.0).unwrap()]
    );
    validate_package_invariants(s1.package()).expect("valid pkg 1");

    // 2. Partial replaceFormat adds italic while keeping bold and FF0000, and bold: Some(false) clears bold while keeping color.
    let doc2 = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:r><w:t xml:space="preserve">Prefix </w:t></w:r>
      <w:r><w:rPr><w:b/><w:color w:val="FF0000"/></w:rPr><w:t>TODO</w:t></w:r>
    </w:p>
  </w:body>
</w:document>"#
    );
    let mut s2 = build_session(&doc2, &settings_plain);
    replace_match(
        &mut s2,
        "TODO",
        "DONE",
        &FindOptions {
            replace_format: Some(ReplaceFormatSpec {
                italic: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .expect("partial replace")
    .expect("matched TODO");
    let p2_el = find_element_in_part(s2.package().main_part(), para_ids(&s2)[0]).unwrap();
    let r2 = p2_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.is_wml("r"))
        .unwrap();
    let d8_2 = extract_run_elem_d8_props(r2);
    assert!(
        d8_2.iter().any(|p| p.local_name == "b"),
        "missing bold: {d8_2:?}"
    );
    assert!(
        d8_2.iter().any(|p| p.local_name == "i"),
        "missing italic: {d8_2:?}"
    );
    assert!(
        d8_2.iter().any(|p| p.local_name == "color"
            && p.attributes
                .iter()
                .any(|(k, v)| k == "val" && v == "FF0000")),
        "missing color: {d8_2:?}"
    );

    replace_match(
        &mut s2,
        "DONE",
        "FINAL",
        &FindOptions {
            replace_format: Some(ReplaceFormatSpec {
                bold: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .expect("clear bold replace")
    .expect("matched DONE");
    let p2_after = find_element_in_part(s2.package().main_part(), para_ids(&s2)[0]).unwrap();
    let r2_after = p2_after
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.is_wml("r"))
        .unwrap();
    let d8_2_after = extract_run_elem_d8_props(r2_after);
    assert!(
        !d8_2_after.iter().any(|p| p.local_name == "b"),
        "bold should be cleared: {d8_2_after:?}"
    );
    assert!(d8_2_after.iter().any(|p| p.local_name == "i"));
    assert!(d8_2_after.iter().any(|p| p.local_name == "color"));
    validate_package_invariants(s2.package()).expect("valid pkg 2");

    // 3. Tracked whole-run replacement preserves bold and color on <w:ins><w:r>.
    let settings_tracked =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let mut s3 = build_session(&doc2, &settings_tracked);
    replace_match(&mut s3, "TODO", "DONE", &FindOptions::default())
        .expect("tracked replace")
        .expect("matched TODO tracked");
    let p3_el = find_element_in_part(s3.package().main_part(), para_ids(&s3)[0]).unwrap();
    let ins_run = p3_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("ins"))
        .flat_map(|ins| ins.children.iter().filter_map(OoxmlNode::as_element))
        .find(|e| e.is_wml("r"))
        .expect("inserted run under w:ins");
    let d8_3 = extract_run_elem_d8_props(ins_run);
    assert!(
        d8_3.iter().any(|p| p.local_name == "b"),
        "tracked <w:ins> missing bold: {d8_3:?}"
    );
    assert!(
        d8_3.iter().any(|p| p.local_name == "color"
            && p.attributes
                .iter()
                .any(|(k, v)| k == "val" && v == "FF0000")),
        "tracked <w:ins> missing FF0000 color: {d8_3:?}"
    );
    validate_package_invariants(s3.package()).expect("valid pkg 3");
}

#[test]
fn find_format_filter_supports_multiple_para_style_ids_and_validates_bounds() {
    let mut s = blank_session();
    for (id, name) in [("Heading1", "Heading 1"), ("Heading2", "Heading 2")] {
        s.execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("style.create").unwrap(),
            serde_json::json!({
                "styleId": id,
                "name": name,
                "type": "paragraph",
                "basedOn": "Normal",
                "next": "Normal"
            }),
        ))
        .unwrap();
    }
    s.execute_command(crate::commands::CommandRequest::new(
        rocx_contracts::CommandId::new("style.apply").unwrap(),
        serde_json::json!({ "styleId": "Heading1" }),
    ))
    .unwrap();
    s.execute_command(crate::commands::CommandRequest::new(
        rocx_contracts::CommandId::new("edit.insertText").unwrap(),
        serde_json::json!({ "text": "Item A" }),
    ))
    .unwrap();
    s.execute_command(crate::commands::CommandRequest::new(
        rocx_contracts::CommandId::new("edit.splitParagraph").unwrap(),
        serde_json::json!({ "tailStyleId": "Normal" }),
    ))
    .unwrap();
    s.execute_command(crate::commands::CommandRequest::new(
        rocx_contracts::CommandId::new("edit.insertText").unwrap(),
        serde_json::json!({ "text": "Item B" }),
    ))
    .unwrap();
    s.execute_command(crate::commands::CommandRequest::new(
        rocx_contracts::CommandId::new("edit.splitParagraph").unwrap(),
        serde_json::json!({ "tailStyleId": "Heading2" }),
    ))
    .unwrap();
    s.execute_command(crate::commands::CommandRequest::new(
        rocx_contracts::CommandId::new("edit.insertText").unwrap(),
        serde_json::json!({ "text": "Item C" }),
    ))
    .unwrap();

    let multi_opts = FindOptions {
        find_format: Some(super::FindFormatFilter {
            para_style_ids: Some(vec!["Heading1".to_owned(), "Heading2".to_owned()]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let hits = find_all(&s, "Item", &multi_opts).expect("multi-style scan");
    assert_eq!(hits.len(), 2);
    assert_ne!(hits[0].paragraph_id, hits[1].paragraph_id);

    let empty_vec_filter = super::FindFormatFilter {
        para_style_ids: Some(Vec::new()),
        ..Default::default()
    };
    assert!(empty_vec_filter.is_empty());

    let too_many = super::FindFormatFilter {
        para_style_ids: Some((0..=128).map(|i| format!("Style{i}")).collect()),
        ..Default::default()
    };
    assert!(too_many.validate().is_err());
}
