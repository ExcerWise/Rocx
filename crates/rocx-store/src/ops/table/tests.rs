use std::sync::Arc;

use rocx_contracts::{NodeId, ResourceLimits};

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{TableBorderEdge, TableBorderWrite, TreeDocOp, find_element_in_part};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

fn fixture_pkg(doc_xml: &str) -> OoxmlPackage {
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
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    ])
    .expect("zip fixture");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open fixture")
        .0
}

fn table_rows(tbl: &OoxmlElement) -> Vec<&Arc<OoxmlElement>> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect()
}

fn row_cells(tr: &OoxmlElement) -> Vec<&Arc<OoxmlElement>> {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
        .collect()
}

fn cell_vmerge_val(tc: &OoxmlElement) -> Option<Option<&str>> {
    let tc_pr = tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))?;
    let vm = tc_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("vMerge"))?;
    Some(vm.wml_attr("val"))
}

fn collect_text(elem: &OoxmlElement, out: &mut String) {
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => out.push_str(t.value.as_ref()),
            OoxmlNode::Element(e) => collect_text(e, out),
        }
    }
}

#[test]
fn delete_row_and_col_preserve_vmerge_gridspan_and_clear_row_height() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="500" w:hRule="exact"/></w:trPr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>KeepMe</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>TopSpan</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
    let tbl_id = store.index().tables()[0];
    let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id)
        .unwrap()
        .clone();
    let rows = table_rows(&tbl_elem);
    let r0_id = rows[0].id;
    let r1_id = rows[1].id;

    // Clear row height on r0 first, then delete r0.
    store
        .transact([TreeDocOp::SetTableRowHeight {
            row_id: r0_id,
            height_twips: None,
            rule: None,
        }])
        .expect("clear row height");
    let tbl_mid = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let r0_pr = table_rows(tbl_mid)[0]
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"));
    assert!(
        r0_pr.is_none_or(|p| !p
            .children
            .iter()
            .any(|c| c.as_element().is_some_and(|e| e.is_wml("trHeight")))),
        "trHeight must be cleared"
    );

    // Delete r0: col0 promotes to Restart with "KeepMe"; col1-2 loses vMerge since r1 is last in that merge.
    store
        .transact([TreeDocOp::DeleteTableRow { row_id: r0_id }])
        .expect("delete anchor row r0");

    let tbl_after_del_r0 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let after_rows = table_rows(tbl_after_del_r0);
    assert_eq!(after_rows.len(), 2);
    let next_r0_cells = row_cells(after_rows[0]);
    assert_eq!(cell_vmerge_val(next_r0_cells[0]), Some(Some("restart")));
    let mut migrated = String::new();
    collect_text(next_r0_cells[0], &mut migrated);
    assert_eq!(migrated, "KeepMe");
    assert_eq!(cell_vmerge_val(next_r0_cells[1]), None);

    // Delete r1 (final continuation of KeepMe? No, row 0 now anchors into row 1; delete row 0 promotes row 1 to plain cell).
    let promoted_r0_id = after_rows[0].id;
    let _ = r1_id;
    store
        .transact([TreeDocOp::DeleteTableRow {
            row_id: promoted_r0_id,
        }])
        .expect("delete promoted row");
    let tbl_one_row = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let sole_cells = row_cells(table_rows(tbl_one_row)[0]);
    assert_eq!(cell_vmerge_val(sole_cells[0]), None);

    // Delete col 1 on remaining 1x3 row shrinks cols to 2 and keeps col count valid.
    store
        .transact([TreeDocOp::DeleteTableColumn {
            table_id: tbl_id,
            col_index: 1,
        }])
        .expect("delete column 1");

    let tbl_final = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    assert_eq!(row_cells(table_rows(tbl_final)[0]).len(), 2);

    // Also test border & fill round-trip on surviving cell + D9 dual-oracle parity.
    let surv_cell: NodeId = row_cells(table_rows(tbl_final)[0])[0].id;
    store
        .transact([
            TreeDocOp::SetTableCellBorders {
                cell_ids: vec![surv_cell],
                borders: vec![TableBorderWrite::new(TableBorderEdge::Top, "single")],
            },
            TreeDocOp::SetTableCellFill {
                cell_ids: vec![surv_cell],
                fill_hex: Some("auto".to_owned()),
            },
        ])
        .expect("apply cell border and auto fill");

    let saved = store.package().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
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
}

#[test]
fn table_ops_refuse_locked_sdt_and_revision_markup() {
    let locked_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
                    <w:sdtContent>
                        <w:tbl>
                            <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>
                        </w:tbl>
                    </w:sdtContent>
                </w:sdt>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:ins w:id="1" w:author="A"><w:r><w:t>X</w:t></w:r></w:ins></w:p></w:tc><w:tc><w:p/></w:tc></w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&locked_doc));
    let locked_tbl = store.index().tables()[0];
    let rev_tbl = store.index().tables()[1];

    assert_eq!(
        store.transact([TreeDocOp::InsertTableRow {
            table_id: locked_tbl,
            row_index: 0,
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    assert_eq!(
        store.transact([TreeDocOp::DeleteTableColumn {
            table_id: rev_tbl,
            col_index: 0,
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );
}

#[test]
fn split_merged_cell_expanding_rows_keeps_sibling_vmerge_aligned() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>M0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>SpanAll</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>R2C0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R2C1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
    let tbl_id = store.index().tables()[0];
    let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id)
        .unwrap()
        .clone();
    let m0_cell_id = row_cells(table_rows(&tbl_elem)[0])[0].id;

    store
        .transact([TreeDocOp::SplitTableCell {
            cell_id: m0_cell_id,
            rows: 4,
            cols: 1,
        }])
        .expect("expand 2-row merged cell into 4 rows");

    let updated_tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let rows = table_rows(updated_tbl);
    assert_eq!(rows.len(), 5);

    // Col 0: rows 0..4 are clean standalone cells.
    for row in &rows {
        assert_eq!(cell_vmerge_val(row_cells(row)[0]), None);
    }

    // Col 1: row 0 remains unmerged (no orphan Restart); row 1 becomes Restart above inserted rows 2 & 3; row 4 stays unmerged.
    assert_eq!(cell_vmerge_val(row_cells(rows[0])[1]), None);
    assert_eq!(
        cell_vmerge_val(row_cells(rows[1])[1]),
        Some(Some("restart"))
    );
    assert_eq!(cell_vmerge_val(row_cells(rows[2])[1]), Some(None));
    assert_eq!(cell_vmerge_val(row_cells(rows[3])[1]), Some(None));
    assert_eq!(cell_vmerge_val(row_cells(rows[4])[1]), None);

    // Col 2: existing merge spanning rows 0..2 cleanly extends across rows 0..4.
    assert_eq!(
        cell_vmerge_val(row_cells(rows[0])[2]),
        Some(Some("restart"))
    );
    assert_eq!(cell_vmerge_val(row_cells(rows[1])[2]), Some(None));
    assert_eq!(cell_vmerge_val(row_cells(rows[2])[2]), Some(None));
    assert_eq!(cell_vmerge_val(row_cells(rows[3])[2]), Some(None));
    assert_eq!(cell_vmerge_val(row_cells(rows[4])[2]), None);

    let saved = store.package().to_bytes().expect("save split table");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen split table");
    assert!(warnings.is_empty());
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
}

#[test]
fn table_sort_handles_multi_key_types_headers_and_rejects_vmerge() {
    use rocx_contracts::{TableSortDirection, TableSortType};

    use crate::ops::{TableSortKey, TableSortSpec};
    use crate::package_edit::validate_package_invariants;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:tblHeader/></w:trPr>
                        <w:tc><w:p><w:r><w:t>Dept</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Amount</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Due</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>beta</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$200</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>03/15/2025</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$1,200.50</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>2025-01-09</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>alpha</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$45%</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>12.02.2025</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>alpha</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$3,000</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>2024-12-31</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>M</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
    let tbl_id = store.index().tables()[0];
    let vmerge_tbl_id = store.index().tables()[1];

    let row_col0 = |store: &TreeDocumentStore| -> Vec<Vec<String>> {
        let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        table_rows(tbl)
            .into_iter()
            .map(|tr| {
                row_cells(tr)
                    .into_iter()
                    .map(|tc| {
                        let mut s = String::new();
                        collect_text(tc, &mut s);
                        s
                    })
                    .collect()
            })
            .collect()
    };

    // Invalid specs rejected cleanly.
    assert_eq!(
        store.transact([TreeDocOp::SortTableRows {
            table_id: tbl_id,
            spec: TableSortSpec {
                keys: Vec::new(),
                has_header_row: true,
                case_sensitive: false,
            },
        }]),
        Err(StoreRejection::InvalidArgs(
            "table sort spec must have 1..=3 keys".to_owned()
        ))
    );
    assert_eq!(
        store.transact([TreeDocOp::SortTableRows {
            table_id: tbl_id,
            spec: TableSortSpec {
                keys: vec![TableSortKey {
                    column_index: 9,
                    sort_type: TableSortType::Text,
                    direction: TableSortDirection::Ascending,
                }],
                has_header_row: true,
                case_sensitive: false,
            },
        }]),
        Err(StoreRejection::InvalidArgs(
            "sort column_index 9 out of bounds for table with 3 columns".to_owned()
        ))
    );

    // Multi-key sort: col 0 Text Asc (case-insensitive), col 1 Number Desc.
    store
        .transact([TreeDocOp::SortTableRows {
            table_id: tbl_id,
            spec: TableSortSpec {
                keys: vec![
                    TableSortKey {
                        column_index: 0,
                        sort_type: TableSortType::Text,
                        direction: TableSortDirection::Ascending,
                    },
                    TableSortKey {
                        column_index: 1,
                        sort_type: TableSortType::Number,
                        direction: TableSortDirection::Descending,
                    },
                ],
                has_header_row: true,
                case_sensitive: false,
            },
        }])
        .expect("multi-key table sort succeeds");

    let rows_after = row_col0(&store);
    assert_eq!(rows_after[0][0], "Dept");
    assert_eq!(rows_after[1][1], "$3,000");
    assert_eq!(rows_after[2][1], "$1,200.50");
    assert_eq!(rows_after[3][1], "$45%");
    assert_eq!(rows_after[4][0], "beta");

    // Sort by Date Ascending while header row stays pinned via w:tblHeader even when has_header_row=false.
    store
        .transact([TreeDocOp::SortTableRows {
            table_id: tbl_id,
            spec: TableSortSpec {
                keys: vec![TableSortKey {
                    column_index: 2,
                    sort_type: TableSortType::Date,
                    direction: TableSortDirection::Ascending,
                }],
                has_header_row: false,
                case_sensitive: false,
            },
        }])
        .expect("date sort succeeds");
    let rows_by_date = row_col0(&store);
    assert_eq!(rows_by_date[0][0], "Dept");
    assert_eq!(rows_by_date[1][2], "2024-12-31");
    assert_eq!(rows_by_date[2][2], "2025-01-09");
    assert_eq!(rows_by_date[3][2], "12.02.2025");
    assert_eq!(rows_by_date[4][2], "03/15/2025");

    // Undo restores prior sort order, redo re-applies date sort.
    assert!(store.undo().is_some());
    assert_eq!(row_col0(&store)[1][1], "$3,000");
    assert!(store.redo().is_some());
    assert_eq!(row_col0(&store)[1][2], "2024-12-31");

    // Active vertical merge in sortable data rows must reject cleanly.
    assert!(matches!(
        store.transact([TreeDocOp::SortTableRows {
            table_id: vmerge_tbl_id,
            spec: TableSortSpec {
                keys: vec![TableSortKey {
                    column_index: 1,
                    sort_type: TableSortType::Number,
                    direction: TableSortDirection::Ascending,
                }],
                has_header_row: false,
                case_sensitive: false,
            },
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    validate_package_invariants(store.package()).expect("valid package invariants");

    // Case-sensitive sort, header-only vMerge allowed, and version-like "1.2.3" not misparsed as AD year 3.
    let doc_xml_edge = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:tblHeader/></w:trPr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Col</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:trPr><w:tblHeader/></w:trPr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>Sub</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>1.2.3</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>2025-01-01</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>1-2-3</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut edge_store = TreeDocumentStore::new(fixture_pkg(&doc_xml_edge));
    let edge_tbl_id = edge_store.index().tables()[0];
    edge_store
        .transact([TreeDocOp::SortTableRows {
            table_id: edge_tbl_id,
            spec: TableSortSpec {
                keys: vec![TableSortKey {
                    column_index: 1,
                    sort_type: TableSortType::Date,
                    direction: TableSortDirection::Ascending,
                }],
                has_header_row: false,
                case_sensitive: true,
            },
        }])
        .expect("header-only vMerge table sort succeeds");
    let edge_tbl = find_element_in_part(edge_store.package().main_part(), edge_tbl_id).unwrap();
    let edge_rows = table_rows(edge_tbl);
    let mut d0 = String::new();
    collect_text(row_cells(edge_rows[2])[1], &mut d0);
    // Valid ISO date sorts before non-date version strings "1.2.3" and "1-2-3".
    assert_eq!(d0, "2025-01-01");

    edge_store
        .transact([TreeDocOp::SortTableRows {
            table_id: edge_tbl_id,
            spec: TableSortSpec {
                keys: vec![TableSortKey {
                    column_index: 0,
                    sort_type: TableSortType::Text,
                    direction: TableSortDirection::Ascending,
                }],
                has_header_row: false,
                case_sensitive: true,
            },
        }])
        .expect("case-sensitive text sort succeeds");
    let edge_tbl2 = find_element_in_part(edge_store.package().main_part(), edge_tbl_id).unwrap();
    let edge_rows2 = table_rows(edge_tbl2);
    let mut t_upper = String::new();
    let mut t_lower = String::new();
    collect_text(row_cells(edge_rows2[2])[0], &mut t_upper);
    collect_text(row_cells(edge_rows2[3])[0], &mut t_lower);
    assert_eq!(t_upper, "A");
    assert_eq!(t_lower, "a");
}

#[test]
fn convert_text_table_round_trips_delimiters_and_bounds() {
    use rocx_contracts::TextTableSeparator;

    use crate::package_edit::validate_package_invariants;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Name</w:t><w:tab/><w:t>Score</w:t></w:r></w:p>
                <w:p><w:r><w:t>Alice</w:t><w:tab/><w:t>95</w:t><w:tab/><w:t>Pass</w:t></w:r></w:p>
                <w:p><w:r><w:t>Gap</w:t></w:r></w:p>
                <w:p><w:r><w:t>P1;P2</w:t></w:r></w:p>
                <w:p><w:r><w:t>P3;P4</w:t></w:r></w:p>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
    let paras = store.index().paragraphs().to_vec();

    // Non-contiguous paragraphs must be rejected.
    assert!(matches!(
        store.transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![paras[0], paras[3]],
            separator: TextTableSeparator::Tab,
            column_count: None,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // Control char separator and over-limit column count rejected.
    assert!(matches!(
        store.transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![paras[0], paras[1]],
            separator: TextTableSeparator::Other('\n'),
            column_count: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![paras[0], paras[1]],
            separator: TextTableSeparator::Paragraph,
            column_count: Some(64),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // Convert ragged Tab paragraphs -> 2x3 table, equal grid widths fitting content width.
    let change = store
        .transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![paras[0], paras[1]],
            separator: TextTableSeparator::Tab,
            column_count: None,
        }])
        .expect("convert tab paragraphs to table");
    assert_eq!(store.index().tables().len(), 1);
    let tbl_id = store.index().tables()[0];
    assert!(change.created_nodes.contains(&tbl_id));
    let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let rows = table_rows(tbl);
    assert_eq!(rows.len(), 2);
    assert_eq!(row_cells(rows[0]).len(), 3);
    assert_eq!(row_cells(rows[1]).len(), 3);
    let mut padded_cell_text = String::new();
    collect_text(row_cells(rows[0])[2], &mut padded_cell_text);
    assert_eq!(padded_cell_text, "");

    validate_package_invariants(store.package()).expect("valid package invariants");

    // Convert Table -> Text with Tab round-trips rows, and undo/redo stays atomic.
    store
        .transact([TreeDocOp::ConvertTableToText {
            table_id: tbl_id,
            separator: TextTableSeparator::Tab,
        }])
        .expect("convert table to tab text");
    assert!(store.index().tables().is_empty());
    let rt_paras = store.index().paragraphs().to_vec();
    assert_eq!(
        crate::revision_view::project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), rt_paras[0]).unwrap()
        ),
        "Name\tScore\t"
    );
    assert_eq!(
        crate::revision_view::project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), rt_paras[1]).unwrap()
        ),
        "Alice\t95\tPass"
    );
    assert!(store.undo().is_some());
    assert_eq!(store.index().tables().len(), 1);
    assert!(store.redo().is_some());
    assert!(store.index().tables().is_empty());

    // Custom ';' delimiter + Paragraph grouping round-trip.
    let p_after = store.index().paragraphs().to_vec();
    let len_p = p_after.len();
    store
        .transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![p_after[len_p - 3], p_after[len_p - 2]],
            separator: TextTableSeparator::Other(';'),
            column_count: None,
        }])
        .expect("convert semicolon paragraphs");
    let tbl2_id = store.index().tables()[0];
    store
        .transact([TreeDocOp::ConvertTableToText {
            table_id: tbl2_id,
            separator: TextTableSeparator::Paragraph,
        }])
        .expect("convert table to paragraphs");
    assert!(store.index().tables().is_empty());
    validate_package_invariants(store.package()).expect("valid final invariants");
}

#[test]
fn convert_text_to_table_inserts_trailing_empty_paragraph_guard() {
    use rocx_contracts::TextTableSeparator;

    // Converting the only paragraph in body (before w:sectPr) must synthesize a trailing
    // empty w:p so the package reloads with zero story-ending-table repair warnings.
    let body_only_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>K1,V1</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let mut trail_store = TreeDocumentStore::new(fixture_pkg(&body_only_xml));
    let only_p = trail_store.index().paragraphs()[0];
    let trail_change = trail_store
        .transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![only_p],
            separator: TextTableSeparator::Comma,
            column_count: None,
        }])
        .expect("convert sole body paragraph");
    assert_eq!(trail_store.index().tables().len(), 1);
    assert!(trail_change.created_nodes.len() > 1);
    let body_elem = trail_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let body_kinds: Vec<NodeKind> = body_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        body_kinds,
        vec![NodeKind::Table, NodeKind::Paragraph, NodeKind::Generic]
    );
    let zip_bytes = trail_store.package().to_bytes().expect("serialize");
    let (_, reload_warnings) =
        OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("reload");
    assert!(
        !reload_warnings
            .iter()
            .any(|w| w.message.contains("story-ending table")),
        "unexpected repair warning: {reload_warnings:?}"
    );

    // Trailing existing table after converted paragraph also receives trailing empty w:p after the last table.
    let preceding_tbl_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>K1,V1</w:t></w:r></w:p>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Tail</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let mut pre_store = TreeDocumentStore::new(fixture_pkg(&preceding_tbl_xml));
    let pre_p = pre_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    pre_store
        .transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![pre_p],
            separator: TextTableSeparator::Comma,
            column_count: None,
        }])
        .expect("convert preceding paragraph before trailing table");
    let pre_body = pre_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let pre_kinds: Vec<NodeKind> = pre_body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        pre_kinds,
        vec![
            NodeKind::Table,
            NodeKind::Table,
            NodeKind::Paragraph,
            NodeKind::Generic
        ]
    );

    // Nested paragraph inside TableCell also preserves trailing empty w:p after conversion.
    let cell_only_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="4800"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>X|Y</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut cell_store = TreeDocumentStore::new(fixture_pkg(&cell_only_xml));
    let outer_tbl = find_element_in_part(
        cell_store.package().main_part(),
        cell_store.index().tables()[0],
    )
    .unwrap();
    let outer_tc_id = row_cells(table_rows(outer_tbl)[0])[0].id;
    let inner_p_id = row_cells(table_rows(outer_tbl)[0])[0]
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;
    cell_store
        .transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![inner_p_id],
            separator: TextTableSeparator::Other('|'),
            column_count: None,
        }])
        .expect("convert sole paragraph inside cell");
    let updated_tc = find_element_in_part(cell_store.package().main_part(), outer_tc_id).unwrap();
    let tc_block_kinds: Vec<NodeKind> = updated_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| matches!(e.kind, NodeKind::Table | NodeKind::Paragraph))
        .map(|e| e.kind)
        .collect();
    assert_eq!(tc_block_kinds, vec![NodeKind::Table, NodeKind::Paragraph]);
}

#[test]
fn convert_text_to_table_rejects_paragraphs_spanning_subdoc() {
    use rocx_contracts::TextTableSeparator;

    use crate::namespaces::RELS_NS;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:r><w:t>A,B</w:t></w:r></w:p>
                <w:subDoc r:id="rIdSub1"/>
                <w:p><w:r><w:t>C,D</w:t></w:r></w:p>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
    let paras = store.index().paragraphs().to_vec();
    assert!(matches!(
        store.transact([TreeDocOp::ConvertTextToTable {
            paragraph_ids: vec![paras[0], paras[1]],
            separator: TextTableSeparator::Comma,
            column_count: None,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
}

#[test]
fn table_advanced_look_row_column_and_cell_properties_roundtrip_and_undo() {
    use super::{
        TableAlignment, TableCellHorizontalAlignment, TableCellMarginsSpec,
        TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec, TableRowHeightRule,
        TableWidthUnit, find_tbl_pr, find_tc_pr, find_tr_pr,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>R0C0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>R1C0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
    let tbl_id = store.index().tables()[0];
    let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let row0_id = table_rows(tbl)[0].id;
    let row1_id = table_rows(tbl)[1].id;
    let c00 = row_cells(table_rows(tbl)[0])[0].id;
    let c11 = row_cells(table_rows(tbl)[1])[1].id;

    store
        .transact([TreeDocOp::SetTableLookAndOptions {
            table_id: tbl_id,
            look: Some(TableLookSpec {
                first_row: true,
                last_row: false,
                first_column: true,
                last_column: false,
                no_h_band: false,
                no_v_band: true,
            }),
            auto_fit: Some(false),
            width: Some((4500, TableWidthUnit::Pct)),
            indent_twips: Some(360),
            default_cell_margins: Some(TableCellMarginsSpec {
                top: Some(80),
                bottom: Some(80),
                left: Some(120),
                right: Some(120),
            }),
            cell_spacing_twips: Some(Some(40)),
            floating_position: Some(Some(TableFloatingPositionSpec {
                horz_anchor: Some("margin".to_owned()),
                vert_anchor: Some("text".to_owned()),
                tblp_x_spec: Some("center".to_owned()),
                tblp_y: Some(144),
                overlap: Some("never".to_owned()),
                ..Default::default()
            })),
            caption: Some(Some("Budget".to_owned())),
            description: Some(Some("Quarterly numbers".to_owned())),
        }])
        .expect("apply SetTableLookAndOptions");

    let tbl_after = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let tbl_pr = find_tbl_pr(tbl_after).unwrap();
    assert_eq!(
        tbl_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tblLook"))
            .and_then(|e| e.wml_attr("val")),
        Some("04A0")
    );
    assert!(
        tbl_pr
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("tblpPr")))
    );

    // Row properties (including horizontal & vertical alignment).
    store
        .transact([TreeDocOp::SetTableRowProperties {
            row_ids: vec![row0_id],
            height_twips: Some(Some(600)),
            height_rule: Some(TableRowHeightRule::Exact),
            cant_split: Some(true),
            is_header: Some(true),
            row_alignment: Some(Some(TableAlignment::Center)),
            cell_h_align: Some(TableCellHorizontalAlignment::Right),
            cell_v_align: Some(Some(TableCellVerticalAlignment::Center)),
        }])
        .expect("apply SetTableRowProperties");
    let tbl_r = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let tr0 = table_rows(tbl_r)[0];
    let tr_pr0 = find_tr_pr(tr0).unwrap();
    assert!(
        tr_pr0
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("cantSplit")))
    );
    assert!(
        tr_pr0
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("tblHeader")))
    );
    let tc00 = find_element_in_part(store.package().main_part(), c00).unwrap();
    let p00 = tc00
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap();
    assert_eq!(
        p00.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .and_then(|p| p
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("jc")))
            .and_then(|jc| jc.wml_attr("val")),
        Some("right")
    );
    assert_eq!(
        find_tc_pr(tc00)
            .and_then(|p| p
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("vAlign")))
            .and_then(|v| v.wml_attr("val")),
        Some("center")
    );

    // Column & Cell properties + noWrap + tcMar reset.
    store
        .transact([TreeDocOp::SetTableColumnProperties {
            table_id: tbl_id,
            col_index: 1,
            width: Some((3000, TableWidthUnit::Dxa)),
            cell_h_align: Some(TableCellHorizontalAlignment::Center),
            cell_v_align: Some(Some(TableCellVerticalAlignment::Bottom)),
        }])
        .expect("apply SetTableColumnProperties");
    store
        .transact([TreeDocOp::SetTableCellProperties {
            cell_ids: vec![c11],
            width: Some((2500, TableWidthUnit::Pct)),
            margins: Some(Some(TableCellMarginsSpec {
                top: Some(100),
                bottom: Some(100),
                left: Some(150),
                right: Some(150),
            })),
            wrap_text: Some(false),
            v_align: Some(Some(TableCellVerticalAlignment::Top)),
            h_align: Some(TableCellHorizontalAlignment::Both),
        }])
        .expect("apply SetTableCellProperties");

    let c11_el = find_element_in_part(store.package().main_part(), c11).unwrap();
    let c11_pr = find_tc_pr(c11_el).unwrap();
    assert!(
        c11_pr
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("noWrap")))
    );
    assert!(
        c11_pr
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("tcMar")))
    );

    // Clear tcMar back to default margins and re-enable wrapping.
    store
        .transact([TreeDocOp::SetTableCellProperties {
            cell_ids: vec![c11],
            width: None,
            margins: Some(None),
            wrap_text: Some(true),
            v_align: None,
            h_align: None,
        }])
        .expect("clear tcMar and re-enable wrap");
    let c11_cleared = find_element_in_part(store.package().main_part(), c11).unwrap();
    let c11_pr_cleared = find_tc_pr(c11_cleared).unwrap();
    assert!(
        !c11_pr_cleared
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("noWrap")))
    );
    assert!(
        !c11_pr_cleared
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("tcMar")))
    );

    // Undo brings back noWrap and tcMar cleanly.
    store.undo().expect("undo cell reset");
    let c11_undone = find_element_in_part(store.package().main_part(), c11).unwrap();
    assert!(
        find_tc_pr(c11_undone)
            .unwrap()
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("noWrap")))
    );

    // Clear floating position removes tblpPr and tblOverlap.
    store
        .transact([TreeDocOp::SetTableLookAndOptions {
            table_id: tbl_id,
            look: None,
            auto_fit: None,
            width: None,
            indent_twips: None,
            default_cell_margins: None,
            cell_spacing_twips: None,
            floating_position: Some(None),
            caption: None,
            description: None,
        }])
        .expect("clear floating position");
    let tbl_unwrapped = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    assert!(
        !find_tbl_pr(tbl_unwrapped)
            .unwrap()
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("tblpPr")))
    );

    // Validation rejections.
    assert!(
        store
            .transact([TreeDocOp::SetTableColumnProperties {
                table_id: tbl_id,
                col_index: 99,
                width: None,
                cell_h_align: None,
                cell_v_align: None,
            }])
            .is_err()
    );
    assert!(
        store
            .transact([TreeDocOp::SetTableRowProperties {
                row_ids: vec![row1_id],
                height_twips: Some(Some(-5)),
                height_rule: None,
                cant_split: None,
                is_header: None,
                row_alignment: None,
                cell_h_align: None,
                cell_v_align: None,
            }])
            .is_err()
    );
}

#[test]
fn table_bidi_visual_diagonal_borders_spacing_and_captions_honor_schema_order() {
    use super::{find_tbl_pr, find_tc_pr};

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:tbl>
                <w:tblPr>
                  <w:tblStyle w:val="TableGrid"/>
                  <w:tblW w:w="6000" w:type="dxa"/>
                  <w:jc w:val="left"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                  <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                  <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
              </w:tbl>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
    let tbl_id = store.index().tables()[0];
    let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let c00 = row_cells(table_rows(tbl)[0])[0].id;

    // 1) SetTableBidiVisual inserts <w:bidiVisual/> in CT_TBLPR_SEQUENCE order (after tblStyle, before tblW/jc).
    store
        .transact([TreeDocOp::SetTableBidiVisual {
            table_id: tbl_id,
            bidi_visual: true,
        }])
        .expect("enable bidiVisual");
    let tbl_1 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let pr_1 = find_tbl_pr(tbl_1).unwrap();
    let names_1: Vec<&str> = pr_1
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    assert_eq!(names_1, vec!["tblStyle", "bidiVisual", "tblW", "jc"]);

    // Disable bidiVisual removes element; undo restores it.
    store
        .transact([TreeDocOp::SetTableBidiVisual {
            table_id: tbl_id,
            bidi_visual: false,
        }])
        .expect("disable bidiVisual");
    let tbl_2 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    assert!(
        !find_tbl_pr(tbl_2)
            .unwrap()
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("bidiVisual")))
    );
    store.undo().expect("undo disable bidiVisual");
    let tbl_2u = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    assert!(
        find_tbl_pr(tbl_2u)
            .unwrap()
            .children
            .iter()
            .any(|n| n.as_element().is_some_and(|e| e.is_wml("bidiVisual")))
    );

    // 2) SetTableCellBorders writes tl2br/tr2bl in CT_TC_BORDERS_SEQUENCE order, while SetTableProperties rejects them.
    assert!(
        store
            .transact([TreeDocOp::SetTableProperties {
                table_id: tbl_id,
                style_id: None,
                alignment: None,
                width_twips: None,
                borders: Some(vec![TableBorderWrite::new(
                    TableBorderEdge::Tl2Br,
                    "single"
                )]),
                header_row_count: None,
            }])
            .is_err()
    );
    let mut b_tl = TableBorderWrite::new(TableBorderEdge::Tl2Br, "single");
    b_tl.color = Some("CC0000".to_owned());
    b_tl.size_eighths_pt = Some(8);
    let mut b_tr = TableBorderWrite::new(TableBorderEdge::Tr2Bl, "double");
    b_tr.color = Some("00CC00".to_owned());
    b_tr.size_eighths_pt = Some(12);
    let b_top = TableBorderWrite::new(TableBorderEdge::Top, "single");
    store
        .transact([TreeDocOp::SetTableCellBorders {
            cell_ids: vec![c00],
            borders: vec![b_tr, b_top, b_tl],
        }])
        .expect("set cell diagonal borders");
    let cell_after = find_element_in_part(store.package().main_part(), c00).unwrap();
    let tc_borders = find_tc_pr(cell_after)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcBorders"))
        .unwrap();
    let border_names: Vec<&str> = tc_borders
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    assert_eq!(border_names, vec!["top", "tl2br", "tr2bl"]);

    // 3) SetTableLookAndOptions sets tblCellSpacing, tblCaption, tblDescription in schema order and clears them cleanly.
    store
        .transact([TreeDocOp::SetTableLookAndOptions {
            table_id: tbl_id,
            look: None,
            auto_fit: None,
            width: None,
            indent_twips: None,
            default_cell_margins: None,
            cell_spacing_twips: Some(Some(80)),
            floating_position: None,
            caption: Some(Some("Budget Summary".to_owned())),
            description: Some(Some("Annual figures".to_owned())),
        }])
        .expect("set spacing and captions");
    let tbl_3 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let pr_3 = find_tbl_pr(tbl_3).unwrap();
    let names_3: Vec<&str> = pr_3
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    assert_eq!(
        names_3,
        vec![
            "tblStyle",
            "bidiVisual",
            "tblW",
            "jc",
            "tblCellSpacing",
            "tblCaption",
            "tblDescription"
        ]
    );
    store
        .transact([TreeDocOp::SetTableLookAndOptions {
            table_id: tbl_id,
            look: None,
            auto_fit: None,
            width: None,
            indent_twips: None,
            default_cell_margins: None,
            cell_spacing_twips: Some(None),
            floating_position: None,
            caption: Some(None),
            description: Some(None),
        }])
        .expect("clear spacing and captions");
    let tbl_4 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let names_4: Vec<&str> = find_tbl_pr(tbl_4)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    assert_eq!(names_4, vec!["tblStyle", "bidiVisual", "tblW", "jc"]);
}
