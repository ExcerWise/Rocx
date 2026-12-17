use super::*;

#[test]
fn enforces_protection_content_control_locks_and_delete_block_invariants() {
    // 1) ReadOnly and TrackedChanges documentProtection enforcement.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Open</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let ro_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    let mut ro_store = TreeDocumentStore::new(build_fixture_package(&doc, Some(&ro_settings)));
    let open_p = ro_store.index().paragraphs()[2];
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertText {
            paragraph_id: open_p,
            offset: 0,
            text: "X".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    let forms_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let mut forms_store =
        TreeDocumentStore::new(build_fixture_package(&doc, Some(&forms_settings)));
    assert_eq!(
        forms_store.transact([TreeDocOp::InsertText {
            paragraph_id: open_p,
            offset: 0,
            text: "X".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    // 2) ContentControlLocked & DeleteBlock BlockRequired guards.
    let mut store = TreeDocumentStore::new(build_fixture_package(&doc, None));
    let locked_p = store.index().paragraphs()[0];
    let cell_p = store.index().paragraphs()[1];
    let tail_p = store.index().paragraphs()[2];

    assert_eq!(
        store.transact([TreeDocOp::InsertText {
            paragraph_id: locked_p,
            offset: 0,
            text: "Edit".to_owned(),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    assert_eq!(
        store.transact([TreeDocOp::DeleteBlock { block_id: cell_p }]),
        Err(StoreRejection::BlockRequired)
    );
    // Deleting tail_p leaves trailing w:tbl at end of body -> refused cleanly.
    assert_eq!(
        store.transact([TreeDocOp::DeleteBlock { block_id: tail_p }]),
        Err(StoreRejection::BlockRequired)
    );

    // 3) Section margins leaving non-positive content width fail atomically,
    //    while Orientation swap flips Letter dimensions cleanly.
    assert!(matches!(
        store.transact([TreeDocOp::SetSectionProperties {
            page_width_twips: Some(2000),
            page_height_twips: None,
            orientation: None,
            margin_top_twips: None,
            margin_right_twips: Some(1500),
            margin_bottom_twips: None,
            margin_left_twips: Some(1000),
            anchor_paragraph_id: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    store
        .transact([TreeDocOp::SetSectionProperties {
            page_width_twips: None,
            page_height_twips: None,
            orientation: Some(PageOrientation::Landscape),
            margin_top_twips: None,
            margin_right_twips: None,
            margin_bottom_twips: None,
            margin_left_twips: None,
            anchor_paragraph_id: None,
        }])
        .expect("orientation flip swaps 12240x15840 to 15840x12240");
    let body = store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let sect = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))
        .unwrap();
    let pg_sz = sect
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pgSz"))
        .unwrap();
    assert_eq!(pg_sz.wml_attr("w"), Some("15840"));
    assert_eq!(pg_sz.wml_attr("h"), Some("12240"));
    assert_eq!(pg_sz.wml_attr("orient"), Some("landscape"));
}

#[test]
fn atomic_batch_failure_rolls_back_and_package_store_enforces_64_story_cap() {
    use super::super::DEFAULT_MAX_EDITABLE_STORY_PARTS;
    use crate::opc_names::normalize_part_name;
    use crate::package_edit::{add_relationship, ensure_part};
    use crate::tree::build_ooxml_part;
    use crate::xml::read_xml_bounded;

    // 1) Multi-op batch where second op fails atomically discards the first op.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Start</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(build_fixture_package(&doc, None));
    let p0 = store.index().paragraphs()[0];
    let rev0 = store.revision();
    let snap0 = store.snapshot();

    let err = store
        .transact([
            TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 5,
                text: " mutated".to_owned(),
            },
            TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 999,
                text: " oops".to_owned(),
            },
        ])
        .expect_err("second op out of bounds must fail entire batch");
    assert_eq!(err, StoreRejection::OutOfBounds);
    assert_eq!(store.revision(), rev0);
    assert!(!store.can_undo());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(snap0.main_part())
    );

    // 2) Opening DEFAULT_MAX_EDITABLE_STORY_PARTS (64 = 1 body + 63 headers) succeeds,
    //    and opening a 64th header (65th total story) is refused.
    let mut pkg = build_fixture_package(&doc, None);
    let main_id = pkg.main_part_id().clone();
    let mut rel_ids = Vec::with_capacity(DEFAULT_MAX_EDITABLE_STORY_PARTS);
    for i in 1..=DEFAULT_MAX_EDITABLE_STORY_PARTS {
        let part_name = format!("word/header{i}.xml");
        let hdr_xml = format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p/></w:hdr>"#);
        let raw = read_xml_bounded(hdr_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let mut w = crate::errors::WarningCollector::new(8);
        let part = build_ooxml_part(
            normalize_part_name(&part_name).unwrap(),
            CONTENT_TYPE_HEADER,
            &raw,
            &mut w,
        )
        .unwrap();
        ensure_part(&mut pkg, part).unwrap();
        let rid = add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_HEADER,
            &format!("header{i}.xml"),
            crate::opc::TargetMode::Internal,
        )
        .unwrap();
        rel_ids.push(rid);
    }

    let mut pkg_store = TreePackageStore::new(pkg);
    for rid in &rel_ids[..DEFAULT_MAX_EDITABLE_STORY_PARTS - 1] {
        pkg_store
            .story_store(StoryScope::HeaderFooter {
                rel_id: rid.clone(),
            })
            .expect("story within 64 limit should open");
    }
    assert_eq!(
        pkg_store.open_story_count(),
        DEFAULT_MAX_EDITABLE_STORY_PARTS
    );
    let cap_err = pkg_store
        .story_store(StoryScope::HeaderFooter {
            rel_id: rel_ids[DEFAULT_MAX_EDITABLE_STORY_PARTS - 1].clone(),
        })
        .expect_err("65th story must exceed DEFAULT_MAX_EDITABLE_STORY_PARTS");
    assert!(matches!(cap_err, StoreRejection::InvalidOperation(_)));
}

#[test]
fn package_store_history_group_stays_synced_across_interleave_and_promotion() {
    use crate::ops::find_element_in_part;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Init</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let header = format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>H</w:t></w:r></w:p></w:hdr>"#);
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

    // 1) Interleaved Body(G) -> HeaderFooter(None) -> Body(G): must produce 3 separate undo steps!
    let g = HistoryGroup::fresh();
    let opts_g = TransactionOptions {
        history_group: Some(g),
        ..TransactionOptions::interactive()
    };
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 4,
                text: "1".to_owned(),
            }],
            opts_g.clone(),
        )
        .unwrap();
    pkg_store
        .transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            },
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 1,
                text: "2".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 5,
                text: "3".to_owned(),
            }],
            opts_g.clone(),
        )
        .unwrap();

    // 2) Cross-part promotion while sharing the SAME HistoryGroup G: must NOT erase "3"'s entry!
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetListNumbering {
                paragraph_id: body_p,
                num_id: Some("1".to_owned()),
                level: Some(0),
                list_kind: Some(ListKind::Bullet),
            }],
            opts_g,
        )
        .unwrap();

    let num_id = PartId::new("word/numbering.xml").unwrap();
    assert!(pkg_store.package().part(&num_id).is_some());

    // Step-by-step undo matches all 4 discrete history entries cleanly without losing any step.
    assert!(pkg_store.can_undo());
    assert!(pkg_store.undo().is_some()); // undo SetListNumbering
    assert!(pkg_store.package().part(&num_id).is_none());
    let p_after_u1 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_u1), "Init13");

    assert!(pkg_store.can_undo());
    assert!(pkg_store.undo().is_some()); // undo Body "3"
    let p_after_u2 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_u2), "Init1");

    assert!(pkg_store.can_undo());
    assert!(pkg_store.undo().is_some()); // undo HeaderFooter "2"

    assert!(pkg_store.can_undo());
    assert!(pkg_store.undo().is_some()); // undo Body "1"
    let p_after_u4 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_u4), "Init");
    assert!(!pkg_store.can_undo());
}

#[test]
fn delete_block_refuses_table_with_cell_and_tbl_pr_ex_revisions() {
    for rev_tag in [
        r#"<w:cellIns w:id="1" w:author="A"/>"#,
        r#"<w:cellDel w:id="1" w:author="A"/>"#,
        r#"<w:cellMerge w:id="1" w:author="A"/>"#,
    ] {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr><w:tc><w:tcPr>{rev_tag}</w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:p><w:r><w:t>After</w:t></w:r></w:p>
                </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(build_fixture_package(&doc, None));
        let tbl_id = store.index().tables()[0];
        assert_eq!(
            store.transact([TreeDocOp::DeleteBlock { block_id: tbl_id }]),
            Err(StoreRejection::TrackedChangesUnsupported),
            "table with {rev_tag} must reject DeleteBlock"
        );
    }

    let tbl_ex_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tblPrEx><w:tblPrExChange w:id="1" w:author="A"/></w:tblPrEx><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>After</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut ex_store = TreeDocumentStore::new(build_fixture_package(&tbl_ex_doc, None));
    let tbl_id = ex_store.index().tables()[0];
    assert_eq!(
        ex_store.transact([TreeDocOp::DeleteBlock { block_id: tbl_id }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );
}

#[test]
fn failed_transaction_preserves_history_group_and_undo_order_sync() {
    use crate::ops::find_element_in_part;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Init</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let header = format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>H</w:t></w:r></w:p></w:hdr>"#);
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

    let g1 = HistoryGroup::fresh();
    let opts_g1 = TransactionOptions {
        history_group: Some(g1),
        ..TransactionOptions::interactive()
    };

    // 1) Open group G1 on Body.
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 4,
                text: "1".to_owned(),
            }],
            opts_g1.clone(),
        )
        .unwrap();

    // 2) Failed HeaderFooter transaction (with history_group: None) must leave Body's open G1 intact.
    let hdr_err = pkg_store.transact_story(
        StoryScope::HeaderFooter {
            rel_id: "rId3".to_owned(),
        },
        [TreeDocOp::InsertText {
            paragraph_id: hdr_p,
            offset: 999,
            text: "bad".to_owned(),
        }],
        TransactionOptions::interactive(),
    );
    assert_eq!(hdr_err, Err(StoreRejection::OutOfBounds));

    // 3) Next Body edit in G1 must coalesce cleanly with "1".
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 5,
                text: "2".to_owned(),
            }],
            opts_g1.clone(),
        )
        .unwrap();

    // 4) Failed Body transaction (history_group: None) must also leave open G1 intact.
    let body_err = pkg_store.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertText {
            paragraph_id: body_p,
            offset: 999,
            text: "bad".to_owned(),
        }],
        TransactionOptions::interactive(),
    );
    assert_eq!(body_err, Err(StoreRejection::OutOfBounds));

    // 5) Next Body edit in G1 must still coalesce cleanly with "1" and "2".
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 6,
                text: "3".to_owned(),
            }],
            opts_g1.clone(),
        )
        .unwrap();

    // Exactly 1 coalesced undo entry exists in both undo_order and body.history.
    assert!(pkg_store.can_undo());
    assert!(pkg_store.undo().is_some());
    let body_after_undo = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(body_after_undo), "Init");
    assert!(!pkg_store.can_undo());

    // Redo restores all coalesced text atomically.
    assert!(pkg_store.redo().is_some());
    let body_after_redo = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(body_after_redo), "Init123");
    assert!(!pkg_store.can_redo());

    // 6) Successful HeaderFooter edit with new group G2 closes Body's open group and keeps G2 open for coalescing.
    let g2 = HistoryGroup::fresh();
    let opts_g2 = TransactionOptions {
        history_group: Some(g2),
        ..TransactionOptions::interactive()
    };
    pkg_store
        .transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            },
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 1,
                text: "A".to_owned(),
            }],
            opts_g2.clone(),
        )
        .unwrap();
    pkg_store
        .transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            },
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 2,
                text: "B".to_owned(),
            }],
            opts_g2,
        )
        .unwrap();
    // Follow-up Body(G1) cannot coalesce across the committed HeaderFooter edits.
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 7,
                text: "4".to_owned(),
            }],
            opts_g1,
        )
        .unwrap();

    // Undo sequence: Body "4", then coalesced HeaderFooter "AB", then coalesced Body "123".
    assert!(pkg_store.undo().is_some());
    let p_u1 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_u1), "Init123");

    assert!(pkg_store.undo().is_some());
    let hdr_part_id = pkg_store
        .open_story(&StoryScope::HeaderFooter {
            rel_id: "rId3".to_owned(),
        })
        .unwrap()
        .target_part_id()
        .clone();
    let h_u2 =
        find_element_in_part(pkg_store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap();
    assert_eq!(project_final_paragraph_text(h_u2), "H");

    assert!(pkg_store.undo().is_some());
    let p_u3 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_u3), "Init");
    assert!(!pkg_store.can_undo());
}
