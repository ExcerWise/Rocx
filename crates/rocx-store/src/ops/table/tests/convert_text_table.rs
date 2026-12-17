use super::*;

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
    use super::super::{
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
    use super::super::{find_tbl_pr, find_tc_pr};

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
