use super::*;

// Review Focus #3:
#[test]
fn phase1_refuses_edits_on_tracked_docs_and_revision_spans_while_preserving_xml() {
    let clean_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
    );
    let tracked_settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let tracked_pkg = build_fixture_package(&clean_doc, Some(&tracked_settings));
    let original_bytes = tracked_pkg.to_bytes().expect("original tracked bytes");
    let original_fp = canonical_ooxml_fingerprint(tracked_pkg.main_part());
    let original_digest = semantic_digest(&tracked_pkg);

    let mut store = TreeDocumentStore::new(tracked_pkg);
    let p_id = store.index().paragraphs()[0];
    let rev0 = store.revision();

    let err = store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p_id,
            offset: 5,
            text: " world".to_owned(),
        }])
        .expect_err("must refuse edit when <w:trackRevisions/> active");
    assert_eq!(err, StoreRejection::TrackedChangesUnsupported);
    assert_eq!(store.revision(), rev0);
    assert!(!store.can_undo());

    let saved_after_refusal = store.package().to_bytes().expect("save tracked");
    let (reopened_tracked, _) =
        OoxmlPackage::from_bytes(&saved_after_refusal, &ResourceLimits::DEFAULT)
            .expect("reopen tracked");
    assert_eq!(
        canonical_ooxml_fingerprint(reopened_tracked.main_part()),
        original_fp
    );
    assert!(
        diff_semantic_digests(&original_digest, &semantic_digest(&reopened_tracked)).is_empty()
    );
    assert_eq!(saved_after_refusal, original_bytes);

    // Package without <w:trackRevisions/> containing <w:ins> inside p0 and clean p1.
    let mixed_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">Start </w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>abc</w:t></w:r></w:ins><w:r><w:t xml:space="preserve"> End</w:t></w:r></w:p>
                <w:p><w:r><w:t>Clean</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mixed_pkg = build_fixture_package(&mixed_doc, None);
    let mixed_fp = canonical_ooxml_fingerprint(mixed_pkg.main_part());
    let mut mixed_store = TreeDocumentStore::new(mixed_pkg);
    let ins_p = mixed_store.index().paragraphs()[0];
    let clean_p = mixed_store.index().paragraphs()[1];

    // Overlaps <w:ins> span [6..9]
    let overlap_err = mixed_store
        .transact([TreeDocOp::InsertText {
            paragraph_id: ins_p,
            offset: 7,
            text: "X".to_owned(),
        }])
        .expect_err("must refuse edit overlapping <w:ins>");
    assert_eq!(overlap_err, StoreRejection::TrackedChangesUnsupported);

    let split_overlap_err = mixed_store
        .transact([TreeDocOp::SplitParagraph {
            paragraph_id: ins_p,
            offset: 7,
            tail_style_id: None,
        }])
        .expect_err("must refuse split inside <w:ins>");
    assert_eq!(split_overlap_err, StoreRejection::TrackedChangesUnsupported);

    let del_overlap_err = mixed_store
        .transact([TreeDocOp::DeleteText {
            paragraph_id: ins_p,
            start: 5,
            end: 10,
        }])
        .expect_err("must refuse delete overlapping <w:ins>");
    assert_eq!(del_overlap_err, StoreRejection::TrackedChangesUnsupported);

    // Clean edits outside <w:ins> (offset 12 after and offset 0 before) and in clean_p succeed,
    // while <w:ins> XML remains preserved across D9 save/reopen.
    mixed_store
        .transact([TreeDocOp::InsertText {
            paragraph_id: ins_p,
            offset: 12,
            text: "!".to_owned(),
        }])
        .expect("clean edit after <w:ins> at offset 12 succeeds");
    mixed_store
        .transact([TreeDocOp::InsertText {
            paragraph_id: ins_p,
            offset: 0,
            text: "Pre ".to_owned(),
        }])
        .expect("clean edit before <w:ins> at offset 0 succeeds");

    let change = mixed_store
        .transact([TreeDocOp::InsertText {
            paragraph_id: clean_p,
            offset: 5,
            text: " OK".to_owned(),
        }])
        .expect("clean paragraph edit succeeds");
    assert_eq!(change.impact, ImpactClass::TextLocal);
    assert_ne!(
        canonical_ooxml_fingerprint(mixed_store.package().main_part()),
        mixed_fp
    );

    let saved_mixed = mixed_store.package().to_bytes().expect("save mixed");
    let (reopened_mixed, _) =
        OoxmlPackage::from_bytes(&saved_mixed, &ResourceLimits::DEFAULT).expect("reopen mixed");
    let body = &reopened_mixed.main_part().root.children[0]
        .as_element()
        .expect("body");
    let p0_elem = body.children[0].as_element().expect("p0");
    assert_eq!(project_final_paragraph_text(p0_elem), "Pre Start abc En!d");
    let preserved_ins = p0_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("ins"))
        .expect("<w:ins> element must remain preserved in XML");
    assert_eq!(preserved_ins.wml_attr("id"), Some("1"));
    assert_eq!(preserved_ins.wml_attr("author"), Some("Alice"));
    let p1_elem = body.children[1].as_element().expect("p1");
    assert_eq!(project_final_paragraph_text(p1_elem), "Clean OK");
    assert_eq!(
        canonical_ooxml_fingerprint(mixed_store.package().main_part()),
        canonical_ooxml_fingerprint(reopened_mixed.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(mixed_store.package()),
            &semantic_digest(&reopened_mixed)
        )
        .is_empty()
    );
}

// Review Focus #4:
#[test]
fn rejects_cross_cell_join_and_surrogate_pair_split_atomically() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>Cell1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Cell2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>a😀b</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let pkg = build_fixture_package(&doc, None);
    let mut store = TreeDocumentStore::new(pkg);
    let cell1_p = store.index().paragraphs()[0];
    let cell2_p = store.index().paragraphs()[1];
    let emoji_p = store.index().paragraphs()[2];
    let rev0 = store.revision();

    // 1) Cross-cell JoinParagraphs fails cleanly with NotAdjacentSiblings.
    let join_err = store
        .transact([TreeDocOp::JoinParagraphs {
            first_id: cell1_p,
            second_id: cell2_p,
        }])
        .expect_err("cross-cell join must be refused");
    assert_eq!(join_err, StoreRejection::NotAdjacentSiblings);
    assert_eq!(store.revision(), rev0);
    assert!(!store.can_undo());

    // 2) UTF-16 offset 2 splits the emoji surrogate pair in "a😀b" (a=0..1, 😀=1..3, b=3..4).
    let ins_err = store
        .transact([TreeDocOp::InsertText {
            paragraph_id: emoji_p,
            offset: 2,
            text: "X".to_owned(),
        }])
        .expect_err("InsertText splitting surrogate pair must fail");
    assert_eq!(ins_err, StoreRejection::SplitsSurrogatePair);

    let del_err = store
        .transact([TreeDocOp::DeleteText {
            paragraph_id: emoji_p,
            start: 0,
            end: 2,
        }])
        .expect_err("DeleteText splitting surrogate pair must fail");
    assert_eq!(del_err, StoreRejection::SplitsSurrogatePair);

    let split_err = store
        .transact([TreeDocOp::SplitParagraph {
            paragraph_id: emoji_p,
            offset: 2,
            tail_style_id: None,
        }])
        .expect_err("SplitParagraph splitting surrogate pair must fail");
    assert_eq!(split_err, StoreRejection::SplitsSurrogatePair);

    assert_eq!(store.revision(), rev0);
    assert!(!store.can_undo());
}

#[test]
fn core_text_formatting_list_section_ops_and_undo_redo_grouping() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:rStyle w:val="HighlightStyle"/></w:rPr><w:t>Hello</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = build_fixture_package(&doc, None);
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];

    // 1) InsertText -> SplitParagraph -> SetRunProperties (bold preserving w:rStyle)
    //    -> SetParagraphProperties (jc=center) -> SetListNumbering -> SetSectionProperties
    //    -> JoinParagraphs -> DeleteBlock
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 5,
            text: " world".to_owned(),
        }])
        .expect("insert text");

    store
        .transact([TreeDocOp::SplitParagraph {
            paragraph_id: p0,
            offset: 5,
            tail_style_id: None,
        }])
        .expect("split paragraph");
    assert_eq!(store.index().paragraphs().len(), 2);
    let p1 = store.index().paragraphs()[1];

    store
        .transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 0,
            end: 5,
            properties: vec![OoxmlProperty::flag("b")],
        }])
        .expect("set bold while preserving rStyle");

    // Verify w:rStyle survived on p0's run
    let p0_node = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let first_run = p0_node
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .expect("run");
    let rpr = first_run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .expect("rPr");
    assert!(
        rpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("rStyle") && e.wml_attr("val") == Some("HighlightStyle")),
        "w:rStyle must survive SetRunProperties"
    );
    assert!(
        rpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("b")),
        "w:b must be written"
    );

    store
        .transact([TreeDocOp::SetParagraphProperties {
            paragraph_id: p0,
            properties: vec![OoxmlProperty::val("jc", "center")],
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        }])
        .expect("set jc=center");

    store
        .transact([TreeDocOp::SetListNumbering {
            paragraph_id: p0,
            num_id: Some("1".to_owned()),
            level: Some(0),
            list_kind: Some(ListKind::Bullet),
        }])
        .expect("set list numbering");
    let num_part_id = PartId::new("word/numbering.xml").unwrap();
    assert!(store.package().part(&num_part_id).is_some());
    assert!(
        store
            .package()
            .relationships()
            .find_by_type(Some(store.package().main_part_id()), REL_TYPE_NUMBERING)
            .is_some()
    );
    assert_eq!(
        store
            .package()
            .content_types()
            .resolve("word/numbering.xml"),
        Some(CONTENT_TYPE_NUMBERING)
    );

    store
        .transact([TreeDocOp::SetSectionProperties {
            page_width_twips: Some(11906),
            page_height_twips: Some(16838),
            orientation: Some(PageOrientation::Landscape),
            margin_top_twips: None,
            margin_right_twips: None,
            margin_bottom_twips: None,
            margin_left_twips: None,
            anchor_paragraph_id: None,
        }])
        .expect("set section props");

    store
        .transact([TreeDocOp::JoinParagraphs {
            first_id: p0,
            second_id: p1,
        }])
        .expect("join paragraphs");
    assert_eq!(store.index().paragraphs().len(), 1);

    // Insert a second paragraph then DeleteBlock on it.
    store
        .transact([TreeDocOp::SplitParagraph {
            paragraph_id: p0,
            offset: 5,
            tail_style_id: None,
        }])
        .expect("split again before delete block");
    let tail_id = store.index().paragraphs()[1];
    store
        .transact([TreeDocOp::DeleteBlock { block_id: tail_id }])
        .expect("delete block");
    assert_eq!(store.index().paragraphs().len(), 1);

    // 2) Two transactions sharing same HistoryGroup collapse into 1 undo step.
    let base_snapshot = store.snapshot();
    let group = HistoryGroup::fresh();
    let opts_group = TransactionOptions {
        history_group: Some(group),
        ..TransactionOptions::interactive()
    };
    store
        .transact_with_options(
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "A".to_owned(),
            }],
            opts_group.clone(),
        )
        .expect("group tx 1");
    store
        .transact_with_options(
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 1,
                text: "B".to_owned(),
            }],
            opts_group,
        )
        .expect("group tx 2");
    assert!(store.undo().is_some());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(base_snapshot.main_part())
    );

    // 3) begin_composition + 3 transactions + end_composition collapse into 1 undo step;
    //    cancel_composition rolls back to pre-composition snapshot.
    let comp_base = store.snapshot();
    store.begin_composition();
    for ch in ["1", "2", "3"] {
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: ch.to_owned(),
            }])
            .expect("comp tx");
    }
    store.end_composition();
    assert!(store.undo().is_some());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(comp_base.main_part())
    );
    assert!(store.redo().is_some());
    assert!(store.undo().is_some());

    store.begin_composition();
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 0,
            text: "TMP".to_owned(),
        }])
        .expect("cancelled comp tx");
    store.cancel_composition();
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(comp_base.main_part())
    );

    // 4) catch_unwind guard restores previous Arc snapshot if panic fires mid-transaction.
    let panic_base = store.snapshot();
    let rev_before_panic = store.revision();
    let panic_err = store
        .transact_with(TransactionOptions::interactive(), |ctx| {
            ctx.apply(&TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "PANIC".to_owned(),
            })?;
            panic!("simulated internal panic");
        })
        .expect_err("panic must roll back cleanly");
    assert!(matches!(panic_err, StoreRejection::InvalidOperation(_)));
    assert_eq!(store.revision(), rev_before_panic);
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(panic_base.main_part())
    );

    // Unused imports/coverage smoke check for Tab/Break/Mark/SectionMark/PackageStore types
    let _ = (
        SectionBreakType::Continuous,
        NodeId(1),
        StoryScope::Body,
        CONTENT_TYPE_HEADER,
        REL_TYPE_HEADER,
        TreePackageStore::new(store.snapshot()),
    );
}

#[test]
fn extended_ops_tabs_breaks_borders_marks_list_level_section_mark_and_story_replace() {
    use super::super::{BorderEdgeName, BorderEdgeWrite, TabAlignment, TabLeader, TabStopWrite};
    use crate::ops::find_element_in_part;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:ind w:left="720" w:right="120"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>Hello world</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Tail</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = build_fixture_package(&doc, None);
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];
    let cell_p = store.index().paragraphs()[1];
    let p_tail = store.index().paragraphs()[2];

    // Tab + HardBreak + PageBreak
    store
        .transact([
            TreeDocOp::InsertTab {
                paragraph_id: p0,
                offset: 5,
            },
            TreeDocOp::InsertHardBreak {
                paragraph_id: p0,
                offset: 6,
            },
            TreeDocOp::InsertPageBreak {
                paragraph_id: p0,
                offset: 7,
            },
        ])
        .expect("insert tab and breaks");
    let p0_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
    assert_eq!(
        project_final_paragraph_text(p0_elem),
        "Hello\t\n\u{000C} world"
    );

    // Additive rtl survives omitted SetRunProperties, and non-D8 property rejected.
    let bad_prop = store.transact([TreeDocOp::SetRunProperties {
        paragraph_id: p0,
        start: 0,
        end: 5,
        properties: vec![OoxmlProperty::val("lang", "en-US")],
    }]);
    assert!(matches!(bad_prop, Err(StoreRejection::InvalidArgs(_))));

    store
        .transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 0,
            end: 5,
            properties: vec![OoxmlProperty::flag("b")],
        }])
        .expect("bold preserving additive rtl");
    let p0_after_bold = find_element_in_part(store.package().main_part(), p0).unwrap();
    let r0 = p0_after_bold
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap();
    let r0_pr = r0
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert!(
        r0_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("rtl")),
        "additive w:rtl must survive SetRunProperties"
    );

    // Paragraph mark formatting, tab stops, borders
    store
        .transact([
            TreeDocOp::SetParagraphMarkProperties {
                paragraph_id: p0,
                properties: vec![OoxmlProperty::val("sz", "28"), OoxmlProperty::flag("b")],
            },
            TreeDocOp::SetParagraphTabStops {
                paragraph_id: p0,
                stops: vec![TabStopWrite {
                    position_twips: 1440,
                    alignment: TabAlignment::Right,
                    leader: TabLeader::Dot,
                }],
                in_force_positions_twips: vec![720],
            },
            TreeDocOp::SetParagraphBorders {
                paragraph_id: p0,
                edges: vec![
                    BorderEdgeWrite::new(BorderEdgeName::Bottom, "double"),
                    BorderEdgeWrite::new(BorderEdgeName::Top, "single"),
                ],
            },
        ])
        .expect("mark, tabs, borders");

    // Ordered list numbering + SetListLevel strips level-indent left while preserving right.
    store
        .transact([TreeDocOp::SetListNumbering {
            paragraph_id: p0,
            num_id: Some("1".to_owned()),
            level: Some(0),
            list_kind: Some(ListKind::Ordered),
        }])
        .expect("ordered list");
    store
        .transact([TreeDocOp::SetListLevel {
            paragraph_id: p0,
            level: 2,
        }])
        .expect("list level 2");
    let p0_after_lvl = find_element_in_part(store.package().main_part(), p0).unwrap();
    let ppr = p0_after_lvl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .unwrap();
    let ind = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("ind"))
        .unwrap();
    assert_eq!(ind.wml_attr("left"), None);
    assert_eq!(ind.wml_attr("right"), Some("120"));

    // SetSectionMark rejected inside table cell, succeeds on p0, rejected if repeated.
    assert!(matches!(
        store.transact([TreeDocOp::SetSectionMark {
            paragraph_id: cell_p,
            break_type: Some(SectionBreakType::Continuous),
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
    store
        .transact([TreeDocOp::SetSectionMark {
            paragraph_id: p0,
            break_type: Some(SectionBreakType::Continuous),
        }])
        .expect("section mark on p0");
    assert!(matches!(
        store.transact([TreeDocOp::SetSectionMark {
            paragraph_id: p0,
            break_type: None,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // D9 save/reopen dual oracles on rich edited state before story replace.
    let bytes = store.package().to_bytes().expect("save");
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen");
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    // ReplaceStoryBlocks replaces body blocks cleanly while keeping body trailing w:sectPr.
    let body_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(p_tail != body_id);
    store
        .transact([TreeDocOp::ReplaceStoryBlocks {
            story_root_id: body_id,
            paragraphs: vec!["Alpha".to_owned(), "Beta".to_owned()],
        }])
        .expect("replace story blocks");
    assert_eq!(store.index().paragraphs().len(), 2);
    let body_after = &store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    assert!(
        body_after
            .children
            .last()
            .and_then(OoxmlNode::as_element)
            .is_some_and(|e| e.is_wml("sectPr")),
        "body trailing w:sectPr must survive ReplaceStoryBlocks"
    );
}

#[test]
fn package_store_coordinates_body_header_notes_and_promotes_cross_part_undo() {
    use super::super::NoteKind;
    use crate::opc::{CONTENT_TYPE_FOOTNOTES, REL_TYPE_FOOTNOTES};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let header =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:hdr>"#);
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/header1.xml".to_owned(), header.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let mut pkg_store = TreePackageStore::new(pkg);
    let body_p = pkg_store.body().index().paragraphs()[0];
    let hdr_p = pkg_store
        .story_store(StoryScope::HeaderFooter {
            rel_id: "rId3".to_owned(),
        })
        .unwrap()
        .index()
        .paragraphs()[0];
    let fn_p = pkg_store
        .story_store(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        })
        .unwrap()
        .index()
        .paragraphs()[1];

    let c_body = pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 4,
                text: "!".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert_eq!(c_body.impact, ImpactClass::TextLocal);

    let c_hdr = pkg_store
        .transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            },
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 6,
                text: " Top".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert_eq!(c_hdr.impact, ImpactClass::Global);

    let c_fn = pkg_store
        .transact_story(
            StoryScope::NotesPart {
                note_kind: NoteKind::Footnote,
            },
            [TreeDocOp::InsertText {
                paragraph_id: fn_p,
                offset: 5,
                text: " ref".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert_eq!(c_fn.impact, ImpactClass::Global);

    // Cross-part SetListNumbering promotes cleanly to package undo.
    let c_num = pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetListNumbering {
                paragraph_id: body_p,
                num_id: Some("1".to_owned()),
                level: Some(0),
                list_kind: Some(ListKind::Bullet),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert_eq!(c_num.impact, ImpactClass::Global);
    let num_id = PartId::new("word/numbering.xml").unwrap();
    assert!(pkg_store.package().part(&num_id).is_some());

    // D9 check
    let saved = pkg_store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        diff_semantic_digests(
            &semantic_digest(pkg_store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    // Undo SetListNumbering (promoted package entry) removes word/numbering.xml cleanly!
    assert!(pkg_store.undo().is_some());
    assert!(pkg_store.package().part(&num_id).is_none());

    // Undo remaining 3 story edits
    assert!(pkg_store.undo().is_some());
    assert!(pkg_store.undo().is_some());
    assert!(pkg_store.undo().is_some());
    assert!(!pkg_store.can_undo());

    // Redo all 4
    for _ in 0..4 {
        assert!(pkg_store.redo().is_some());
    }
    assert!(pkg_store.package().part(&num_id).is_some());
    assert!(!pkg_store.can_redo());
}
