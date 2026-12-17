use super::*;

#[test]
fn table_ops_edit_grid_merges_and_refuse_invalid_deletes_and_non_rectangles() {
    let pkg = OoxmlPackage::new_blank();
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 0,
            text: "Intro".to_owned(),
        }])
        .unwrap();

    // 1) InsertTable (3x3), InsertTableRow, InsertTableColumn, MergeTableCells (2x2 rect),
    //    SplitTableCell, SetTableColumnWidths, SetTableRowHeight, SetTableProperties,
    //    SetTableCellBorders/Fill/VAlign.
    let insert_change = store
        .transact([TreeDocOp::InsertTable {
            anchor_block_id: p0,
            insert_after: true,
            rows: 3,
            cols: 3,
            column_widths_twips: Some(vec![2000, 2000, 2000]),
            style_id: Some("TableGrid".to_owned()),
        }])
        .expect("insert 3x3 table");
    assert_eq!(insert_change.impact, ImpactClass::FlowStructural);
    assert_eq!(store.index().tables().len(), 1);
    let tbl_id = store.index().tables()[0];

    // Put distinct text in cells (0,0) and (0,1) before merging (0,0)..(1,1).
    let tbl_elem = crate::ops::find_element_in_part(store.package().main_part(), tbl_id)
        .unwrap()
        .clone();
    let rows_before = cell_ids_in_table(&tbl_elem);
    assert_eq!(rows_before.len(), 3);
    assert_eq!(rows_before[0].len(), 3);

    let c00_p = crate::ops::find_element_in_part(store.package().main_part(), rows_before[0][0])
        .unwrap()
        .children[1]
        .as_element()
        .unwrap()
        .id;
    let c01_p = crate::ops::find_element_in_part(store.package().main_part(), rows_before[0][1])
        .unwrap()
        .children[1]
        .as_element()
        .unwrap()
        .id;
    store
        .transact([
            TreeDocOp::InsertText {
                paragraph_id: c00_p,
                offset: 0,
                text: "TopLeft".to_owned(),
            },
            TreeDocOp::InsertText {
                paragraph_id: c01_p,
                offset: 0,
                text: "TopRight".to_owned(),
            },
        ])
        .unwrap();

    // Non-rectangular L-shape merge fails atomically with CellsNotRectangle.
    let rev_before_bad_merge = store.revision();
    let l_shape_err = store
        .transact([TreeDocOp::MergeTableCells {
            table_id: tbl_id,
            cell_ids: vec![rows_before[0][0], rows_before[0][1], rows_before[1][0]],
        }])
        .expect_err("L-shape merge must fail");
    assert_eq!(l_shape_err, StoreRejection::CellsNotRectangle);
    assert_eq!(store.revision(), rev_before_bad_merge);

    // 2x2 rectangular merge succeeds.
    store
        .transact([TreeDocOp::MergeTableCells {
            table_id: tbl_id,
            cell_ids: vec![
                rows_before[0][0],
                rows_before[0][1],
                rows_before[1][0],
                rows_before[1][1],
            ],
        }])
        .expect("2x2 merge succeeds");

    // Split the 2x2 merged cell back into 2x2.
    store
        .transact([TreeDocOp::SplitTableCell {
            cell_id: rows_before[0][0],
            rows: 2,
            cols: 2,
        }])
        .expect("split merged 2x2 cell");

    // Insert row & column, set column widths, row height, table properties, cell styling.
    store
        .transact([
            TreeDocOp::InsertTableRow {
                table_id: tbl_id,
                row_index: 3,
            },
            TreeDocOp::InsertTableColumn {
                table_id: tbl_id,
                col_index: 3,
                width_twips: Some(1800),
            },
            TreeDocOp::SetTableColumnWidths {
                table_id: tbl_id,
                widths_twips: vec![1500, 1500, 1500, 1800],
            },
            TreeDocOp::SetTableProperties {
                table_id: tbl_id,
                style_id: Some(Some("TableGrid".to_owned())),
                alignment: Some(Some(TableAlignment::Center)),
                width_twips: Some(Some(6300)),
                borders: Some(vec![TableBorderWrite::new(TableBorderEdge::Top, "single")]),
                header_row_count: Some(1),
            },
        ])
        .expect("table row/col/width/properties");

    let tbl_after_ins = crate::ops::find_element_in_part(store.package().main_part(), tbl_id)
        .unwrap()
        .clone();
    let row0_id = tbl_after_ins
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == crate::tree::NodeKind::TableRow)
        .unwrap()
        .id;
    let first_cell_id = cell_ids_in_table(&tbl_after_ins)[0][0];
    store
        .transact([
            TreeDocOp::SetTableRowHeight {
                row_id: row0_id,
                height_twips: Some(480),
                rule: Some(TableRowHeightRule::AtLeast),
            },
            TreeDocOp::SetTableCellBorders {
                cell_ids: vec![first_cell_id],
                borders: vec![TableBorderWrite {
                    color: Some("2F5597".to_owned()),
                    size_eighths_pt: Some(8),
                    ..TableBorderWrite::new(TableBorderEdge::Bottom, "single")
                }],
            },
            TreeDocOp::SetTableCellFill {
                cell_ids: vec![first_cell_id],
                fill_hex: Some("D9E2F3".to_owned()),
            },
            TreeDocOp::SetTableCellVerticalAlignment {
                cell_ids: vec![first_cell_id],
                alignment: Some(TableCellVerticalAlignment::Center),
            },
        ])
        .expect("row height and cell styling");

    // 2) DeleteTableRow on a 1-row table and DeleteTableColumn on a 1-col table fail (`BlockRequired`).
    let small_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Only</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let small_pkg = build_fixture_package(&small_doc, None);
    let mut small_store = TreeDocumentStore::new(small_pkg);
    let small_tbl = small_store.index().tables()[0];
    let small_row = crate::ops::find_element_in_part(small_store.package().main_part(), small_tbl)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == crate::tree::NodeKind::TableRow)
        .unwrap()
        .id;
    assert_eq!(
        small_store.transact([TreeDocOp::DeleteTableRow { row_id: small_row }]),
        Err(StoreRejection::BlockRequired)
    );
    assert_eq!(
        small_store.transact([TreeDocOp::DeleteTableColumn {
            table_id: small_tbl,
            col_index: 0,
        }]),
        Err(StoreRejection::BlockRequired)
    );

    // 3) Result passes D9 save/reopen dual-oracle check.
    let saved = store.package().to_bytes().expect("save table doc");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen table doc");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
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
fn hyperlink_ops_sanitize_urls_and_prevent_nesting_and_bookmarks_insert_cleanly() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Click here now</w:t></w:r></w:p></w:body></w:document>"#
    );
    let pkg = build_fixture_package(&doc, None);
    let mut store = TreePackageStore::new(pkg);
    let p0 = store.body().index().paragraphs()[0];

    // 1) Disallowed scheme rejected cleanly.
    let bad = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertHyperlink {
                paragraph_id: p0,
                start: 6,
                end: 10,
                url: Some("javascript:alert(1)".to_owned()),
                anchor: None,
                tooltip: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect_err("javascript: URL must be rejected");
    assert!(matches!(bad, StoreRejection::InvalidArgs(_)));

    // 2) Valid external URL wraps range in <w:hyperlink r:id="..."> and creates .rels entry.
    let change = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertHyperlink {
                paragraph_id: p0,
                start: 6,
                end: 10,
                url: Some("https://example.com".to_owned()),
                anchor: None,
                tooltip: Some("Example".to_owned()),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert valid hyperlink");
    assert_eq!(change.impact, ImpactClass::Global);
    let main_id = store.package().main_part_id().clone();
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK
                && r.target_mode == TargetMode::External
                && r.raw_target == "https://example.com")
    );

    // 3) Overlapping/nesting an existing hyperlink is rejected.
    let overlap = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertHyperlink {
                paragraph_id: p0,
                start: 7,
                end: 12,
                url: Some("https://nested.example".to_owned()),
                anchor: None,
                tooltip: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect_err("overlapping hyperlink must be rejected");
    assert!(matches!(overlap, StoreRejection::InvalidOperation(_)));

    // 4) Undo removes hyperlink and external relationship cleanly; Redo restores both.
    assert!(store.undo().is_some());
    assert!(
        !store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
    );
    assert!(store.redo().is_some());
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
    );

    // 5) InsertBookmark / DeleteBookmark mints unique w:id and removes cleanly.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertBookmark {
                paragraph_id: p0,
                start: 0,
                end: 5,
                name: "IntroMark".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert bookmark");
    assert!(store.body().index().bookmark("IntroMark").is_some());

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::DeleteBookmark {
                name: "IntroMark".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("delete bookmark");
    assert!(store.body().index().bookmark("IntroMark").is_none());

    let saved = store.snapshot().to_bytes().expect("save");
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
fn lifecycle_ops_manage_headers_footers_watermarks_protection_and_notes() {
    let pkg = OoxmlPackage::new_blank();
    let mut store = TreePackageStore::new(pkg);
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Body text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    // 1) CreateHeaderFooter creates part, rel, [Content_Types] override, and w:headerReference;
    //    DeleteHeaderFooter removes reference and garbage-collects orphaned part/rel/override.
    store
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("create header");
    let hdr_id = PartId::new("word/header1.xml").unwrap();
    assert!(store.package().part(&hdr_id).is_some());
    assert_eq!(
        store.package().content_types().resolve("word/header1.xml"),
        Some(CONTENT_TYPE_HEADER)
    );
    assert!(
        store
            .package()
            .relationships()
            .find_by_type(Some(store.package().main_part_id()), REL_TYPE_HEADER)
            .is_some()
    );

    store
        .apply_lifecycle_op(
            &LifecycleOp::DeleteHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("delete header");
    assert!(store.package().part(&hdr_id).is_none());
    assert!(
        store
            .package()
            .relationships()
            .find_by_type(Some(store.package().main_part_id()), REL_TYPE_HEADER)
            .is_none()
    );

    // Also create footer + toggle furniture options.
    store
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Footer,
                hf_type: HeaderFooterType::First,
            },
            TransactionOptions::interactive(),
        )
        .expect("create first footer");
    assert_eq!(
        store.package().content_types().resolve("word/footer1.xml"),
        Some(CONTENT_TYPE_FOOTER)
    );
    assert!(
        store
            .package()
            .relationships()
            .find_by_type(Some(store.package().main_part_id()), REL_TYPE_FOOTER)
            .is_some()
    );
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetSectionFurnitureOptions {
                even_and_odd_headers: Some(true),
                different_first_page: Some(true),
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("set furniture options");

    // 2) SetWatermark creates diagonal text watermark in header; survives D9 save/reopen.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::Text {
                    text: "CONFIDENTIAL".to_owned(),
                    font_family: None,
                    color_hex: None,
                    diagonal: true,
                    semitransparent: true,
                },
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("set diagonal watermark");

    // 3) InsertNote creates word/footnotes.xml with separators (-1, 0) + id=1 + reference;
    //    DeleteNote removes both; undo restores both atomically.
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Footnote,
                paragraph_id: p0,
                offset: 4,
                text: "First note".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert footnote");
    let fn_id = PartId::new("word/footnotes.xml").unwrap();
    let fn_part = store.package().part(&fn_id).expect("footnotes.xml created");
    assert_eq!(fn_part.content_type, CONTENT_TYPE_FOOTNOTES);
    assert!(
        store
            .package()
            .relationships()
            .find_by_type(Some(store.package().main_part_id()), REL_TYPE_FOOTNOTES)
            .is_some()
    );
    assert_eq!(fn_part.root.children.len(), 3);

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetNoteProperties {
                note_kind: NoteKind::Endnote,
                section_index: None,
                position: Some(NotePosition::SectEnd),
                number_format: Some(NoteNumberFormat::LowerRoman),
                start_at: Some(1),
                restart: Some(NoteRestartRule::EachSect),
            },
            TransactionOptions::interactive(),
        )
        .expect("set endnote properties");
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Endnote,
                paragraph_id: p0,
                offset: 9,
                text: "Endnote text".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert endnote");
    let en_id = PartId::new("word/endnotes.xml").unwrap();
    assert_eq!(
        store.package().part(&en_id).unwrap().content_type,
        CONTENT_TYPE_ENDNOTES
    );
    assert!(
        store
            .package()
            .relationships()
            .find_by_type(Some(store.package().main_part_id()), REL_TYPE_ENDNOTES)
            .is_some()
    );

    store
        .apply_lifecycle_op(
            &LifecycleOp::DeleteNote {
                note_kind: NoteKind::Footnote,
                note_id: 1,
            },
            TransactionOptions::interactive(),
        )
        .expect("delete footnote");
    assert_eq!(store.package().part(&fn_id).unwrap().root.children.len(), 2);
    assert!(store.undo().is_some());
    assert_eq!(store.package().part(&fn_id).unwrap().root.children.len(), 3);

    // 4) SetDocumentProtection writes <w:documentProtection> in CT_Settings order and blocks subsequent edits.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("enable readOnly protection");
    let prot = read_document_protection(store.package());
    assert_eq!(prot.edit, DocumentProtectionEdit::ReadOnly);
    assert!(prot.enforced);
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Blocked".to_owned(),
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("clear protection");

    // 5) D9 save/reopen parity across all parts.
    let saved = store.snapshot().to_bytes().expect("save lifecycle doc");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen lifecycle");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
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
