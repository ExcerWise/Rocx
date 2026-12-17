use super::*;

#[test]
fn table_formula_evaluates_functions_ranges_cycles_and_adversarial_inputs() {
    use crate::package_edit::validate_package_invariants;
    use crate::table_formula::{
        MAX_FORMULA_DEPTH, evaluate_table_cell_formula, extract_table_formula_grid,
    };

    let deep_parens = format!(
        "={}{}{}",
        "(".repeat(MAX_FORMULA_DEPTH + 1),
        "1",
        ")".repeat(MAX_FORMULA_DEPTH + 1)
    );
    assert_formula_allowlist_and_formatting(&deep_parens);

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblGrid>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                        </w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Q1</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Q2</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Notes</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>$20.50</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p/></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>30</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>40</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr="=B2+C2"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                            <w:tc><w:p><w:r><w:t>50</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>text</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>Total</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p/></w:tc>
                            <w:tc><w:p/></w:tc>
                            <w:tc><w:p/></w:tc>
                        </w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let tbl_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let grid = extract_table_formula_grid(tbl_elem);
    let cell_ids = collect_tbl_cells(tbl_elem);

    for (r, c, formula, fmt, expected) in [
        (4, 1, "=SUM(ABOVE)", None, "40"),
        (2, 2, "=SUM(LEFT)", None, "30"),
        (4, 2, "=SUM(ABOVE)", Some("#,##0.00"), "110.50"),
        (4, 3, "=AVERAGE(B1:C2)", None, "15.25"),
        (4, 3, "=COUNT(A1:D2)", None, "2"),
        (4, 3, "=MIN(A1:D2)", None, "10"),
        (4, 3, "=MAX(A1:D2)", None, "20.5"),
        (4, 3, "=PRODUCT(B2:C2)", None, "205"),
        (
            4,
            3,
            "=ABS(-7.5) + ROUND(2.345, 2) + INT(-2.1) + MOD(10, 3) + SIGN(-5)",
            None,
            "6.85",
        ),
        (
            4,
            3,
            "=IF(AND(B2=10, OR(C2<>0, NOT(FALSE))), DEFINED(D3), 1/0)",
            None,
            "1",
        ),
        (4, 3, "=IF(D2=0, 1/0, 9)", None, "!Zero Divide"),
        (4, 3, "=Z99", None, "!Out of Range"),
        (4, 3, deep_parens.as_str(), None, "!Limit Exceeded"),
        (2, 3, "=D3", None, "!Circular Ref"),
    ] {
        assert_eq!(
            evaluate_table_cell_formula(&grid, r, c, formula, fmt),
            expected,
            "formula `{formula}` at ({r}, {c})"
        );
    }

    store
        .transact([TreeDocOp::SetTableCellFormula {
            cell_id: cell_ids[16],
            formula: "=SUM(ABOVE)".to_owned(),
            number_format: Some("$#,##0.00".to_owned()),
        }])
        .expect("SetTableCellFormula");
    assert_eq!(first_cell_para_text(&store, cell_ids[16]), "$110.50");

    store
        .transact([
            TreeDocOp::SetTableCellFormula {
                cell_id: cell_ids[7],
                formula: "=D3".to_owned(),
                number_format: None,
            },
            TreeDocOp::SetTableCellFormula {
                cell_id: cell_ids[10],
                formula: "=D2".to_owned(),
                number_format: None,
            },
            TreeDocOp::RefreshTableFormulas { table_id: tbl_id },
        ])
        .expect("cycle formula transaction");
    assert_eq!(first_cell_para_text(&store, cell_ids[7]), "!Circular Ref");
    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn table_formula_refresh_handles_packed_complex_prefix_fields() {
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblGrid>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                        </w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>25</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>99</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>DATE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>2026-01-01</w:t><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="=B1"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>=A1</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>10</w:t><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="=C1"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>DATE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>2026-01-01</w:t><w:fldChar w:fldCharType="end"/><w:fldChar w:fldCharType="begin"/><w:instrText>=B1</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>0</w:t><w:fldChar w:fldCharType="end"/></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>DATE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>2026-01-01</w:t><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="=A1"><w:r><w:t>10</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let body = store.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    let tbl_id = body.children[0].as_element().expect("tbl0").id;
    let unchanged_tbl_id = body.children[1].as_element().expect("tbl1").id;
    let cell_ids = collect_tbl_cells(body.children[0].as_element().expect("tbl0"));

    let no_op = store
        .transact([TreeDocOp::RefreshTableFormulas {
            table_id: unchanged_tbl_id,
        }])
        .expect("refresh unchanged table");
    assert!(
        no_op.dirty_nodes.is_empty(),
        "unchanged packed field paragraph should not mutate"
    );

    store
        .transact([TreeDocOp::RefreshTableFormulas { table_id: tbl_id }])
        .expect("refresh formula table");
    assert_eq!(first_cell_para_text(&store, cell_ids[3]), "2026-01-0125");
    assert_eq!(first_cell_para_text(&store, cell_ids[4]), "1099");
    assert_eq!(first_cell_para_text(&store, cell_ids[5]), "2026-01-0125");

    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn table_formula_set_replaces_existing_inline_picture_switch() {
    use crate::package_edit::validate_package_invariants;
    use crate::table_formula::collect_formula_fields_in_cell;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc></w:tr>
                        <w:tr><w:tc><w:p><w:r><w:t>20.50</w:t></w:r></w:p></w:tc></w:tr>
                        <w:tr><w:tc><w:p/></w:tc></w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let tbl = store.package().main_part().root.children[0]
        .as_element()
        .expect("body")
        .children[0]
        .as_element()
        .expect("tbl");
    let tbl_id = tbl.id;
    let cell_ids = collect_tbl_cells(tbl);

    let malformed = store.transact([TreeDocOp::SetTableCellFormula {
        cell_id: cell_ids[2],
        formula: r"=SUM(ABOVE) \#".to_owned(),
        number_format: Some("$#,##0.00".to_owned()),
    }]);
    assert!(
        matches!(malformed, Err(StoreRejection::InvalidArgs(_))),
        "expected malformed switch to be rejected, got {malformed:?}"
    );

    store
        .transact([TreeDocOp::SetTableCellFormula {
            cell_id: cell_ids[2],
            formula: r#"=SUM(ABOVE) \# "0""#.to_owned(),
            number_format: Some("$#,##0.00".to_owned()),
        }])
        .expect("SetTableCellFormula with inline switch and explicit number_format");
    assert_eq!(first_cell_para_text(&store, cell_ids[2]), "$30.50");

    let cell_elem = find_element_in_part(store.package().main_part(), cell_ids[2]).expect("tc");
    let fields = collect_formula_fields_in_cell(cell_elem);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].1, r#"=SUM(ABOVE) \# "$#,##0.00""#);

    store
        .transact([TreeDocOp::RefreshTableFormulas { table_id: tbl_id }])
        .expect("RefreshTableFormulas");
    assert_eq!(first_cell_para_text(&store, cell_ids[2]), "$30.50");

    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn captions_table_of_figures_and_cross_references_settle_across_pages() {
    use crate::ops::fields::CaptionPosition;
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Figure Anchor</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Table Anchor</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let paras = store.index().paragraphs().to_vec();
    let fig_anchor = paras[0];
    let tbl_anchor = paras[1];

    let s1 = store
        .transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: fig_anchor,
            label: "Figure".to_owned(),
            text: "System Architecture".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: Some(1),
            bookmark_name: Some("_RefFig1".to_owned()),
        }])
        .expect("InsertCaption below");
    assert_eq!(s1.created_nodes.len(), 1);

    let s2 = store
        .transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: tbl_anchor,
            label: "Table".to_owned(),
            text: "Latency Summary".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Above,
            include_chapter_level: None,
            bookmark_name: Some("_RefTbl1".to_owned()),
        }])
        .expect("InsertCaption above");
    assert_eq!(s2.created_nodes.len(), 1);

    store
        .transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: None,
            label: "Figure".to_owned(),
            include_label_and_number: true,
            entries: vec![TocEntry {
                title: "Figure 1-1: System Architecture".to_owned(),
                page_number: "1".to_owned(),
                bookmark: Some("_RefFig1".to_owned()),
                level: 1,
            }],
        }])
        .expect("InsertTableOfFigures");

    store
        .transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: Some(fig_anchor),
            label: "Table".to_owned(),
            include_label_and_number: false,
            entries: vec![TocEntry {
                title: "Latency Summary".to_owned(),
                page_number: "2".to_owned(),
                bookmark: Some("_RefTbl1".to_owned()),
                level: 1,
            }],
        }])
        .expect("InsertTableOfFigures without label/number");

    let xml = String::from_utf8(
        crate::serialize_ooxml_part(store.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml.contains(r#"w:pStyle w:val="Caption""#));
    assert!(xml.contains(r#"SEQ Figure \* ARABIC"#));
    assert!(xml.contains(r#"STYLEREF 1 \s"#));
    assert!(xml.contains(r#"TOC \h \z \c &quot;Figure&quot;"#));
    assert!(xml.contains(r#"TOC \h \z \a &quot;Table&quot;"#));
    assert!(xml.contains(r#"w:pStyle w:val="TableOfFigures""#));

    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn caption_and_tof_validation_undo_redo_and_readonly_protection() {
    use crate::ops::fields::CaptionPosition;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Anchor</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let anchor = store.index().paragraphs()[0];
    let initial_pkg = store.package().clone();

    // Reject empty label, quote/backslash in label, and out-of-range chapter level.
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "   ".to_owned(),
            text: "Bad".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: r#"Fig"ure"#.to_owned(),
            text: "Bad".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "Figure".to_owned(),
            text: "Bad".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: Some(10),
            bookmark_name: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: None,
            label: r"Bad\Label".to_owned(),
            include_label_and_number: true,
            entries: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(store.package(), &initial_pkg);

    // Insert caption + duplicate bookmark rejection + undo/redo symmetry.
    store
        .transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "Figure".to_owned(),
            text: "Undo Check".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: Some("_RefDup".to_owned()),
        }])
        .expect("insert caption");
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "Figure".to_owned(),
            text: "Dup".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: Some("_RefDup".to_owned()),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(store.index().paragraphs().len(), 2);

    let after_cap = store.package().clone();
    store
        .transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: Some(anchor),
            label: "Figure".to_owned(),
            include_label_and_number: true,
            entries: Vec::new(),
        }])
        .expect("insert TOF");
    store.undo().expect("undo TOF");
    assert_eq!(store.package(), &after_cap);
    store.undo().expect("undo caption");
    assert_eq!(store.package(), &initial_pkg);
    store.redo().expect("redo caption");
    assert_eq!(store.package(), &after_cap);

    // Enforce DocumentProtectionEdit::ReadOnly on both ops.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let ro_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
    ])
    .expect("zip");
    let ro_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open readonly")
        .0;
    let mut ro_store = TreeDocumentStore::new(ro_pkg);
    let ro_anchor = ro_store.index().paragraphs()[0];
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: ro_anchor,
            label: "Figure".to_owned(),
            text: "Blocked".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: None,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: None,
            label: "Figure".to_owned(),
            include_label_and_number: true,
            entries: Vec::new(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );
}

#[test]
fn tc_xe_and_index_ops_round_trip_and_undo_atomically() {
    use crate::ops::fields::{CompiledIndexParagraph, IndexEntrySpec};
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body text</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let initial_pkg = store.package().clone();

    store
        .transact([
            TreeDocOp::InsertTcEntry {
                paragraph_id: p0,
                offset: 4,
                text: "Chapter \"1\"".to_owned(),
                level: 2,
                identifier: Some("C".to_owned()),
            },
            TreeDocOp::InsertXeEntry {
                paragraph_id: p0,
                offset: 9,
                spec: IndexEntrySpec {
                    main_entry: "Ratio: 1 \"A\"".to_owned(),
                    sub_entry: Some("Sub".to_owned()),
                    cross_ref: Some("See \"Other\"".to_owned()),
                    range_bookmark: None,
                    bold: true,
                    italic: true,
                },
            },
        ])
        .expect("insert TC and XE");

    let idx_res = store
        .transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: Some(p0),
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: None,
            separator: None,
            paragraphs: vec![
                CompiledIndexParagraph {
                    text: "R".to_owned(),
                    style_id: "IndexHeading".to_owned(),
                    is_heading: true,
                },
                CompiledIndexParagraph {
                    text: "Ratio: 1 \"A\", 1".to_owned(),
                    style_id: "Index1".to_owned(),
                    is_heading: false,
                },
            ],
        }])
        .expect("insert index");
    let index_id = idx_res.created_nodes[0];

    store
        .transact([TreeDocOp::ReplaceIndexResult {
            index_id,
            paragraphs: vec![CompiledIndexParagraph {
                text: "Ratio: 1 \"A\", 2".to_owned(),
                style_id: "Index1".to_owned(),
                is_heading: false,
            }],
        }])
        .expect("replace index");

    validate_package_invariants(store.package()).expect("valid package");
    let bytes = store.package().to_bytes().unwrap();
    assert!(!bytes.is_empty());

    store
        .transact([TreeDocOp::RemoveIndex { index_id }])
        .expect("remove index");

    store.undo().expect("undo remove");
    store.undo().expect("undo replace");
    store.undo().expect("undo insert index");
    store.undo().expect("undo insert tc+xe");
    assert_eq!(store.package(), &initial_pkg);
}

#[test]
fn index_and_tc_ops_enforce_protection_locked_sdts_revisions_and_arg_bounds() {
    use crate::ops::fields::{CompiledIndexParagraph, IndexEntrySpec};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Editable</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="1"/><w:lock w:val="contentLocked"/></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:ins w:id="2" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let paras = store.index().paragraphs().to_vec();
    let editable_p = paras[0];
    let locked_p = paras[1];
    let tracked_p = paras[2];

    // Out-of-bounds args -> InvalidArgs.
    assert!(matches!(
        store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: editable_p,
            offset: 0,
            text: "Title".to_owned(),
            level: 0,
            identifier: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: editable_p,
            offset: 0,
            text: "Title".to_owned(),
            level: 10,
            identifier: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: editable_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "  ".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 5,
            heading_letter: true,
            run_in: false,
            entry_type: None,
            separator: None,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: Some("  ".to_owned()),
            separator: None,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: Some("\\x".to_owned()),
            separator: None,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // Locked SDT content rejection.
    assert_eq!(
        store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: locked_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "Term".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    assert_eq!(
        store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: locked_p,
            offset: 0,
            text: "Locked TC".to_owned(),
            level: 1,
            identifier: None,
        }]),
        Err(StoreRejection::ContentControlLocked)
    );

    // Tracked-changes paragraph rejection.
    assert_eq!(
        store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: tracked_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "Term".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );

    // ReadOnly documentProtection rejects all 5 Index/TC/XE ops.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let ro_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    let doc_with_idx = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Editable</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="9"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c "2" \h "A" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let ro_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_with_idx.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
    ])
    .unwrap();
    let ro_pkg = OoxmlPackage::from_bytes(&ro_bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut ro_store = TreeDocumentStore::new(ro_pkg);
    let ro_p = ro_store.index().paragraphs()[0];
    let ro_sdt = ro_store
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("sdt"))
        .unwrap()
        .id;

    assert_eq!(
        ro_store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: ro_p,
            offset: 0,
            text: "Blocked".to_owned(),
            level: 1,
            identifier: None,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: ro_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "Blocked".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: None,
            separator: None,
            paragraphs: vec![CompiledIndexParagraph {
                text: "A".to_owned(),
                style_id: "IndexHeading".to_owned(),
                is_heading: true,
            }],
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::ReplaceIndexResult {
            index_id: ro_sdt,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::RemoveIndex { index_id: ro_sdt }]),
        Err(StoreRejection::DocumentProtected)
    );
}
