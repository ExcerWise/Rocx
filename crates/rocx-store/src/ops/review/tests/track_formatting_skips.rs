use super::*;

#[test]
fn do_not_track_formatting_skips_pr_change_while_preserving_existing_revisions_and_ins_runs() {
    let mut store = protected_store(
        r#"<w:p><w:pPr><w:jc w:val="left"/><w:pPrChange w:id="1" w:author="Bob"><w:pPr/></w:pPrChange></w:pPr><w:r><w:rPr><w:rPrChange w:id="2" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>Keep</w:t></w:r><w:ins w:id="3" w:author="Alice"><w:r><w:t>Ins</w:t></w:r></w:ins></w:p>"#,
        r#"<w:trackRevisions/><w:doNotTrackFormatting/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    let p_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([
            TreeDocOp::SetRunPropertiesTracked {
                paragraph_id: p_id,
                start: 0,
                end: 7,
                properties: vec![OoxmlProperty::flag("b")],
                revision_id: 4,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            },
            TreeDocOp::SetParagraphPropertiesTracked {
                paragraph_id: p_id,
                properties: vec![OoxmlProperty::val("jc", "center")],
                suppress_line_numbers: None,
                revision_id: 5,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            },
        ])
        .unwrap();

    let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
    let ppr = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties)
        .unwrap();
    let ppr_changes: Vec<_> = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| c.is_wml("pPrChange"))
        .collect();
    assert_eq!(ppr_changes.len(), 1);
    assert_eq!(ppr_changes[0].wml_attr("id"), Some("1"));
    assert_eq!(
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("jc"))
            .and_then(|c| c.wml_attr("val")),
        Some("center")
    );

    let first_run = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::Run)
        .unwrap();
    let first_rpr = first_run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RunProperties)
        .unwrap();
    let first_rpr_changes: Vec<_> = first_rpr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| c.is_wml("rPrChange"))
        .collect();
    assert_eq!(first_rpr_changes.len(), 1);
    assert_eq!(first_rpr_changes[0].wml_attr("id"), Some("2"));
    assert!(
        first_rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("b"))
    );

    let ins = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RevisionInsert)
        .unwrap();
    let ins_run = ins.children[0].as_element().unwrap();
    let ins_rpr = ins_run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RunProperties)
        .unwrap();
    assert!(
        ins_rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("b"))
    );
    assert!(
        !ins_rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("rPrChange"))
    );
}

#[test]
fn accept_and_reject_mid_body_ppr_sect_pr_change() {
    let xml = r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="15840" w:h="12240"/><w:sectPrChange w:id="12" w:author="Bob" w:date="2025-01-01T00:00:00Z"><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:sectPrChange></w:sectPr></w:pPr><w:r><w:t>Sec1</w:t></w:r></w:p>"#;

    let mut accept_store = minimal_store(xml);
    accept_store
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["12".to_owned()]),
        }])
        .unwrap();
    let body_acc = accept_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let sect_acc = body_acc.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))
        .unwrap();
    assert!(
        !sect_acc
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("sectPrChange"))
    );
    let pg_sz_acc = sect_acc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pgSz"))
        .unwrap();
    assert_eq!(pg_sz_acc.wml_attr("w"), Some("15840"));

    let mut reject_store = minimal_store(xml);
    reject_store
        .transact([TreeDocOp::RejectRevisionIds {
            revision_ids: BTreeSet::from(["12".to_owned()]),
        }])
        .unwrap();
    let body_rej = reject_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let sect_rej = body_rej.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))
        .unwrap();
    assert!(
        !sect_rej
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("sectPrChange"))
    );
    let pg_sz_rej = sect_rej
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pgSz"))
        .unwrap();
    assert_eq!(pg_sz_rej.wml_attr("w"), Some("12240"));
}

#[test]
fn accept_reject_resolves_numbering_custom_xml_cell_revisions_del_instr_and_comments() {
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_SETTINGS, REL_TYPE_COMMENTS, REL_TYPE_SETTINGS,
    };
    use crate::{StoryScope, TransactionOptions, TreePackageStore};
    use rocx_contracts::PartId;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:pPr><w:numPr><w:numId w:val="7"/><w:numberingChange w:id="1" w:author="Alice" w:original="%1."/></w:numPr></w:pPr>
                <w:customXmlInsRangeStart w:id="2" w:author="Alice" w:displacedByCustomXml="next"/>
                <w:del w:id="7" w:author="Bob"><w:r><w:delInstrText>DATE</w:delInstrText></w:r></w:del>
                <w:r><w:t xml:space="preserve">Keep</w:t></w:r>
                <w:customXmlInsRangeEnd w:id="2" w:displacedByCustomXml="prev"/>
              </w:p>
              <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                  <w:tc><w:tcPr><w:cellIns w:id="3" w:author="Alice"/><w:cellMerge w:id="4" w:author="Alice" w:vMerge="rest" w:vMergeOrig="cont"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                  <w:tc><w:tcPr><w:cellDel w:id="5" w:author="Bob"/></w:tcPr><w:p><w:r><w:delText xml:space="preserve">B</w:delText></w:r></w:p></w:tc>
                </w:tr>
              </w:tbl>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="10" w:author="Alice"><w:p><w:ins w:id="6" w:author="Alice"><w:r><w:t>Note</w:t></w:r></w:ins></w:p></w:comment></w:comments>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let all_ids: BTreeSet<String> = ["1", "2", "3", "4", "5", "6", "7"]
        .into_iter()
        .map(str::to_owned)
        .collect();

    // Accept all
    let mut acc_store = TreePackageStore::new(pkg.clone());
    acc_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::AcceptRevisionIds {
                revision_ids: all_ids.clone(),
            }],
            TransactionOptions::default(),
        )
        .unwrap();
    let acc_main = acc_store.package().main_part();
    let acc_body = acc_main.root.children[0].as_element().unwrap();
    let acc_tbl = acc_body.children[1].as_element().unwrap();
    let acc_tr = acc_tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tr"))
        .unwrap();
    let acc_cells: Vec<_> = acc_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("tc"))
        .collect();
    assert_eq!(acc_cells.len(), 1, "cellDel cell removed on accept");
    let acc_comments = acc_store
        .package()
        .part(&PartId::new("word/comments.xml").unwrap())
        .unwrap();
    let acc_comment_p = acc_comments.root.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        crate::revision_view::project_final_paragraph_text(acc_comment_p),
        "Note"
    );
    assert!(!crate::revision_view::paragraph_has_revision_markup(
        acc_comment_p
    ));
    assert!(acc_store.undo().is_some());

    // Reject all
    let mut rej_store = TreePackageStore::new(pkg);
    rej_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::RejectRevisionIds {
                revision_ids: all_ids,
            }],
            TransactionOptions::default(),
        )
        .unwrap();
    let rej_body = rej_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let rej_p = rej_body.children[0].as_element().unwrap();
    assert_eq!(
        crate::revision_view::project_final_paragraph_text(rej_p),
        "Keep"
    );
    assert!(!crate::revision_view::paragraph_has_revision_markup(rej_p));
    let rej_tbl = rej_body.children[1].as_element().unwrap();
    let rej_tr = rej_tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tr"))
        .unwrap();
    let rej_cells: Vec<_> = rej_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("tc"))
        .collect();
    // cellIns removed, cellDel restored
    assert_eq!(rej_cells.len(), 1);
    let restored_p = rej_cells[0]
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("p"))
        .unwrap();
    assert_eq!(
        crate::revision_view::project_final_paragraph_text(restored_p),
        "B"
    );
}

#[test]
fn merge_table_cells_tracked_covers_1x2_2x1_2x2_with_undo_redo_and_invariants() {
    use crate::package_edit::validate_package_invariants;
    use crate::tree::OoxmlElement;
    use crate::{StoryScope, TransactionOptions, TreePackageStore};
    use rocx_contracts::NodeId;

    let table_xml = r#"<w:tbl>
            <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
            <w:tr>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
            </w:tr>
            <w:tr>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
            </w:tr>
        </w:tbl>"#;

    let run_case = |select: fn(&OoxmlElement) -> Vec<NodeId>, expected_accept: CellGridSnapshot| {
        let mut store = TreePackageStore::new(minimal_store(table_xml).package().clone());
        let tbl_id = store.body().index().tables()[0];
        let tbl_el = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let cell_ids = select(tbl_el);

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::MergeTableCellsTracked {
                    table_id: tbl_id,
                    cell_ids,
                    revision_id: 10,
                    author: "Alice".to_owned(),
                    date: "2026-12-15T00:00:00Z".to_owned(),
                }],
                TransactionOptions::default(),
            )
            .unwrap();
        validate_package_invariants(store.package()).expect("merged invariants");

        // Reject restores exact 2x2 grid & exact A/B/C/D cell contents.
        let mut rej_store = store.clone();
        rej_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::RejectRevisionIds {
                    revision_ids: BTreeSet::from(["10".to_owned()]),
                }],
                TransactionOptions::default(),
            )
            .unwrap();
        validate_package_invariants(rej_store.package()).expect("rejected invariants");
        let (rej_rows, rej_grid) = collect_tbl_cell_grid_and_text(rej_store.package());
        assert_eq!(rej_grid, vec![2400, 2400]);
        assert_eq!(
            rej_rows,
            vec![
                vec![(1, None, "A".to_owned()), (1, None, "B".to_owned())],
                vec![(1, None, "C".to_owned()), (1, None, "D".to_owned())],
            ]
        );
        assert!(rej_store.undo().is_some());
        assert!(rej_store.redo().is_some());
        assert_eq!(
            collect_tbl_cell_grid_and_text(rej_store.package()).0,
            rej_rows
        );

        // Accept yields expected merged grid & content cleanly.
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::AcceptRevisionIds {
                    revision_ids: BTreeSet::from(["10".to_owned()]),
                }],
                TransactionOptions::default(),
            )
            .unwrap();
        validate_package_invariants(store.package()).expect("accepted invariants");
        assert_eq!(
            collect_tbl_cell_grid_and_text(store.package()).0,
            expected_accept
        );
        assert!(store.undo().is_some());
        assert!(store.redo().is_some());
        assert_eq!(
            collect_tbl_cell_grid_and_text(store.package()).0,
            expected_accept
        );
    };

    fn all_rows(tbl: &OoxmlElement) -> Vec<Vec<NodeId>> {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .map(|r| {
                r.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|c| c.kind == NodeKind::TableCell)
                    .map(|c| c.id)
                    .collect()
            })
            .collect()
    }

    // 1x2 horizontal
    run_case(
        |tbl| {
            let r = all_rows(tbl);
            vec![r[0][0], r[0][1]]
        },
        vec![
            vec![(2, None, "A|B".to_owned())],
            vec![(1, None, "C".to_owned()), (1, None, "D".to_owned())],
        ],
    );

    // 2x1 vertical
    run_case(
        |tbl| {
            let r = all_rows(tbl);
            vec![r[0][0], r[1][0]]
        },
        vec![
            vec![
                (1, Some("Restart".to_owned()), "A|C".to_owned()),
                (1, None, "B".to_owned()),
            ],
            vec![
                (1, Some("Continue".to_owned()), String::new()),
                (1, None, "D".to_owned()),
            ],
        ],
    );

    // 2x2 multi-row + multi-col
    run_case(
        |tbl| all_rows(tbl).into_iter().flatten().collect(),
        vec![
            vec![(2, Some("Restart".to_owned()), "A|B|C|D".to_owned())],
            vec![(2, Some("Continue".to_owned()), String::new())],
        ],
    );
}

#[test]
fn custom_xml_move_ranges_unwrap_custom_xml_and_table_sdt_locks_enforce_content_locked() {
    use crate::package_edit::validate_package_invariants;
    use crate::{StoryScope, TrackedTablePropertiesSpec, TransactionOptions, TreePackageStore};

    let xml = r#"
            <w:p>
              <w:bookmarkStart w:id="0" w:name="bm"/>
              <w:customXmlMoveFromRangeStart w:id="1" w:author="Alice" w:displacedByCustomXml="next"/>
              <w:customXml w:element="tag"><w:r><w:t>MovedXml</w:t></w:r></w:customXml>
              <w:customXmlMoveFromRangeEnd w:id="1"/>
              <w:bookmarkEnd w:id="0"/>
              <w:customXmlMoveToRangeStart w:id="2" w:author="Alice"/>
              <w:customXml w:element="tag2"><w:r><w:t>TargetXml</w:t></w:r></w:customXml>
              <w:customXmlMoveToRangeEnd w:id="2"/>
            </w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr><w:tc><w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt></w:tc><w:tc><w:p/></w:tc></w:tr>
            </w:tbl>
        "#;
    let mut store = TreePackageStore::new(minimal_store(xml).package().clone());
    let tbl_id = store.body().index().tables()[0];

    // SDT lock enforced for SetTablePropertiesTracked with header_row_count and SetTableColumnWidthsTracked
    assert_eq!(
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetTablePropertiesTracked {
                    table_id: tbl_id,
                    spec: TrackedTablePropertiesSpec {
                        header_row_count: Some(1),
                        ..TrackedTablePropertiesSpec::default()
                    },
                    revision_id: 10,
                    author: "Alice".to_owned(),
                    date: "2026-12-15T00:00:00Z".to_owned(),
                }],
                TransactionOptions::default(),
            )
            .unwrap_err(),
        StoreRejection::ContentControlLocked
    );
    assert_eq!(
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetTableColumnWidthsTracked {
                    table_id: tbl_id,
                    widths_twips: vec![2000, 2800],
                    revision_id: 11,
                    author: "Alice".to_owned(),
                    date: "2026-12-15T00:00:00Z".to_owned(),
                }],
                TransactionOptions::default(),
            )
            .unwrap_err(),
        StoreRejection::ContentControlLocked
    );

    // Accept customXmlMoveFrom (1) unwraps MovedXml customXml and accept customXmlMoveTo (2) keeps TargetXml customXml.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["1".to_owned(), "2".to_owned()]),
            }],
            TransactionOptions::default(),
        )
        .unwrap();
    validate_package_invariants(store.package()).expect("customXml resolved invariants");
    let p0 = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    assert!(!crate::revision_view::paragraph_has_revision_markup(p0));
    let custom_xml_count = p0
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("customXml"))
        .count();
    assert_eq!(
        custom_xml_count, 1,
        "accepted MoveFrom unwrapped tag, kept tag2"
    );
    assert_eq!(
        crate::revision_view::project_final_paragraph_text(p0),
        "MovedXmlTargetXml"
    );
}

#[test]
fn tracked_revision_authoring_and_resolution_sync_and_prune_people_part() {
    use crate::namespaces::XmlNamespace;
    use crate::package_edit::validate_package_invariants;
    use rocx_contracts::PartId;

    let mut store = minimal_store("<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>");
    let p0 = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([TreeDocOp::InsertTrackedText {
            paragraph_id: p0,
            offset: 5,
            text: " dear".to_owned(),
            revision_id: 1,
            author: "Alice Reviewer".to_owned(),
            date: "2026-12-01T09:00:00Z".to_owned(),
        }])
        .unwrap();
    validate_package_invariants(store.package()).expect("people synced after tracked insert");

    let people_id = PartId::new("word/people.xml").unwrap();
    let people_part = store
        .package()
        .part(&people_id)
        .expect("people.xml created for tracked author");
    let authors: Vec<String> = people_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.local_name.as_ref() == "person")
        .filter_map(|e| e.attr(&XmlNamespace::W15, "author").map(str::to_owned))
        .collect();
    assert_eq!(authors, vec!["Alice Reviewer".to_owned()]);

    store
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["1".to_owned()]),
        }])
        .unwrap();
    validate_package_invariants(store.package()).expect("people pruned after accept");
    let remaining_authors: usize = store.package().part(&people_id).map_or(0, |part| {
        part.root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.local_name.as_ref() == "person")
            .count()
    });
    assert_eq!(remaining_authors, 0);
}

#[test]
fn tracked_revision_package_store_undo_and_redo_restore_people_part() {
    use crate::package_edit::validate_package_invariants;
    use crate::store::{StoryScope, TransactionOptions, TreePackageStore};
    use rocx_contracts::PartId;

    let pkg = minimal_store("<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>").snapshot();
    let mut store = TreePackageStore::new(pkg);
    let p0 = store.body().index().paragraphs()[0];
    let people_id = PartId::new("word/people.xml").unwrap();
    assert!(store.package().part(&people_id).is_none());

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTrackedText {
                paragraph_id: p0,
                offset: 5,
                text: " brave".to_owned(),
                revision_id: 1,
                author: "Bob Reviewer".to_owned(),
                date: "2026-12-01T11:00:00Z".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(store.package().part(&people_id).is_some());
    validate_package_invariants(store.package()).expect("after tracked insert");

    assert!(store.undo().is_some());
    assert!(
        store.package().part(&people_id).is_none(),
        "undoing the tracked insert must roll back word/people.xml"
    );
    validate_package_invariants(store.package()).expect("after undo");

    assert!(store.redo().is_some());
    assert!(
        store.package().part(&people_id).is_some(),
        "redoing the tracked insert must restore word/people.xml"
    );
    validate_package_invariants(store.package()).expect("after redo");
}
