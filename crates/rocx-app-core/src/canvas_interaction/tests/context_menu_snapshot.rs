use super::*;

#[test]
fn context_menu_snapshot_populates_synonyms_and_grammar_rule_actions() {
    use rocx_commands::DocumentSelection;
    use rocx_layout::CaretPosition;
    use rocx_proof::ProofCategory;
    use rocx_store::StoryScope;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "happy the the hte" }),
        ))
        .unwrap();

    // Caret on "happy" (offset 2): populates top 5 synonyms without grammar/spelling issue.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    let syn_snap = super::super::build_context_menu_snapshot(&mut session);
    assert_eq!(syn_snap.synonym_word.as_deref(), Some("happy"));
    assert!(!syn_snap.synonyms.is_empty());
    assert!(syn_snap.synonyms.len() <= 5);
    assert!(syn_snap.spelling_word.is_none());
    assert!(syn_snap.grammar_issue.is_none());

    // Caret on "the the" (offset 11): populates grammar issue (not misspelling).
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 11,
            },
        ))
        .unwrap();
    let gram_snap = super::super::build_context_menu_snapshot(&mut session);
    assert!(gram_snap.spelling_word.is_none());
    let issue = gram_snap.grammar_issue.expect("grammar issue at caret");
    assert_eq!(issue.category, ProofCategory::Grammar);
    assert_eq!(issue.rule_code, "grammar.repeated_word");
    assert!(!issue.message.is_empty());
    assert!(!issue.suggestions.is_empty());

    // Caret on "hte" (offset 15): populates spelling_word & suggestions.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 15,
            },
        ))
        .unwrap();
    let sp_snap = super::super::build_context_menu_snapshot(&mut session);
    assert_eq!(sp_snap.spelling_word.as_deref(), Some("hte"));
    assert!(!sp_snap.suggestions.is_empty());
    assert!(sp_snap.grammar_issue.is_none());
}

#[test]
fn context_menu_snapshot_captures_compliance_issue_with_context() {
    use rocx_commands::DocumentSelection;
    use rocx_contracts::ComplianceDomain;
    use rocx_layout::CaretPosition;
    use rocx_store::StoryScope;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "The colour and centre in the draft work." }),
        ))
        .unwrap();
    // Caret on "colour" (offset 6).
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 6,
            },
        ))
        .unwrap();
    let snap = super::super::build_context_menu_snapshot(&mut session);
    let comp = snap
        .compliance_issue
        .expect("compliance issue captured at caret");
    assert_eq!(comp.domain, ComplianceDomain::Orthography);
    assert_eq!(comp.language, "en-US");
    assert_eq!(comp.current_text, "colour");
    assert_eq!(comp.context_before, "The ");
    assert!(comp.context_after.starts_with(" and centre"));
    assert!(!comp.rule_title.is_empty());
    assert!(!comp.source_ref.is_empty());
    assert_ne!(comp.occurrence_hash, 0);
    assert!(comp.suggestions.iter().any(|s| s == "color"));
}

#[test]
fn subdocument_hit_test_and_selection_focuses_anchor_node_for_wrapped_and_bare_subdocs() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, RELS_NS, WML_NS,
        write_zip_deterministic,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/>
                <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch2.docx" TargetMode="External"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:r><w:t>Intro</w:t></w:r></w:p>
                <w:p><w:subDoc r:id="rId10"/></w:p>
                <w:subDoc r:id="rId11"/>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let subdoc_boxes: Vec<_> = layout.pages[0]
        .columns
        .iter()
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            rocx_layout::BlockBox::SubDocument(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(subdoc_boxes.len(), 2);

    let paras = session.store().body().index().paragraphs().to_vec();
    // Clicking the wrapped <w:p><w:subDoc/></w:p> selects its enclosing <w:p> (paras[1]).
    let pt1 = (
        subdoc_boxes[0].rect.x0 + 10.0,
        subdoc_boxes[0].rect.y0 + 10.0,
    );
    let hit1 = super::super::hit_test_subdocument_at_page_point(&layout, 0, pt1)
        .expect("first SubDocumentBox hit");
    assert_eq!(hit1.rel_id, "rId10");
    assert_eq!(hit1.target_path, "chapters/ch1.docx");
    assert!(super::super::hit_test_and_select_at_page_point(
        &mut session,
        0,
        pt1,
        false
    ));
    assert_eq!(session.selection().focus().paragraph_id, paras[1]);

    // Double-clicking keeps focus on its anchor node rather than jumping to Intro text.
    assert!(super::super::select_word_at_page_point(
        &mut session,
        0,
        pt1
    ));
    assert_eq!(session.selection().focus().paragraph_id, paras[1]);

    // Clicking legacy bare <w:subDoc/> falls back to nearest sibling paragraph (paras[1]).
    let pt2 = (
        subdoc_boxes[1].rect.x0 + 10.0,
        subdoc_boxes[1].rect.y0 + 10.0,
    );
    let hit2 = super::super::hit_test_subdocument_at_page_point(&layout, 0, pt2)
        .expect("second SubDocumentBox hit");
    assert_eq!(hit2.rel_id, "rId11");
    assert!(super::super::select_subdocument_at_hit(&mut session, &hit2));
    assert_eq!(session.selection().focus().paragraph_id, paras[1]);

    // Miss outside SubDocumentBox returns None.
    assert!(super::super::hit_test_subdocument_at_page_point(&layout, 0, (1.0, 1.0)).is_none());
}

#[test]
fn selection_in_table_and_handle_cursor_kind_cover_variants() {
    use super::super::{HandleCursorKind, selection_in_table};

    assert_eq!(
        DrawingHandleKind::TopLeft.cursor_kind(),
        HandleCursorKind::ResizeUpLeftDownRight
    );
    assert_eq!(
        DrawingHandleKind::TopRight.cursor_kind(),
        HandleCursorKind::ResizeUpRightDownLeft
    );
    assert_eq!(
        DrawingHandleKind::TopCenter.cursor_kind(),
        HandleCursorKind::ResizeUpDown
    );
    assert_eq!(
        DrawingHandleKind::MiddleLeft.cursor_kind(),
        HandleCursorKind::ResizeLeftRight
    );
    assert_eq!(
        DrawingHandleKind::Rotate.cursor_kind(),
        HandleCursorKind::PointingHand
    );
    assert_eq!(
        DrawingHandleKind::Anchor.cursor_kind(),
        HandleCursorKind::PointingHand
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!selection_in_table(&session));
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 1, "cols": 1 }),
        ))
        .unwrap();
    let tbl_id = session.store().body().index().tables()[0];
    let tbl = find_element_in_part(session.package().main_part(), tbl_id).unwrap();
    let tc = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tr"))
        .and_then(|tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("tc"))
        })
        .unwrap();
    let mut sel = session.selection().clone();
    sel.set_table_cells(vec![tc.id]);
    session.set_selection(sel).unwrap();
    assert!(selection_in_table(&session));
}
