use super::*;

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

    use super::super::ReplaceFormatSpec;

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

    use super::super::{ReplaceFormatSpec, extract_run_elem_d8_props};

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
        find_format: Some(super::super::FindFormatFilter {
            para_style_ids: Some(vec!["Heading1".to_owned(), "Heading2".to_owned()]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let hits = find_all(&s, "Item", &multi_opts).expect("multi-style scan");
    assert_eq!(hits.len(), 2);
    assert_ne!(hits[0].paragraph_id, hits[1].paragraph_id);

    let empty_vec_filter = super::super::FindFormatFilter {
        para_style_ids: Some(Vec::new()),
        ..Default::default()
    };
    assert!(empty_vec_filter.is_empty());

    let too_many = super::super::FindFormatFilter {
        para_style_ids: Some((0..=128).map(|i| format!("Style{i}")).collect()),
        ..Default::default()
    };
    assert!(too_many.validate().is_err());
}
