#![forbid(unsafe_code)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use rocx_contracts::{NodeId, PartId, ResourceLimits};
use rocx_store::{
    BorderEdgeName, BorderEdgeWrite, CONTENT_TYPE_COMMENTS, CONTENT_TYPE_XML, ContentControlKind,
    ContentControlListItem, ContentControlLock, ContentControlValue, DrawingAnchorSpec,
    DrawingCrop, DrawingPositionSpec, DrawingWrap, DrawingWrapText, EquationInput,
    HeaderFooterKind, HeaderFooterType, HorizontalAlign, HorizontalPlacement,
    HorizontalRelativeFrom, LifecycleOp, ListKind, NodeKind, NoteKind, NoteNumberFormat,
    NotePosition, NoteRestartRule, OoxmlNode, OoxmlPackage, OoxmlProperty, PageFieldKind,
    PageOrientation, REL_TYPE_COMMENTS, SectionBreakType, StoreRejection, StoryScope,
    StyleDefinition, StyleKind, StyleOp, StylePatch, TabAlignment, TabLeader, TabStopWrite,
    TableAlignment, TableBorderEdge, TableBorderWrite, TableCellVerticalAlignment,
    TableRowHeightRule, TableStyleConditional, TableStylePatch, TableStyleRegion, TocEntry,
    TransactionOptions, TreeDocOp, TreeDocumentStore, TreePackageStore, VerticalPlacement,
    VerticalRelativeFrom, WatermarkSpec, convert_to_template, embedded_default_normal_dotx,
    get_style, list_comments, new_document_from_template, open_template_for_editing,
    project_final_paragraph_text, resolve_style_chain,
};

use common::{
    TINY_PNG_BYTES, TINY_SVG_BYTES, W14_NS, W15_NS, WML_NS, assert_d9_round_trip,
    build_standard_docx_bytes, default_settings_xml, find_element_ref, find_elements_by_kind,
    find_wml_elements, open_docx,
};

#[test]
fn blank_dotx_to_docx_edit_and_style_authoring_round_trips_d9() {
    let blank_doc = OoxmlPackage::new_blank();
    assert_d9_round_trip(&blank_doc);

    let blank_tpl = OoxmlPackage::new_blank_template();
    assert_d9_round_trip(&blank_tpl);

    let normal_bytes = embedded_default_normal_dotx()
        .to_bytes()
        .expect("serialize default Normal.dotx");
    let (opened_tpl, _) =
        open_template_for_editing(&normal_bytes, &ResourceLimits::DEFAULT).expect("open dotx");
    let doc_from_tpl =
        new_document_from_template(&opened_tpl, None, true).expect("new doc from template");

    let mut store = TreePackageStore::new(doc_from_tpl);
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Styled body paragraph".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert body text");

    let mut custom_para = StyleDefinition::new(StyleKind::Paragraph, "Callout", "Callout");
    custom_para.based_on = Some("Normal".to_owned());
    custom_para.next = Some("Normal".to_owned());
    custom_para.quick_style = true;
    custom_para.p_pr = vec![OoxmlProperty::val("jc", "center")];
    custom_para.r_pr = vec![
        OoxmlProperty::flag("b"),
        OoxmlProperty::val("color", "1F4E79"),
    ];
    store
        .apply_style_op(StyleOp::CreateStyle(custom_para))
        .expect("create paragraph style");

    let mut child_style =
        StyleDefinition::new(StyleKind::Paragraph, "CalloutChild", "CalloutChild");
    child_style.based_on = Some("Callout".to_owned());
    store
        .apply_style_op(StyleOp::CreateStyle(child_style))
        .expect("create child style");

    // Review Focus #5: Circular ModifyStyle basedOn cycle must fail with CircularStyleBase.
    let cycle_err = store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "Callout".to_owned(),
            patch: StylePatch {
                based_on: Some(Some("CalloutChild".to_owned())),
                ..StylePatch::default()
            },
        })
        .expect_err("circular basedOn must reject");
    assert_eq!(cycle_err, StoreRejection::CircularStyleBase);

    store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "Callout".to_owned(),
            patch: StylePatch {
                name: Some("Callout Updated".to_owned()),
                r_pr: Some(vec![
                    OoxmlProperty::flag("i"),
                    OoxmlProperty::val("sz", "26"),
                ]),
                p_borders: Some(vec![BorderEdgeWrite::new(BorderEdgeName::Left, "single")]),
                ..StylePatch::default()
            },
        })
        .expect("modify paragraph style");

    let mut tbl_style = StyleDefinition::new(StyleKind::Table, "GridAccent", "Grid Accent");
    tbl_style.tbl_borders = vec![
        TableBorderWrite::new(TableBorderEdge::Top, "single"),
        TableBorderWrite::new(TableBorderEdge::Bottom, "single"),
    ];
    tbl_style.tbl_style_pr = vec![TableStyleConditional {
        region: TableStyleRegion::FirstRow,
        p_pr: Vec::new(),
        r_pr: vec![OoxmlProperty::flag("b")],
        tbl_pr: Vec::new(),
        tbl_borders: Vec::new(),
        tr_pr: Vec::new(),
        tc_pr: Vec::new(),
        tc_borders: Vec::new(),
    }];
    store
        .apply_style_op(StyleOp::CreateStyle(tbl_style))
        .expect("create table style");

    store
        .apply_style_op(StyleOp::ModifyTableStyle {
            style_id: "GridAccent".to_owned(),
            patch: TableStylePatch {
                region: Some(TableStyleRegion::FirstRow),
                cell_fill_hex: Some(Some("D9E1F2".to_owned())),
                cell_vertical_align: Some(Some(TableCellVerticalAlignment::Center)),
                ..TableStylePatch::default()
            },
        })
        .expect("modify table style");

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![OoxmlProperty::val("pStyle", "Callout")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("apply Callout style to paragraph");

    store
        .apply_style_op(StyleOp::RenameStyle {
            style_id: "Callout".to_owned(),
            new_name: "Callout Primary".to_owned(),
            new_style_id: Some("CalloutPrimary".to_owned()),
        })
        .expect("rename and re-key style");

    let chain = resolve_style_chain(store.package(), "CalloutChild");
    assert_eq!(chain.len(), 3);
    assert_eq!(chain[0].style_id, "CalloutChild");
    assert_eq!(chain[1].style_id, "CalloutPrimary");
    assert_eq!(chain[2].style_id, "Normal");

    store
        .apply_style_op(StyleOp::DeleteStyle {
            style_id: "CalloutChild".to_owned(),
        })
        .expect("delete custom child style");
    assert!(get_style(store.package(), "CalloutChild").is_none());

    let reopened = assert_d9_round_trip(store.package());
    let as_tpl = convert_to_template(&reopened).expect("convert back to template");
    assert_d9_round_trip(&as_tpl);
}

#[test]
fn multirun_d8_formatting_rstyle_tabs_breaks_borders_numbering_and_sections_round_trip_d9() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:ind w:left="720" w:right="180"/></w:pPr><w:r><w:rPr><w:rStyle w:val="HighlightStyle"/><w:rtl/></w:rPr><w:t>Hello</w:t></w:r><w:r><w:t xml:space="preserve"> world</w:t></w:r></w:p><w:p><w:r><w:t>Second section body</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let pkg = open_docx(&doc_xml, None, None);
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];
    let p1 = store.index().paragraphs()[1];

    store
        .transact([
            TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 5,
                properties: vec![
                    OoxmlProperty::flag("b"),
                    OoxmlProperty::flag("i"),
                    OoxmlProperty::val("u", "single"),
                    OoxmlProperty::val("color", "C00000"),
                    OoxmlProperty::val("sz", "28"),
                ],
            },
            TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 6,
                end: 11,
                properties: vec![
                    OoxmlProperty::val("highlight", "yellow"),
                    OoxmlProperty::flag("strike"),
                    OoxmlProperty::val("vertAlign", "superscript"),
                ],
            },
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
            TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![
                    OoxmlProperty::val("jc", "both"),
                    OoxmlProperty::flag("keepNext"),
                    OoxmlProperty::flag("contextualSpacing"),
                ],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            },
            TreeDocOp::SetParagraphMarkProperties {
                paragraph_id: p0,
                properties: vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "24")],
            },
            TreeDocOp::SetParagraphTabStops {
                paragraph_id: p0,
                stops: vec![
                    TabStopWrite {
                        position_twips: 2880,
                        alignment: TabAlignment::Center,
                        leader: TabLeader::Dot,
                    },
                    TabStopWrite {
                        position_twips: 8640,
                        alignment: TabAlignment::Right,
                        leader: TabLeader::Underscore,
                    },
                ],
                in_force_positions_twips: vec![720],
            },
            TreeDocOp::SetParagraphBorders {
                paragraph_id: p0,
                edges: vec![
                    BorderEdgeWrite::new(BorderEdgeName::Top, "single"),
                    BorderEdgeWrite::new(BorderEdgeName::Bottom, "double"),
                ],
            },
            TreeDocOp::SetListNumbering {
                paragraph_id: p0,
                num_id: Some("1".to_owned()),
                level: Some(0),
                list_kind: Some(ListKind::Ordered),
            },
            TreeDocOp::SetListLevel {
                paragraph_id: p0,
                level: 1,
            },
            TreeDocOp::SetSectionMark {
                paragraph_id: p0,
                break_type: Some(SectionBreakType::Continuous),
            },
            TreeDocOp::SetSectionProperties {
                page_width_twips: Some(15840),
                page_height_twips: Some(12240),
                orientation: Some(PageOrientation::Landscape),
                margin_top_twips: Some(1080),
                margin_right_twips: Some(1080),
                margin_bottom_twips: Some(1080),
                margin_left_twips: Some(1080),
                anchor_paragraph_id: Some(p1),
            },
        ])
        .expect("apply D8 formatting, breaks, lists, and sections");

    let p0_elem = find_element_ref(&store.package().main_part().root, p0).expect("p0");
    assert_eq!(
        project_final_paragraph_text(p0_elem),
        "Hello\t\n\u{000C} world"
    );

    assert_d9_round_trip(store.package());
}

#[test]
fn complex_tables_nested_merges_splits_and_atomic_rejections_round_trip_d9() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="8640" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
                <w:tr><w:trPr><w:tblHeader/></w:trPr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>HeaderSpan</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>SideTop</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>NestedHost</w:t></w:r></w:p>
                        <w:tbl><w:tblGrid><w:gridCol w:w="1200"/><w:gridCol w:w="1200"/></w:tblGrid>
                            <w:tr><w:tc><w:p><w:r><w:t>InnerA</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>InnerB</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>Mid</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                </w:tr>
            </w:tbl>
            <w:p><w:r><w:t>a😀b</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let pkg = open_docx(&doc_xml, None, None);
    let mut store = TreeDocumentStore::new(pkg);

    // Review Focus #4: Cross-cell JoinParagraphs and surrogate-pair splits fail atomically.
    let inner_a = store.index().paragraphs()[2];
    let inner_b = store.index().paragraphs()[3];
    let emoji_p = *store.index().paragraphs().last().expect("emoji paragraph");
    let rev0 = store.revision();

    assert_eq!(
        store.transact([TreeDocOp::JoinParagraphs {
            first_id: inner_a,
            second_id: inner_b,
        }]),
        Err(StoreRejection::NotAdjacentSiblings)
    );
    assert_eq!(
        store.transact([TreeDocOp::InsertText {
            paragraph_id: emoji_p,
            offset: 2,
            text: "X".to_owned(),
        }]),
        Err(StoreRejection::SplitsSurrogatePair)
    );
    assert_eq!(
        store.transact([TreeDocOp::DeleteText {
            paragraph_id: emoji_p,
            start: 0,
            end: 2,
        }]),
        Err(StoreRejection::SplitsSurrogatePair)
    );
    assert_eq!(
        store.transact([TreeDocOp::SplitParagraph {
            paragraph_id: emoji_p,
            offset: 2,
            tail_style_id: None,
        }]),
        Err(StoreRejection::SplitsSurrogatePair)
    );
    assert_eq!(store.revision(), rev0);
    assert!(!store.can_undo());

    // Insert and manipulate a new 3x3 table cleanly.
    store
        .transact([TreeDocOp::InsertTable {
            anchor_block_id: emoji_p,
            insert_after: true,
            rows: 3,
            cols: 3,
            column_widths_twips: Some(vec![2880, 2880, 2880]),
            style_id: Some("TableGrid".to_owned()),
        }])
        .expect("insert 3x3 table");

    let new_tbl_id = *store.index().tables().last().expect("new table");
    let rows = collect_table_rows(store.package().main_part(), new_tbl_id);
    let row1_cells = collect_row_cells(store.package().main_part(), rows[1]);
    let row2_cells = collect_row_cells(store.package().main_part(), rows[2]);

    store
        .transact([
            TreeDocOp::SetTableProperties {
                table_id: new_tbl_id,
                style_id: Some(Some("TableGrid".to_owned())),
                alignment: Some(Some(TableAlignment::Center)),
                width_twips: Some(Some(8640)),
                borders: Some(vec![
                    TableBorderWrite::new(TableBorderEdge::Top, "single"),
                    TableBorderWrite::new(TableBorderEdge::Bottom, "double"),
                    TableBorderWrite::new(TableBorderEdge::InsideH, "single"),
                ]),
                header_row_count: Some(1),
            },
            TreeDocOp::SetTableRowHeight {
                row_id: rows[0],
                height_twips: Some(480),
                rule: Some(TableRowHeightRule::AtLeast),
            },
            TreeDocOp::SetTableColumnWidths {
                table_id: new_tbl_id,
                widths_twips: vec![2400, 3000, 3240],
            },
            TreeDocOp::MergeTableCells {
                table_id: new_tbl_id,
                cell_ids: vec![row1_cells[0], row1_cells[1], row2_cells[0], row2_cells[1]],
            },
        ])
        .expect("configure and merge 2x2 table region");

    let merged_cell = collect_row_cells(store.package().main_part(), rows[1])[0];
    store
        .transact([
            TreeDocOp::SetTableCellBorders {
                cell_ids: vec![merged_cell],
                borders: vec![TableBorderWrite::new(TableBorderEdge::Tl2Br, "single")],
            },
            TreeDocOp::SetTableCellFill {
                cell_ids: vec![merged_cell],
                fill_hex: Some("EDEDED".to_owned()),
            },
            TreeDocOp::SetTableCellVerticalAlignment {
                cell_ids: vec![merged_cell],
                alignment: Some(TableCellVerticalAlignment::Center),
            },
            TreeDocOp::SplitTableCell {
                cell_id: row1_cells[2],
                rows: 1,
                cols: 2,
            },
            TreeDocOp::InsertTableRow {
                table_id: new_tbl_id,
                row_index: 3,
            },
            TreeDocOp::InsertTableColumn {
                table_id: new_tbl_id,
                col_index: 0,
                width_twips: Some(1440),
            },
        ])
        .expect("cell styling, split, row/col insert");

    assert_d9_round_trip(store.package());
}

#[test]
fn headers_footers_watermark_notes_hyperlinks_and_bookmarks_round_trip_d9() {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body text with target</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let mut pkg_store = TreePackageStore::new(open_docx(&doc_xml, None, None));

    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::SetSectionFurnitureOptions {
                even_and_odd_headers: Some(true),
                different_first_page: Some(true),
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("enable even/odd and first page furniture");

    let mut header_rel_ids = Vec::new();
    for (kind, hf_type) in [
        (HeaderFooterKind::Header, HeaderFooterType::Default),
        (HeaderFooterKind::Header, HeaderFooterType::First),
        (HeaderFooterKind::Header, HeaderFooterType::Even),
        (HeaderFooterKind::Footer, HeaderFooterType::Default),
        (HeaderFooterKind::Footer, HeaderFooterType::First),
        (HeaderFooterKind::Footer, HeaderFooterType::Even),
    ] {
        let change = pkg_store
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind,
                    hf_type,
                },
                TransactionOptions::interactive(),
            )
            .expect("create header/footer");
        if let Some(StoryScope::HeaderFooter { rel_id }) = change.story {
            header_rel_ids.push(rel_id);
        }
    }

    let footer_scope = StoryScope::HeaderFooter {
        rel_id: header_rel_ids[3].clone(),
    };
    let footer_p0 = pkg_store
        .story_store(footer_scope.clone())
        .expect("open footer story")
        .index()
        .paragraphs()[0];
    pkg_store
        .transact_story(
            footer_scope,
            [TreeDocOp::InsertText {
                paragraph_id: footer_p0,
                offset: 0,
                text: "Confidential Footer".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit footer story");

    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::Text {
                    text: "CONFIDENTIAL".to_owned(),
                    font_family: Some("Calibri".to_owned()),
                    color_hex: Some("A6A6A6".to_owned()),
                    diagonal: true,
                    semitransparent: true,
                },
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("set diagonal watermark");

    let body_p0 = pkg_store.body().index().paragraphs()[0];
    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Footnote,
                paragraph_id: body_p0,
                offset: 4,
                text: "Footnote body".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert footnote");
    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Endnote,
                paragraph_id: body_p0,
                offset: 10,
                text: "Endnote body".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert endnote");
    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::SetNoteProperties {
                note_kind: NoteKind::Footnote,
                section_index: None,
                position: Some(NotePosition::PageBottom),
                number_format: Some(NoteNumberFormat::LowerRoman),
                start_at: Some(1),
                restart: Some(NoteRestartRule::EachSect),
            },
            TransactionOptions::interactive(),
        )
        .expect("set footnote properties");

    pkg_store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertBookmark {
                    paragraph_id: body_p0,
                    start: 0,
                    end: 4,
                    name: "LeadAnchor".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: body_p0,
                    start: 17,
                    end: 23,
                    url: Some("https://example.org/docs".to_owned()),
                    anchor: None,
                    tooltip: Some("Docs".to_owned()),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("insert bookmark and hyperlink");

    let link_id = find_elements_by_kind(pkg_store.package().main_part(), NodeKind::Hyperlink)[0];
    pkg_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetHyperlinkTarget {
                hyperlink_id: link_id,
                url: None,
                anchor: Some("LeadAnchor".to_owned()),
                tooltip: Some(Some("Jump to Lead".to_owned())),
            }],
            TransactionOptions::interactive(),
        )
        .expect("update hyperlink target to bookmark");

    assert_d9_round_trip(&pkg_store.snapshot());
}

#[test]
fn sdts_legacy_forms_protection_fields_toc_omml_and_drawings_round_trip_d9() {
    // Part A: Legacy form fields + dataBinding SDT under <w:documentProtection w:edit="forms"/>
    let protected_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}">
        <w:body>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="Check1"/><w:enabled/><w:checkBox><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText xml:space="preserve"> FORMCHECKBOX </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="Drop1"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="Alpha"/><w:listEntry w:val="Beta"/></w:ddList></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText xml:space="preserve"> FORMDROPDOWN </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="Text1"/><w:enabled/><w:textInput><w:default w:val="Init"/><w:maxLength w:val="20"/></w:textInput></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText xml:space="preserve"> FORMTEXT </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>Init</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:sdt>
                <w:sdtPr><w:tag w:val="OpenTag"/><w:text/></w:sdtPr>
                <w:sdtContent><w:p><w:r><w:t>Open</w:t></w:r></w:p></w:sdtContent>
            </w:sdt>
            <w:sdt>
                <w:sdtPr><w:tag w:val="BoundTag"/><w:dataBinding w:xpath="/root/item" w:storeItemID="{{12345678-1234-1234-1234-1234567890AB}}"/><w:text/></w:sdtPr>
                <w:sdtContent><w:p><w:r><w:t>Bound</w:t></w:r></w:p></w:sdtContent>
            </w:sdt>
        </w:body></w:document>"#
    );
    let forms_settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let mut forms_store =
        TreeDocumentStore::new(open_docx(&protected_doc, None, Some(&forms_settings)));
    let p0 = forms_store.index().paragraphs()[0];
    assert_eq!(
        forms_store.transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 0,
            text: "blocked".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    let fld_chars = find_elements_by_kind(forms_store.package().main_part(), NodeKind::FldChar);
    let begin_chars: Vec<NodeId> = fld_chars
        .into_iter()
        .filter(|id| {
            find_element_ref(&forms_store.package().main_part().root, *id)
                .and_then(|e| e.wml_attr("fldCharType"))
                == Some("begin")
        })
        .collect();
    let open_sdt_id = forms_store.index().content_controls()[0];
    let bound_sdt_id = forms_store.index().content_controls()[1];
    assert_eq!(
        forms_store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: bound_sdt_id,
            value: ContentControlValue::Text("Blocked".to_owned()),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    forms_store
        .transact([
            TreeDocOp::SetLegacyCheckbox {
                fld_char_id: begin_chars[0],
                checked: true,
            },
            TreeDocOp::SetLegacyDropdown {
                fld_char_id: begin_chars[1],
                selected_index: 1,
            },
            TreeDocOp::SetTextFormFieldDefault {
                fld_char_id: begin_chars[2],
                default_text: "Updated".to_owned(),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: open_sdt_id,
                value: ContentControlValue::Text("Open Updated".to_owned()),
            },
        ])
        .expect("legacy form fields and unlocked SDT succeed under forms protection");
    assert_d9_round_trip(forms_store.package());

    // Part B: Unlocked SDT variants, safe fields/TOC, OMML math, inline + anchored PNG/SVG drawings
    let unlocked_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Rich anchor paragraph</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(open_docx(&unlocked_doc, None, None));
    let anchor_p = store.index().paragraphs()[0];

    store
        .transact([
            TreeDocOp::InsertContentControl {
                anchor_id: anchor_p,
                range: Some((0, 4)),
                kind: ContentControlKind::PlainText,
                alias: Some("Title".to_owned()),
                tag: Some("title".to_owned()),
                lock: Some(ContentControlLock::SdtLocked),
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            },
            TreeDocOp::InsertContentControl {
                anchor_id: anchor_p,
                range: None,
                kind: ContentControlKind::RichText,
                alias: Some("Section".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            },
            TreeDocOp::InsertContentControl {
                anchor_id: anchor_p,
                range: None,
                kind: ContentControlKind::Checkbox { checked: false },
                alias: Some("Agree".to_owned()),
                tag: Some("agree".to_owned()),
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            },
            TreeDocOp::InsertContentControl {
                anchor_id: anchor_p,
                range: None,
                kind: ContentControlKind::Dropdown {
                    items: vec![
                        ContentControlListItem {
                            display_text: "One".to_owned(),
                            value: "1".to_owned(),
                        },
                        ContentControlListItem {
                            display_text: "Two".to_owned(),
                            value: "2".to_owned(),
                        },
                    ],
                    combo_box: false,
                },
                alias: Some("Choice".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            },
            TreeDocOp::InsertContentControl {
                anchor_id: anchor_p,
                range: None,
                kind: ContentControlKind::Date {
                    format: Some("yyyy-MM-dd".to_owned()),
                    locale: Some("en-US".to_owned()),
                },
                alias: Some("EffectiveDate".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            },
        ])
        .expect("insert 5 SDT control kinds");

    let sdts = store.index().content_controls().to_vec();
    // Order in document: [0]=PlainText (inline), [1]=Date, [2]=Dropdown, [3]=Checkbox, [4]=RichText
    store
        .transact([
            TreeDocOp::SetContentControlValue {
                sdt_id: sdts[3],
                value: ContentControlValue::Checkbox(true),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: sdts[2],
                value: ContentControlValue::ListValue("2".to_owned()),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: sdts[1],
                value: ContentControlValue::Date {
                    full_date: Some("2026-11-20T00:00:00Z".to_owned()),
                    display_text: "2026-11-20".to_owned(),
                },
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: sdts[4],
                value: ContentControlValue::Text("Rich body".to_owned()),
            },
            TreeDocOp::SetContentControlProperties {
                sdt_id: sdts[0],
                alias: Some(Some("Document Title".to_owned())),
                tag: Some(Some("doc_title".to_owned())),
                lock: Some(ContentControlLock::Unlocked),
                placeholder: None,
                tab_index: None,
                required: None,
                validation: None,
                kind: None,
            },
        ])
        .expect("update SDT values and properties");

    let mut toc_pages = BTreeMap::new();
    toc_pages.insert("Intro".to_owned(), "2".to_owned());
    let mut field_overrides = BTreeMap::new();
    field_overrides.insert("PAGE".to_owned(), "3".to_owned());

    store
        .transact([
            TreeDocOp::InsertPageField {
                paragraph_id: anchor_p,
                offset: 0,
                kind: PageFieldKind::Page,
                placeholder: Some("1".to_owned()),
            },
            TreeDocOp::InsertComplexField {
                paragraph_id: anchor_p,
                offset: 0,
                instruction: "AUTHOR".to_owned(),
                result: Some("Ada".to_owned()),
            },
            TreeDocOp::RefreshFieldResults {
                overrides: field_overrides,
            },
            TreeDocOp::InsertToc {
                anchor_block_id: anchor_p,
                insert_after: true,
                heading_max_level: 3,
                entries: vec![TocEntry {
                    title: "Introduction".to_owned(),
                    page_number: "1".to_owned(),
                    bookmark: Some("Intro".to_owned()),
                    level: 1,
                }],
            },
            TreeDocOp::InsertEquation {
                paragraph_id: anchor_p,
                offset: 0,
                equation: EquationInput::LinearText("E = mc^2".to_owned()),
            },
            TreeDocOp::InsertEquation {
                paragraph_id: anchor_p,
                offset: 0,
                equation: EquationInput::OmmlXml(format!(
                    r#"<m:oMath xmlns:m="{}"><m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f></m:oMath>"#,
                    rocx_store::OMML_NS
                )),
            },
        ])
        .expect("insert fields, TOC, and OMML equations");

    let toc_id = store
        .index()
        .content_controls()
        .iter()
        .copied()
        .find(|id| !sdts.contains(id))
        .expect("newly inserted toc sdt");
    store
        .transact([
            TreeDocOp::ReplaceTocResult {
                toc_id,
                entries: vec![TocEntry {
                    title: "Introduction".to_owned(),
                    page_number: "1".to_owned(),
                    bookmark: Some("Intro".to_owned()),
                    level: 1,
                }],
            },
            TreeDocOp::RewriteTocPageNumbers {
                toc_id,
                page_numbers: toc_pages,
            },
        ])
        .expect("update TOC result and page numbers");

    store
        .transact([
            TreeDocOp::InsertDrawing {
                paragraph_id: anchor_p,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: TINY_PNG_BYTES.to_vec(),
                name: "InlinePng".to_owned(),
                alt_text: Some("Inline PNG".to_owned()),
                anchor: None,
            },
            TreeDocOp::InsertDrawing {
                paragraph_id: anchor_p,
                offset: 1,
                width_emu: 1_828_800,
                height_emu: 914_400,
                content_type: "image/svg+xml".to_owned(),
                bytes: TINY_SVG_BYTES.to_vec(),
                name: "AnchoredSvg".to_owned(),
                alt_text: Some("Anchored SVG".to_owned()),
                anchor: Some(DrawingAnchorSpec {
                    position: DrawingPositionSpec {
                        relative_from_h: HorizontalRelativeFrom::Margin,
                        horizontal: HorizontalPlacement::Align(HorizontalAlign::Right),
                        relative_from_v: VerticalRelativeFrom::Paragraph,
                        vertical: VerticalPlacement::OffsetEmu(91_440),
                    },
                    wrap: DrawingWrap::Tight {
                        wrap_text: DrawingWrapText::BothSides,
                        polygon: Some(vec![(0, 0), (21_600, 0), (21_600, 21_600), (0, 21_600)]),
                    },
                    behind_doc: false,
                    allow_overlap: true,
                }),
            },
        ])
        .expect("insert inline PNG and anchored SVG drawings");

    let drawing_ids = store.index().drawings().to_vec();
    store
        .transact([
            TreeDocOp::ResizeDrawing {
                drawing_id: drawing_ids[0],
                width_emu: 1_000_000,
                height_emu: 1_000_000,
            },
            TreeDocOp::CropDrawing {
                drawing_id: drawing_ids[0],
                crop: DrawingCrop {
                    left: 5_000,
                    top: 5_000,
                    right: 5_000,
                    bottom: 5_000,
                },
            },
            TreeDocOp::SetDrawingMetadata {
                drawing_id: drawing_ids[1],
                name: Some("DiagramSvg".to_owned()),
                alt_text: Some(Some("Vector diagram".to_owned())),
                title: Some(Some("Diagram".to_owned())),
                hyperlink: Some(Some("https://example.org/diagram".to_owned())),
                decorative: None,
            },
            TreeDocOp::TransformDrawing {
                drawing_id: drawing_ids[1],
                rotation_60k: Some(5_400_000),
                flip_h: Some(true),
                flip_v: Some(false),
            },
        ])
        .expect("resize, crop, metadata, and transform drawings");

    assert_d9_round_trip(store.package());
}

#[test]
fn tracked_changes_property_revisions_and_comments_passthrough_round_trip_d9() {
    // Part A: <w:trackRevisions/> active refuses edits and preserves XML losslessly (Review Focus #3).
    let tracked_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Tracked doc</w:t></w:r></w:p></w:body></w:document>"#
    );
    let tracked_settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#
    );
    let mut tracked_store =
        TreeDocumentStore::new(open_docx(&tracked_doc, None, Some(&tracked_settings)));
    let tp0 = tracked_store.index().paragraphs()[0];
    assert_eq!(
        tracked_store.transact([TreeDocOp::InsertText {
            paragraph_id: tp0,
            offset: 0,
            text: "Blocked".to_owned(),
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );
    assert_d9_round_trip(tracked_store.package());

    // Part B: Inline revisions + property revisions + comments.xml + commentsExtended.xml.
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
        <w:body>
            <w:p w14:paraId="11111111">
                <w:pPr><w:ins w:id="10" w:author="Alice"/><w:pPrChange w:id="11" w:author="Alice"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr>
                <w:commentRangeStart w:id="1"/>
                <w:r><w:rPr><w:b/><w:ins w:id="12" w:author="Alice"/><w:rPrChange w:id="13" w:author="Alice"><w:rPr/></w:rPrChange></w:rPr><w:t xml:space="preserve">Lead </w:t></w:r>
                <w:ins w:id="1" w:author="Alice"><w:r><w:t>added</w:t></w:r></w:ins>
                <w:del w:id="2" w:author="Bob"><w:r><w:delText>removed</w:delText></w:r></w:del>
                <w:moveFromRangeStart w:id="3" w:name="mv1"/><w:moveFrom w:id="4" w:author="Bob"><w:r><w:t>old</w:t></w:r></w:moveFrom><w:moveFromRangeEnd w:id="3"/>
                <w:moveToRangeStart w:id="5" w:name="mv1"/><w:moveTo w:id="6" w:author="Bob"><w:r><w:t>new</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="5"/>
                <w:r><w:t xml:space="preserve"> tail</w:t></w:r>
                <w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r>
            </w:p>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:trPr><w:ins w:id="20" w:author="Alice"/><w:del w:id="21" w:author="Bob"/><w:trPrChange w:id="22" w:author="Bob"><w:trPr/></w:trPrChange></w:trPr>
                    <w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        </w:body></w:document>"#
    );
    let comments_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:comment w:id="1" w:author="Alice" w:initials="AL" w:date="2026-11-20T00:00:00Z"><w:p w14:paraId="AAAAAAAA"><w:r><w:t>Review note</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob" w:initials="BO" w:date="2026-11-20T01:00:00Z"><w:p w14:paraId="BBBBBBBB"><w:r><w:t>Resolved reply</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let comments_ext_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="AAAAAAAA" w15:done="0"/><w15:commentEx w15:paraId="BBBBBBBB" w15:paraIdParent="AAAAAAAA" w15:done="1"/></w15:commentsEx>"#
    );
    let bytes = build_standard_docx_bytes(
        &doc_xml,
        None,
        Some(&default_settings_xml()),
        &[
            ("/word/comments.xml", CONTENT_TYPE_COMMENTS),
            (
                "/word/commentsExtended.xml",
                "application/vnd.ms-word.commentsExtended+xml",
            ),
        ],
        &[
            ("rId3", REL_TYPE_COMMENTS, "comments.xml", false),
            (
                "rId4",
                "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
                "commentsExtended.xml",
                false,
            ),
        ],
        &[
            ("word/comments.xml", comments_xml.as_bytes()),
            ("word/commentsExtended.xml", comments_ext_xml.as_bytes()),
        ],
    );
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");

    // Review Focus #5: <w:ins>/<w:del> inside w:rPr/w:pPr/w:trPr remain NodeKind::Generic.
    for container_name in ["rPr", "pPr", "trPr"] {
        let mut containers = Vec::new();
        find_wml_elements(&pkg.main_part().root, container_name, &mut containers);
        let prop_rev_elems: Vec<_> = containers
            .into_iter()
            .flat_map(|c| c.children.iter())
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("ins") || e.is_wml("del"))
            .collect();
        assert!(
            !prop_rev_elems.is_empty(),
            "expected property revision elements inside {container_name}"
        );
        for elem in prop_rev_elems {
            assert_eq!(
                elem.kind,
                NodeKind::Generic,
                "property revision w:{} inside {container_name} must remain NodeKind::Generic",
                elem.local_name
            );
        }
    }

    let comments = list_comments(&pkg);
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].text, "Review note");
    assert_eq!(
        comments[0].anchored_part.as_ref().map(|p| p.as_str()),
        Some("word/document.xml")
    );
    assert_eq!(comments[1].parent_comment_id.as_deref(), Some("1"));
    assert!(comments[1].done);

    // Review Focus #3: Editing inside <w:ins>/<w:moveTo> fails with TrackedChangesUnsupported,
    // while clean edits outside revision spans succeed and preserve all revision XML.
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];
    // Final projected text: "Lead " (5) + "added" (5) + "new" (3) + " tail" (5) = 18
    assert_eq!(
        store.transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 7,
            text: "X".to_owned(),
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );
    assert_eq!(
        store.transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 11,
            text: "Y".to_owned(),
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 18,
            text: "!".to_owned(),
        }])
        .expect("clean edit outside revision spans succeeds");

    assert_d9_round_trip(store.package());
}

#[test]
fn unknown_and_pro_deferred_ooxml_and_binary_parts_survive_untouched_d9() {
    let chart_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart/></c:plotArea></c:chart></c:chartSpace>"#;
    let smartart_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:ptLst><dgm:pt modelId="{1}" type="doc"/></dgm:ptLst></dgm:dataModel>"#;
    let custom_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><invoice xmlns="urn:example:invoice"><id>INV-42</id></invoice>"#;
    let vba_bytes: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1FAKE_VBA_PROJECT_PAYLOAD";
    let ole_bytes: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1FAKE_OLE_EMBEDDING_PAYLOAD";

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Document with deferred parts</w:t></w:r></w:p></w:body></w:document>"#
    );
    let bytes = build_standard_docx_bytes(
        &doc_xml,
        None,
        None,
        &[
            (
                "/word/charts/chart1.xml",
                "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
            ),
            (
                "/word/diagrams/data1.xml",
                "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml",
            ),
            ("/customXml/item1.xml", CONTENT_TYPE_XML),
            (
                "/word/vbaProject.bin",
                "application/vnd.ms-office.vbaProject",
            ),
            (
                "/word/embeddings/oleObject1.bin",
                "application/vnd.openxmlformats-officedocument.oleObject",
            ),
        ],
        &[
            (
                "rId3",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart",
                "charts/chart1.xml",
                false,
            ),
            (
                "rId4",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData",
                "diagrams/data1.xml",
                false,
            ),
            (
                "rId5",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml",
                "../customXml/item1.xml",
                false,
            ),
            (
                "rId6",
                "http://schemas.microsoft.com/office/2006/relationships/vbaProject",
                "vbaProject.bin",
                false,
            ),
            (
                "rId7",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject",
                "embeddings/oleObject1.bin",
                false,
            ),
        ],
        &[
            ("word/charts/chart1.xml", chart_xml.as_bytes()),
            ("word/diagrams/data1.xml", smartart_xml.as_bytes()),
            ("customXml/item1.xml", custom_xml.as_bytes()),
            ("word/vbaProject.bin", vba_bytes),
            ("word/embeddings/oleObject1.bin", ole_bytes),
        ],
    );

    let (pkg, warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open deferred package");
    assert!(warnings.is_empty());

    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 28,
            text: " edited".to_owned(),
        }])
        .expect("edit document with deferred parts");

    let reopened = assert_d9_round_trip(store.package());
    assert!(
        reopened
            .part(&PartId::new("word/charts/chart1.xml").unwrap())
            .is_some()
    );
    assert!(
        reopened
            .part(&PartId::new("word/diagrams/data1.xml").unwrap())
            .is_some()
    );
    assert!(
        reopened
            .part(&PartId::new("customXml/item1.xml").unwrap())
            .is_some()
    );
    assert_eq!(
        reopened.raw_part(&PartId::new("word/vbaProject.bin").unwrap()),
        Some(vba_bytes)
    );
    assert_eq!(
        reopened.raw_part(&PartId::new("word/embeddings/oleObject1.bin").unwrap()),
        Some(ole_bytes)
    );
}

#[test]
fn optional_env_gated_real_world_corpus_round_trips_d9() {
    let Ok(dir) = std::env::var("DOCX_CORPUS_DIR") else {
        return;
    };
    let root = Path::new(&dir);
    assert!(root.is_dir(), "DOCX_CORPUS_DIR `{dir}` is not a directory");

    let mut stack = vec![root.to_path_buf()];
    while let Some(cur) = stack.pop() {
        for entry in std::fs::read_dir(&cur).expect("read corpus dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let is_word = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("docx") || e.eq_ignore_ascii_case("dotx"));
            if !is_word {
                continue;
            }
            let bytes = std::fs::read(&path).expect("read corpus file");
            let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
                .expect("open corpus document");
            assert_d9_round_trip(&pkg);
        }
    }
}

fn collect_table_rows(part: &rocx_store::OoxmlPart, table_id: NodeId) -> Vec<NodeId> {
    let tbl = find_element_ref(&part.root, table_id).expect("table element");
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .map(|e| e.id)
        .collect()
}

fn collect_row_cells(part: &rocx_store::OoxmlPart, row_id: NodeId) -> Vec<NodeId> {
    let row = find_element_ref(&part.root, row_id).expect("row element");
    row.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
        .map(|e| e.id)
        .collect()
}
