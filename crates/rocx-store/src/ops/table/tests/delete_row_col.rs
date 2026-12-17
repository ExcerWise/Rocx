use super::*;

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
