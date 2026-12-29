//! Task 6 TDD integration tests for `rocx-layout` table layout:
//! grid span clamping, vertical merges, header row repetition, oversized cantSplit safety,
//! Word border conflict resolution, nested table depth cap, floating tables with
//! `DoNotBreakWrappedTables`, autofit/trHeight/vAlign/conditional styles, and
//! cell fields/bookmarks/proofing/AdjustLineHeightInTable.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits, RevisionKind};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::limits::MAX_TABLE_DEPTH;
use rocx_layout::{
    BlockBox, BorderBox, DocumentLayout, LayoutOptions, MAX_LAYOUT_PAGES, ParagraphBox, RgbColor,
    ShadingKind, TableBox, layout_document_full,
};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

fn build_pkg(doc_xml: &str, styles_xml: &str, settings_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()),
        (
            "word/settings.xml".to_owned(),
            settings_xml.as_bytes().to_vec(),
        ),
    ];
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn bundled_measurer() -> ShapedTextMeasurer {
    ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)))
}

fn default_styles() -> String {
    format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="TOC1">
                <w:name w:val="toc 1"/>
                <w:basedOn w:val="Normal"/>
            </w:style>
        </w:styles>"#
    )
}

fn page_tables(doc: &DocumentLayout, page_idx: usize) -> Vec<&TableBox> {
    let mut out = Vec::new();
    for col in doc.pages[page_idx].columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Table(t) = blk {
                out.push(t.as_ref());
            }
        }
    }
    out
}

fn cell_paragraphs(blocks: &[BlockBox]) -> Vec<&ParagraphBox> {
    blocks
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.as_ref()),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .collect()
}

fn max_nested_table_depth(table: &TableBox) -> usize {
    let mut deepest = 1usize;
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            for blk in cell.blocks.iter() {
                if let BlockBox::Table(child) = blk {
                    deepest = deepest.max(1 + max_nested_table_depth(child));
                }
            }
        }
    }
    deepest
}

fn count_store_tables_rows(elem: &OoxmlElement) -> usize {
    let mut rows = 0usize;
    for child in &elem.children {
        if let OoxmlNode::Element(ce) = child {
            if ce.kind == NodeKind::TableRow {
                rows += 1;
            }
            rows += count_store_tables_rows(ce);
        }
    }
    rows
}

#[test]
fn clamps_grid_span_to_column_count_and_allocates_vmerge_cells() {
    // Table 1: 3-column grid (2000 twips = 100pt each), row 0 has gridSpan=5 -> clamped to 3.
    // Table 2: 3-column grid, row 0 col 0 has vMerge="restart" spanning rows 0..2 with 6 lines,
    // while row 0 col 1 has gridSpan=5 (clamped to 2), and rows 1..2 cols 1..2 have 1 short line each.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                <w:tblGrid>
                    <w:gridCol w:w="2000"/>
                    <w:gridCol w:w="2000"/>
                    <w:gridCol w:w="2000"/>
                </w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:gridSpan w:val="5"/></w:tcPr>
                        <w:p><w:r><w:t>Full header</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                <w:tblGrid>
                    <w:gridCol w:w="2000"/>
                    <w:gridCol w:w="2000"/>
                    <w:gridCol w:w="2000"/>
                </w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:vMerge w:val="restart"/></w:tcPr>
                        <w:p><w:r><w:t>L1</w:t></w:r></w:p>
                        <w:p><w:r><w:t>L2</w:t></w:r></w:p>
                        <w:p><w:r><w:t>L3</w:t></w:r></w:p>
                        <w:p><w:r><w:t>L4</w:t></w:r></w:p>
                        <w:p><w:r><w:t>L5</w:t></w:r></w:p>
                        <w:p><w:r><w:t>L6</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:gridSpan w:val="5"/></w:tcPr>
                        <w:p><w:r><w:t>Span R0</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge w:val="continue"/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R2C1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &default_styles(), &settings);
    let measurer = bundled_measurer();

    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("table gridSpan and vMerge layout");
    let tables = page_tables(&layout, 0);
    assert_eq!(tables.len(), 2);

    // Table 1: row 0 gridSpan=5 clamped to 3 and matches total 300pt table width.
    let t1 = tables[0];
    assert_eq!(t1.rows.len(), 2);
    assert_eq!(t1.rows[0].cells.len(), 1);
    assert_eq!(t1.rows[0].cells[0].grid_span, 3);
    assert!((t1.rows[0].cells[0].rect.width() - 300.0).abs() < 1.0);

    // Table 2: row 0 col 1 gridSpan=5 clamped to 2; col 0 vMerge spans rows 0..=2.
    let t2 = tables[1];
    assert_eq!(t2.rows.len(), 3);
    assert_eq!(t2.rows[0].cells[0].col_index, 0);
    assert_eq!(t2.rows[0].cells[0].row_span, 3);
    assert_eq!(t2.rows[0].cells[1].col_index, 1);
    assert_eq!(t2.rows[0].cells[1].grid_span, 2);
    assert!((t2.rows[0].cells[0].rect.y0 - t2.rows[0].rect.y0).abs() < 1e-4);
    assert!((t2.rows[0].cells[0].rect.y1 - t2.rows[2].rect.y1).abs() < 1e-4);

    // Rows 0 and 1 hold single-line height, while final merged row 2 reserves the vertical overflow.
    assert!(t2.rows[0].rect.height() < 25.0);
    assert!(t2.rows[1].rect.height() < 25.0);
    assert!(t2.rows[2].rect.height() > t2.rows[1].rect.height() + 20.0);
}

#[test]
fn repeats_tbl_header_rows_when_table_splits_across_pages() {
    let mut rows_xml = String::new();
    for h in 0..2 {
        rows_xml.push_str(&format!(
            r#"<w:tr><w:trPr><w:tblHeader/><w:trHeight w:val="360" w:hRule="exact"/></w:trPr>
                <w:tc><w:p><w:r><w:t>Header {h}</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>Col B</w:t></w:r></w:p></w:tc>
            </w:tr>"#
        ));
    }
    for r in 0..38 {
        rows_xml.push_str(&format!(
            r#"<w:tr><w:trPr><w:trHeight w:val="360" w:hRule="exact"/></w:trPr>
                <w:tc><w:p><w:r><w:t>Body {r}</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>Val {r}</w:t></w:r></w:p></w:tc>
            </w:tr>"#
        ));
    }
    // 18pt per row -> 2 headers = 36pt. Page usable height = 216 - 36 = 180pt (10 rows/page -> >= 4 pages).
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                {rows_xml}
            </w:tbl>
            <w:sectPr><w:pgSz w:w="12240" w:h="4320"/><w:pgMar w:top="360" w:bottom="360" w:left="720" w:right="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &default_styles(), &settings);
    let rows_before = count_store_tables_rows(&pkg.main_part().root);
    assert_eq!(rows_before, 40);

    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("repeated tblHeader pagination");
    assert!(layout.pages.len() >= 3);

    let p0_tbl = page_tables(&layout, 0)[0];
    assert!(!p0_tbl.rows[0].is_repeated_header);
    assert!(!p0_tbl.rows[1].is_repeated_header);
    let h0_id = p0_tbl.rows[0].node_id;
    let h1_id = p0_tbl.rows[1].node_id;

    for page_idx in 1..3 {
        let tbl = page_tables(&layout, page_idx)[0];
        assert!(tbl.rows.len() >= 3);
        assert!(tbl.rows[0].is_repeated_header);
        assert!(tbl.rows[1].is_repeated_header);
        assert_eq!(tbl.rows[0].node_id, h0_id);
        assert_eq!(tbl.rows[1].node_id, h1_id);
        assert!(!tbl.rows[2].is_repeated_header);
    }

    // Store remained untouched (no synthetic row nodes inserted).
    assert_eq!(count_store_tables_rows(&pkg.main_part().root), 40);
}

#[test]
fn cant_split_taller_than_page_breaks_gracefully_without_looping() {
    let mut cell_paras = String::new();
    for i in 0..24 {
        cell_paras.push_str(&format!(
            r#"<w:p><w:r><w:t>Tall cantSplit line {i}</w:t></w:r></w:p>"#
        ));
    }
    // Page usable height = 144 - 36 = 108pt; row exceeds 300pt.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Intro paragraph before oversized cantSplit row.</w:t></w:r></w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="5000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="5000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:cantSplit/></w:trPr>
                    <w:tc>{cell_paras}</w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr><w:pgSz w:w="12240" w:h="2880"/><w:pgMar w:top="360" w:bottom="360" w:left="720" w:right="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &default_styles(), &settings);
    let measurer = bundled_measurer();

    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("oversized cantSplit terminates cleanly");
    assert!(layout.pages.len() >= 2);
    assert!(layout.pages.len() < MAX_LAYOUT_PAGES);
    assert!(layout.pages.len() <= 16);

    // Intro stayed on Page 0; oversized cantSplit row opened cleanly on Page 1.
    assert!(page_tables(&layout, 0).is_empty());
    assert!(!page_tables(&layout, 1).is_empty());
}

#[test]
fn border_conflict_resolution_follows_word_precedence() {
    // Builds nested tables exceeding MAX_TABLE_DEPTH (10 levels) inside cell (1,1).
    let mut nested = String::from(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Leaf</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    for lvl in 0..10 {
        nested = format!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="1800"/></w:tblGrid><w:tr><w:tc>{nested}<w:p><w:r><w:t>D{lvl}</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#
        );
    }

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="4" w:color="000000"/>
                        <w:left w:val="single" w:sz="4" w:color="000000"/>
                        <w:bottom w:val="single" w:sz="4" w:color="000000"/>
                        <w:right w:val="single" w:sz="4" w:color="000000"/>
                        <w:insideH w:val="single" w:sz="4" w:color="000000"/>
                        <w:insideV w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:bottom w:val="single" w:sz="24" w:color="FF0000"/>
                                <w:right w:val="double" w:sz="8" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>C00</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:top w:val="nil"/>
                                <w:right w:val="nil"/>
                                <w:left w:val="single" w:sz="8" w:color="00AA00"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>C01</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>C10</w:t></w:r></w:p></w:tc>
                    <w:tc>{nested}<w:p><w:r><w:t>C11</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &default_styles(), &settings);
    let measurer = bundled_measurer();

    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("border conflict resolution and depth cap");
    let tbl = page_tables(&layout, 0)[0];
    let row0_bottom_y = tbl.rows[0].rect.y1;
    let col0_x0 = tbl.rows[0].cells[0].rect.x0;
    let col0_x1 = tbl.rows[0].cells[0].rect.x1;
    let col1_x0 = tbl.rows[0].cells[1].rect.x0;
    let col1_x1 = tbl.rows[0].cells[1].rect.x1;
    let row0_y0 = tbl.rows[0].rect.y0;

    // Thick red cell border (3.0pt, #FF0000) beats thin black insideH (0.5pt, #000000) on col 0 boundary.
    let shared_h_col0: Vec<&BorderBox> = tbl
        .borders
        .iter()
        .filter(|b| {
            b.rect.width() > b.rect.height()
                && ((b.rect.y0 + b.rect.y1) * 0.5 - row0_bottom_y).abs() < 1e-3
                && b.rect.x0 < col0_x1 - 1.0
                && b.rect.x1 > col0_x0 + 1.0
        })
        .collect();
    assert_eq!(shared_h_col0.len(), 1);
    assert_eq!(shared_h_col0[0].color, RgbColor::new(0xFF, 0x00, 0x00));
    assert!((shared_h_col0[0].width_pt - 3.0).abs() < 1e-4);

    // Equal-width tie: 1pt double blue (cell 0,0 right) beats 1pt single green (cell 0,1 left).
    let shared_v_row0: Vec<&BorderBox> = tbl
        .borders
        .iter()
        .filter(|b| {
            b.rect.height() > b.rect.width()
                && ((b.rect.x0 + b.rect.x1) * 0.5 - col0_x1).abs() < 1e-3
                && b.rect.y0 < row0_bottom_y - 1.0
                && b.rect.y1 > row0_y0 + 1.0
        })
        .collect();
    assert_eq!(shared_v_row0.len(), 1);
    assert_eq!(shared_v_row0[0].style_val.as_ref(), "double");
    assert_eq!(shared_v_row0[0].color, RgbColor::new(0x00, 0x00, 0xFF));

    // Explicit `nil` on cell (0,1) top & right overrides the table's default black border.
    let has_c01_top = tbl.borders.iter().any(|b| {
        b.rect.width() > b.rect.height()
            && ((b.rect.y0 + b.rect.y1) * 0.5 - row0_y0).abs() < 1e-3
            && b.rect.x1 > col1_x0 + 1.0
    });
    let has_c01_right = tbl.borders.iter().any(|b| {
        b.rect.height() > b.rect.width()
            && ((b.rect.x0 + b.rect.x1) * 0.5 - col1_x1).abs() < 1e-3
            && b.rect.y0 < row0_bottom_y - 1.0
    });
    assert!(!has_c01_top, "nil top should override table top border");
    assert!(
        !has_c01_right,
        "nil right should override table right border"
    );

    // Nested table depth capped at MAX_TABLE_DEPTH.
    let depth = max_nested_table_depth(tbl);
    assert!(depth > 1);
    assert!(
        depth <= MAX_TABLE_DEPTH,
        "nested depth {depth} exceeded {MAX_TABLE_DEPTH}"
    );
}

#[test]
fn floating_table_respects_do_not_break_wrapped_tables() {
    // Page usable height = 144 - 36 = 108pt.
    // Two 30pt paragraphs occupy 60pt, leaving 48pt on Page 1.
    // Floating table has 4 rows x 18pt = 72pt (fits on one 108pt page, not in remaining 48pt).
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:spacing w:line="600" w:lineRule="exact"/></w:pPr><w:r><w:t>Lead 1</w:t></w:r></w:p>
            <w:p><w:pPr><w:spacing w:line="600" w:lineRule="exact"/></w:pPr><w:r><w:t>Lead 2</w:t></w:r></w:p>
            <w:tbl>
                <w:tblPr>
                    <w:tblpPr w:horzAnchor="text" w:vertAnchor="text" w:tblpX="0" w:tblpY="0"/>
                    <w:tblW w:w="4000" w:type="dxa"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr><w:trPr><w:trHeight w:val="360" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>F1</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:trPr><w:trHeight w:val="360" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>F2</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:trPr><w:trHeight w:val="360" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>F3</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:trPr><w:trHeight w:val="360" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>F4</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:sectPr><w:pgSz w:w="12240" w:h="2880"/><w:pgMar w:top="360" w:bottom="360" w:left="720" w:right="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings_keep = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotBreakWrappedTables/></w:compat></w:settings>"#
    );
    let pkg_keep = build_pkg(&doc, &default_styles(), &settings_keep);
    let measurer = bundled_measurer();
    let layout_keep = layout_document_full(&pkg_keep, &measurer, None, &LayoutOptions::default())
        .expect("floating table with doNotBreakWrappedTables");
    assert_eq!(layout_keep.pages.len(), 2);
    assert!(page_tables(&layout_keep, 0).is_empty());
    let p1_tbls = page_tables(&layout_keep, 1);
    assert_eq!(p1_tbls.len(), 1);
    assert_eq!(p1_tbls[0].rows.len(), 4);

    // Without doNotBreakWrappedTables, the floating table splits across Page 1 and Page 2.
    let settings_split = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg_split = build_pkg(&doc, &default_styles(), &settings_split);
    let layout_split = layout_document_full(&pkg_split, &measurer, None, &LayoutOptions::default())
        .expect("floating table without doNotBreakWrappedTables");
    assert_eq!(layout_split.pages.len(), 2);
    assert_eq!(page_tables(&layout_split, 0).len(), 1);
    assert_eq!(page_tables(&layout_split, 1).len(), 1);
    assert_eq!(page_tables(&layout_split, 0)[0].rows.len(), 2);
    assert_eq!(page_tables(&layout_split, 1)[0].rows.len(), 2);
}

#[test]
fn table_autofit_tr_height_valign_and_conditional_styles_resolve_cleanly() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="table" w:styleId="StyledGrid">
                <w:name w:val="Styled Grid"/>
                <w:tblPr>
                    <w:tblCellMar><w:left w:w="120" w:type="dxa"/><w:right w:w="120" w:type="dxa"/></w:tblCellMar>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="4" w:color="CCCCCC"/>
                        <w:bottom w:val="single" w:sz="4" w:color="CCCCCC"/>
                        <w:insideH w:val="single" w:sz="4" w:color="CCCCCC"/>
                        <w:insideV w:val="single" w:sz="4" w:color="CCCCCC"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblStylePr w:type="firstRow">
                    <w:tcPr><w:shd w:val="clear" w:fill="1F4E79"/></w:tcPr>
                    <w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
                </w:tblStylePr>
                <w:tblStylePr w:type="band1Horz">
                    <w:tcPr><w:shd w:val="clear" w:fill="F2F2F2"/></w:tcPr>
                </w:tblStylePr>
                <w:tblStylePr w:type="nwCell">
                    <w:tcPr><w:shd w:val="clear" w:fill="0F2C47"/></w:tcPr>
                </w:tblStylePr>
            </w:style>
        </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="StyledGrid"/>
                    <w:tblLook w:val="04A0" w:firstRow="1" w:firstColumn="1" w:noHBand="0" w:noVBand="1"/>
                    <w:tblW w:w="2500" w:type="pct"/>
                    <w:tblLayout w:type="autofit"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="1440"/><w:gridCol w:w="2880"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>NW</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>HeaderLongerColumnTitle</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="1200" w:hRule="atLeast"/></w:trPr>
                    <w:tc><w:tcPr><w:vAlign w:val="top"/></w:tcPr><w:p><w:r><w:t>Top</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vAlign w:val="bottom"/></w:tcPr><w:p><w:r><w:t>Bottom</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="1000" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vAlign w:val="center"/></w:tcPr><w:p><w:r><w:t>Mid</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R2C1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("autofit + vAlign + conditional style");
    let tbl = page_tables(&layout, 0)[0];
    let col_w = layout.pages[0].columns[0].rect.width();

    // 2500 / 5000 = 50% of column width.
    assert!((tbl.rect.width() - col_w * 0.5).abs() < 2.0);
    // Column 1 is wider than column 0 due to longer content.
    assert!(tbl.rows[0].cells[1].rect.width() > tbl.rows[0].cells[0].rect.width());

    // Row 1 height >= 60pt (`atLeast` 1200 twips), Row 2 height == 50pt (`exact` 1000 twips).
    assert!(tbl.rows[1].rect.height() >= 60.0 - 1e-4);
    assert!((tbl.rows[2].rect.height() - 50.0).abs() < 1e-4);

    // vAlign: top vs bottom vs center.
    let p_top = cell_paragraphs(&tbl.rows[1].cells[0].blocks)[0];
    let p_bot = cell_paragraphs(&tbl.rows[1].cells[1].blocks)[0];
    let p_mid = cell_paragraphs(&tbl.rows[2].cells[0].blocks)[0];
    assert!(p_bot.content_rect.y0 > p_top.content_rect.y0 + 25.0);
    let mid_gap_top = p_mid.content_rect.y0 - tbl.rows[2].cells[0].rect.y0;
    let mid_gap_bot = tbl.rows[2].cells[0].rect.y1 - p_mid.content_rect.y1;
    assert!((mid_gap_top - mid_gap_bot).abs() < 1.0);

    // Conditional shading: nwCell (0F2C47), firstRow col 1 (1F4E79), band1Horz row 1 (F2F2F2).
    assert!(
        tbl.shadings
            .iter()
            .any(|s| s.kind == ShadingKind::TableCell && s.color == RgbColor::new(0x0F, 0x2C, 0x47))
    );
    assert!(
        tbl.shadings
            .iter()
            .any(|s| s.kind == ShadingKind::TableCell && s.color == RgbColor::new(0x1F, 0x4E, 0x79))
    );
    assert!(
        tbl.shadings
            .iter()
            .any(|s| s.kind == ShadingKind::TableCell && s.color == RgbColor::new(0xF2, 0xF2, 0xF2))
    );
    // White bold run inside firstRow header cell.
    let p_hdr = cell_paragraphs(&tbl.rows[0].cells[1].blocks)[0];
    assert_eq!(
        p_hdr.lines[0].runs[0].color,
        RgbColor::new(0xFF, 0xFF, 0xFF)
    );
}

#[test]
fn table_cells_settle_fields_bookmarks_proofing_and_adjust_line_height() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:p>
                            <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                            <w:bookmarkStart w:id="1" w:name="cellBm"/>
                            <w:r><w:t>Cell Heading</w:t></w:r>
                            <w:bookmarkEnd w:id="1"/>
                        </w:p>
                        <w:p>
                            <w:r><w:t>Page </w:t></w:r>
                            <w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                            <w:r><w:t> zzqqww</w:t></w:r>
                        </w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr><w:docGrid w:type="lines" w:linePitch="480"/></w:sectPr>
        </w:body></w:document>"#
    );
    let settings_no_adj = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg_no_adj = build_pkg(&doc, &default_styles(), &settings_no_adj);
    let measurer = bundled_measurer();
    let mut proof = ProofEngine::new();
    let layout_no_adj = layout_document_full(
        &pkg_no_adj,
        &measurer,
        Some(&mut proof),
        &LayoutOptions::default(),
    )
    .expect("table cell fields + proofing");

    assert_eq!(layout_no_adj.toc_entries.len(), 1);
    assert_eq!(layout_no_adj.toc_entries[0].title, "Cell Heading");
    assert!(layout_no_adj.bookmarks.contains_key("cellBm"));

    let tbl = page_tables(&layout_no_adj, 0)[0];
    let cell_ps = cell_paragraphs(&tbl.rows[0].cells[0].blocks);
    assert_eq!(cell_ps.len(), 2);
    // Proofing attached inside table cell paragraph.
    assert_eq!(cell_ps[1].proof_spans.len(), 1);
    assert_eq!(cell_ps[1].proof_squiggles.len(), 1);
    // Without adjustLineHeightInTable, line height is natural (< 24pt pitch).
    let natural_h = cell_ps[1].lines[0].rect.height();
    assert!(natural_h < 22.0);

    // With adjustLineHeightInTable, table cell lines snap to 24pt docGrid pitch.
    let settings_adj = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:adjustLineHeightInTable/></w:compat></w:settings>"#
    );
    let pkg_adj = build_pkg(&doc, &default_styles(), &settings_adj);
    let layout_adj = layout_document_full(&pkg_adj, &measurer, None, &LayoutOptions::default())
        .expect("adjustLineHeightInTable");
    let layout_adj_2 = layout_document_full(&pkg_adj, &measurer, None, &LayoutOptions::default())
        .expect("adjustLineHeightInTable repeat");
    assert_eq!(layout_adj.layout_hash(), layout_adj_2.layout_hash());

    let tbl_adj = page_tables(&layout_adj, 0)[0];
    let cell_ps_adj = cell_paragraphs(&tbl_adj.rows[0].cells[0].blocks);
    assert!((cell_ps_adj[1].lines[0].rect.height() - 24.0).abs() < 1e-4);
}

#[test]
fn vmerge_cell_carries_remaining_content_across_page_break() {
    let mut merged_paras = String::new();
    for i in 1..=12 {
        merged_paras.push_str(&format!(r"<w:p><w:r><w:t>Merged L{i}</w:t></w:r></w:p>"));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="1200" w:hRule="atLeast"/></w:trPr>
                    <w:tc>
                        <w:tcPr><w:vMerge w:val="restart"/></w:tcPr>
                        {merged_paras}
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>R0</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="1200" w:hRule="atLeast"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="1200" w:hRule="atLeast"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="4320"/>
                <w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &default_styles(), &settings);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("vmerge multi-page break");

    assert_eq!(layout.pages.len(), 2);
    let p0_tbl = page_tables(&layout, 0)[0];
    let p1_tbl = page_tables(&layout, 1)[0];
    assert_eq!(p0_tbl.rows.len(), 2);
    assert_eq!(p1_tbl.rows.len(), 1);
    assert_eq!(p0_tbl.rows[0].cells[0].row_span, 2);
    assert_eq!(p1_tbl.rows[0].cells[0].row_span, 1);

    let p0_merged = cell_paragraphs(&p0_tbl.rows[0].cells[0].blocks);
    let p1_merged = cell_paragraphs(&p1_tbl.rows[0].cells[0].blocks);
    assert!(!p0_merged.is_empty() && p0_merged.len() < 12);
    assert_eq!(p0_merged.len() + p1_merged.len(), 12);
    assert!(
        p0_merged.last().expect("last p0 para").content_rect.y1 <= p0_tbl.rows[1].rect.y1 + 0.5
    );
}

#[test]
fn cnf_style_val_corner_bits_match_ne_nw_se_sw_and_named_attrs() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="table" w:styleId="CornerTbl">
                <w:name w:val="CornerTbl"/>
                <w:tblStylePr w:type="neCell"><w:tcPr><w:shd w:val="clear" w:fill="AA0000"/></w:tcPr></w:tblStylePr>
                <w:tblStylePr w:type="nwCell"><w:tcPr><w:shd w:val="clear" w:fill="00AA00"/></w:tcPr></w:tblStylePr>
                <w:tblStylePr w:type="seCell"><w:tcPr><w:shd w:val="clear" w:fill="0000AA"/></w:tcPr></w:tblStylePr>
                <w:tblStylePr w:type="swCell"><w:tcPr><w:shd w:val="clear" w:fill="AAAA00"/></w:tcPr></w:tblStylePr>
            </w:style>
        </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="CornerTbl"/>
                    <w:tblLook w:val="0000" w:noHBand="1" w:noVBand="1"/>
                </w:tblPr>
                <w:tblGrid>
                    <w:gridCol w:w="2000"/><w:gridCol w:w="2000"/>
                    <w:gridCol w:w="2000"/><w:gridCol w:w="2000"/>
                </w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:cnfStyle w:val="000000001000"/></w:tcPr><w:p><w:r><w:t>NE</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cnfStyle w:val="000000000100"/></w:tcPr><w:p><w:r><w:t>NW</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cnfStyle w:val="000000000010"/></w:tcPr><w:p><w:r><w:t>SE</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cnfStyle w:val="000000000001"/></w:tcPr><w:p><w:r><w:t>SW</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:cnfStyle w:firstRowLastColumn="1"/></w:tcPr><w:p><w:r><w:t>NE2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cnfStyle w:firstRowFirstColumn="1"/></w:tcPr><w:p><w:r><w:t>NW2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cnfStyle w:lastRowLastColumn="1"/></w:tcPr><w:p><w:r><w:t>SE2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cnfStyle w:lastRowFirstColumn="1"/></w:tcPr><w:p><w:r><w:t>SW2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr/>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("cnfStyle");
    let tbl = page_tables(&layout, 0)[0];
    let expected = [
        RgbColor::new(0xAA, 0x00, 0x00),
        RgbColor::new(0x00, 0xAA, 0x00),
        RgbColor::new(0x00, 0x00, 0xAA),
        RgbColor::new(0xAA, 0xAA, 0x00),
    ];
    for r in 0..2 {
        for (c, want) in expected.iter().enumerate() {
            let crect = tbl.rows[r].cells[c].rect;
            let shd = tbl
                .shadings
                .iter()
                .find(|s| (s.rect.x0 - crect.x0).abs() < 0.5 && (s.rect.y0 - crect.y0).abs() < 0.5)
                .expect("cell corner shading");
            assert_eq!(shd.color, *want);
        }
    }
}

#[test]
fn tbl_pr_ex_border_override_inherits_unmentioned_table_borders() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="table" w:styleId="ExPrecedenceTbl">
                <w:name w:val="ExPrecedenceTbl"/>
                <w:tblStylePr w:type="firstRow">
                    <w:tblPr>
                        <w:tblBorders>
                            <w:top w:val="single" w:sz="16" w:color="00AA00"/>
                            <w:bottom w:val="single" w:sz="16" w:color="0000FF"/>
                        </w:tblBorders>
                    </w:tblPr>
                </w:tblStylePr>
            </w:style>
        </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="4000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="4" w:color="000000"/>
                        <w:left w:val="single" w:sz="4" w:color="000000"/>
                        <w:bottom w:val="single" w:sz="4" w:color="000000"/>
                        <w:right w:val="single" w:sz="4" w:color="000000"/>
                        <w:insideH w:val="single" w:sz="4" w:color="000000"/>
                        <w:insideV w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tblPrEx>
                        <w:tblBorders>
                            <w:top w:val="single" w:sz="24" w:color="FF0000"/>
                        </w:tblBorders>
                    </w:tblPrEx>
                    <w:tc><w:p><w:r><w:t>R0C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>R1C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="ExPrecedenceTbl"/>
                    <w:tblLook w:val="0000" w:firstRow="1" w:noHBand="1" w:noVBand="1"/>
                    <w:tblW w:w="4000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblBorders>
                        <w:left w:val="single" w:sz="4" w:color="000000"/>
                        <w:right w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tblPrEx>
                        <w:tblBorders>
                            <w:top w:val="single" w:sz="12" w:color="FF0000"/>
                        </w:tblBorders>
                    </w:tblPrEx>
                    <w:tc><w:p><w:r><w:t>S0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>S1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>S2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>S3</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr/>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("tblPrEx");
    let tbls = page_tables(&layout, 0);
    let tbl = tbls[0];
    let top_y = tbl.rows[0].rect.y0;
    let mid_y = tbl.rows[0].rect.y1;
    let bot_y = tbl.rows[1].rect.y1;
    let left_x = tbl.rows[0].cells[0].rect.x0;
    let mid_x = tbl.rows[0].cells[0].rect.x1;
    let right_x = tbl.rows[0].cells[1].rect.x1;

    fn find_h(t: &TableBox, y: f64) -> &BorderBox {
        t.borders
            .iter()
            .find(|b| {
                let yc = (b.rect.y0 + b.rect.y1) * 0.5;
                (yc - y).abs() < 0.5 && b.rect.width() > b.rect.height()
            })
            .expect("horiz border")
    }
    fn find_v(t: &TableBox, x: f64) -> &BorderBox {
        t.borders
            .iter()
            .find(|b| {
                let xc = (b.rect.x0 + b.rect.x1) * 0.5;
                (xc - x).abs() < 0.5 && b.rect.height() > b.rect.width()
            })
            .expect("vert border")
    }

    assert_eq!(find_h(tbl, top_y).color, RgbColor::new(0xFF, 0x00, 0x00));
    assert!((find_h(tbl, top_y).width_pt - 3.0).abs() < 1e-4);
    assert_eq!(find_h(tbl, mid_y).color, RgbColor::new(0x00, 0x00, 0x00));
    assert_eq!(find_h(tbl, bot_y).color, RgbColor::new(0x00, 0x00, 0x00));
    assert_eq!(find_v(tbl, left_x).color, RgbColor::new(0x00, 0x00, 0x00));
    assert_eq!(find_v(tbl, mid_x).color, RgbColor::new(0x00, 0x00, 0x00));
    assert_eq!(find_v(tbl, right_x).color, RgbColor::new(0x00, 0x00, 0x00));

    // RowEx (top = FF0000 1.5pt) beats StyleConditional FirstRow (top = 00AA00 2.0pt),
    // while unmentioned edges retain FirstRow bottom (0000FF) and TableDefault left/right (000000).
    let tbl2 = tbls[1];
    assert_eq!(
        find_h(tbl2, tbl2.rows[0].rect.y0).color,
        RgbColor::new(0xFF, 0x00, 0x00)
    );
    assert_eq!(
        find_h(tbl2, tbl2.rows[0].rect.y1).color,
        RgbColor::new(0x00, 0x00, 0xFF)
    );
    assert_eq!(
        find_v(tbl2, tbl2.rows[0].cells[0].rect.x0).color,
        RgbColor::new(0x00, 0x00, 0x00)
    );
}

#[test]
fn split_vmerge_anchor_row_keeps_continuation_cells_shading_and_content() {
    let mut col0_paras = String::new();
    for i in 1..=15 {
        col0_paras.push_str(&format!(r"<w:p><w:r><w:t>MergeLine{i}</w:t></w:r></w:p>"));
    }
    let mut col1_paras = String::new();
    for i in 1..=14 {
        col1_paras.push_str(&format!(r"<w:p><w:r><w:t>DriveLine{i}</w:t></w:r></w:p>"));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:vMerge w:val="restart"/>
                            <w:shd w:val="clear" w:fill="FFEB99"/>
                        </w:tcPr>
                        {col0_paras}
                    </w:tc>
                    <w:tc>{col1_paras}</w:tc>
                </w:tr>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:vMerge/>
                            <w:shd w:val="clear" w:fill="FFEB99"/>
                        </w:tcPr>
                        <w:p/>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>Row1Col1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="4320"/>
                <w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &default_styles(), &settings);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("split vmerge anchor");

    assert_eq!(layout.pages.len(), 2);
    let p0_tbl = page_tables(&layout, 0)[0];
    let p1_tbl = page_tables(&layout, 1)[0];

    // Page 1 has split slice 1 of anchor row.
    assert_eq!(p0_tbl.rows.len(), 1);
    assert_eq!(p0_tbl.rows[0].cells[0].row_span, 1);
    assert!(!p0_tbl.shadings.is_empty());

    // Page 2 has final slice of row 0 + row 1 merged into one row_span == 2 cell + shading down to row 1.
    assert_eq!(p1_tbl.rows.len(), 2);
    let merged_p2_cell = &p1_tbl.rows[0].cells[0];
    assert_eq!(merged_p2_cell.row_span, 2);
    assert!((merged_p2_cell.rect.y1 - p1_tbl.rows[1].rect.y1).abs() < 0.5);
    assert!(
        p1_tbl
            .shadings
            .iter()
            .any(|s| s.color == RgbColor::new(0xFF, 0xEB, 0x99)
                && (s.rect.y1 - p1_tbl.rows[1].rect.y1).abs() < 0.5)
    );

    let p0_merged = cell_paragraphs(&p0_tbl.rows[0].cells[0].blocks);
    let p1_merged = cell_paragraphs(&merged_p2_cell.blocks);
    assert!(!p0_merged.is_empty() && !p1_merged.is_empty());
    assert_eq!(p0_merged.len() + p1_merged.len(), 15);
    assert!(p0_merged.last().expect("p0 last").content_rect.y1 <= p0_tbl.rows[0].rect.y1 + 0.5);
}

#[test]
fn split_table_cell_paragraph_records_settlement_metadata_once() {
    let long_heading = "Long Split Cell Heading ".repeat(18);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2200"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:p>
                            <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                            <w:bookmarkStart w:id="1" w:name="splitCellBm"/>
                            <w:r><w:t>P</w:t></w:r>
                            <w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                            <w:fldSimple w:instr='XE "SplitTerm"'/>
                            <w:r><w:t xml:space="preserve"> {long_heading}</w:t></w:r>
                            <w:bookmarkEnd w:id="1"/>
                        </w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="220" w:hRule="exact"/></w:trPr>
                    <w:tc>
                        <w:p><w:r><w:t>Visible exact row</w:t></w:r></w:p>
                        <w:p>
                            <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                            <w:bookmarkStart w:id="2" w:name="clippedBm"/>
                            <w:r><w:t>Clipped Out Heading</w:t></w:r>
                            <w:bookmarkEnd w:id="2"/>
                        </w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="3600"/>
                <w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &default_styles(), &settings);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("split cell settlement");

    assert!(layout.pages.len() >= 2);
    assert_eq!(layout.toc_entries.len(), 1);
    assert_eq!(layout.toc_entries[0].page_index, 0);
    assert_eq!(layout.index_entries.len(), 1);
    assert_eq!(layout.index_entries[0].page_index, 0);
    let bm = layout.bookmarks.get("splitCellBm").expect("splitCellBm");
    assert_eq!(bm.page_index, 0);
    assert!(!layout.bookmarks.contains_key("clippedBm"));
    assert!(
        layout.toc_entries[0].title.starts_with("P1 "),
        "expected PAGE in split cell paragraph to settle to page 1, got: {}",
        layout.toc_entries[0].title
    );
}

#[test]
fn conditional_tbl_borders_respect_region_boundaries_and_direct_tbl_borders_beat_whole_table() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="table" w:styleId="CondBdrTbl">
                <w:name w:val="CondBdrTbl"/>
                <w:tblStylePr w:type="wholeTable">
                    <w:tblPr>
                        <w:tblBorders>
                            <w:top w:val="single" w:sz="4" w:color="111111"/>
                            <w:insideH w:val="single" w:sz="4" w:color="CCCCCC"/>
                            <w:insideV w:val="single" w:sz="4" w:color="CCCCCC"/>
                        </w:tblBorders>
                    </w:tblPr>
                    <w:tcPr>
                        <w:tcBorders><w:top w:val="single" w:sz="4" w:color="111111"/></w:tcBorders>
                    </w:tcPr>
                </w:tblStylePr>
                <w:tblStylePr w:type="firstRow">
                    <w:tblPr>
                        <w:tblBorders>
                            <w:left w:val="single" w:sz="24" w:color="0000FF"/>
                            <w:right w:val="single" w:sz="24" w:color="0000FF"/>
                            <w:bottom w:val="single" w:sz="16" w:color="00AA00"/>
                        </w:tblBorders>
                    </w:tblPr>
                </w:tblStylePr>
            </w:style>
        </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="CondBdrTbl"/>
                    <w:tblLook w:val="0000" w:firstRow="1" w:noHBand="1" w:noVBand="1"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="12" w:color="FF00FF"/>
                        <w:insideH w:val="single" w:sz="12" w:color="00FFFF"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>H0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>H2</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>B0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>F0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>F1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>F2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr/>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("conditional border precedence");
    let tbl = page_tables(&layout, 0)[0];
    let top_y = tbl.rows[0].rect.y0;
    let r0_y1 = tbl.rows[0].rect.y1;
    let r1_y1 = tbl.rows[1].rect.y1;
    let col0_x0 = tbl.rows[0].cells[0].rect.x0;
    let col0_x1 = tbl.rows[0].cells[0].rect.x1;
    let col2_x1 = tbl.rows[0].cells[2].rect.x1;

    // Direct w:tblPr/w:tblBorders top beats WholeTable top + WholeTable tcBorders.
    let top_b = tbl
        .borders
        .iter()
        .find(|b| {
            b.rect.width() > b.rect.height() && ((b.rect.y0 + b.rect.y1) * 0.5 - top_y).abs() < 0.5
        })
        .expect("top border");
    assert_eq!(top_b.color, RgbColor::new(0xFF, 0x00, 0xFF));

    // Direct w:tblPr/w:tblBorders insideH beats WholeTable insideH between rows 1 and 2.
    let inner_b = tbl
        .borders
        .iter()
        .find(|b| {
            b.rect.width() > b.rect.height() && ((b.rect.y0 + b.rect.y1) * 0.5 - r1_y1).abs() < 0.5
        })
        .expect("inner insideH border");
    assert_eq!(inner_b.color, RgbColor::new(0x00, 0xFF, 0xFF));

    // FirstRow conditional bottom border beats direct insideH at row 0 bottom.
    let hdr_bot = tbl
        .borders
        .iter()
        .find(|b| {
            b.rect.width() > b.rect.height() && ((b.rect.y0 + b.rect.y1) * 0.5 - r0_y1).abs() < 0.5
        })
        .expect("firstRow bottom border");
    assert_eq!(hdr_bot.color, RgbColor::new(0x00, 0xAA, 0x00));

    // FirstRow outer left/right blue applies to row 0 outer left/right ONLY, not interior col0/col1 boundary!
    let r0_left = tbl
        .borders
        .iter()
        .find(|b| {
            b.rect.height() > b.rect.width()
                && ((b.rect.x0 + b.rect.x1) * 0.5 - col0_x0).abs() < 0.5
                && b.rect.y0 <= top_y + 1.0
        })
        .expect("r0 outer left");
    assert_eq!(r0_left.color, RgbColor::new(0x00, 0x00, 0xFF));
    let r0_right = tbl
        .borders
        .iter()
        .find(|b| {
            b.rect.height() > b.rect.width()
                && ((b.rect.x0 + b.rect.x1) * 0.5 - col2_x1).abs() < 0.5
                && b.rect.y0 <= top_y + 1.0
        })
        .expect("r0 outer right");
    assert_eq!(r0_right.color, RgbColor::new(0x00, 0x00, 0xFF));
    let r0_interior_v = tbl
        .borders
        .iter()
        .find(|b| {
            b.rect.height() > b.rect.width()
                && ((b.rect.x0 + b.rect.x1) * 0.5 - col0_x1).abs() < 0.5
                && b.rect.y0 <= top_y + 1.0
        })
        .expect("r0 interior vertical");
    assert_eq!(r0_interior_v.color, RgbColor::new(0xCC, 0xCC, 0xCC));
}

fn assert_no_change_bars_in_table(tbl: &rocx_layout::TableBox) {
    let any_bar = tbl
        .rows
        .iter()
        .flat_map(|r| r.cells.iter())
        .flat_map(|c| cell_paragraphs(&c.blocks))
        .flat_map(|p| p.lines.iter())
        .any(|l| l.has_change_bar);
    assert!(!any_bar);
}

fn verify_table_rev_no_markup_and_original(pkg: &OoxmlPackage, measurer: &ShapedTextMeasurer) {
    let run_mode = |mode: MarkupViewMode| {
        layout_document_full(
            pkg,
            measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                ..LayoutOptions::default()
            },
        )
        .expect("table revision layout")
    };

    // NoMarkup: hides trPr/del and <w:del><w:tr>; keeps trPr/ins, <w:ins><w:tr>, and <w:ins><w:tbl>; no change bars.
    let no_markup = run_mode(MarkupViewMode::NoMarkup);
    let no_tables = page_tables(&no_markup, 0);
    assert_eq!(no_tables.len(), 2);
    assert_eq!(no_tables[0].rows.len(), 3);
    assert!((no_tables[0].rect.width() - 300.0).abs() < 0.5);
    assert!((no_tables[0].rows[0].rect.height() - 30.0).abs() < 0.5);
    assert!(
        no_tables[0]
            .shadings
            .iter()
            .any(|s| s.color == RgbColor::new(0xFF, 0xCC, 0x00))
    );
    for tbl in &no_tables {
        assert_no_change_bars_in_table(tbl);
    }

    // Original: hides trPr/ins, <w:ins><w:tr>, <w:ins><w:tbl>; keeps trPr/del & <w:del><w:tr>; resolves pre-change tblPr/trPr/tcPr.
    let orig = run_mode(MarkupViewMode::Original);
    let orig_tables = page_tables(&orig, 0);
    assert_eq!(orig_tables.len(), 1);
    assert_eq!(orig_tables[0].rows.len(), 3);
    assert!((orig_tables[0].rect.width() - 200.0).abs() < 0.5);
    assert!((orig_tables[0].rows[0].rect.height() - 15.0).abs() < 0.5);
    assert!(
        orig_tables[0]
            .shadings
            .iter()
            .any(|s| s.color == RgbColor::new(0x00, 0xCC, 0xFF))
    );
    let del_row_p0 = cell_paragraphs(&orig_tables[0].rows[1].cells[0].blocks)[0];
    assert_eq!(del_row_p0.utf16_len, "DelRow0".len() as u32);
    let wrap_del_p0 = cell_paragraphs(&orig_tables[0].rows[2].cells[0].blocks)[0];
    assert_eq!(wrap_del_p0.utf16_len, "WrapDel0".len() as u32);
    assert_no_change_bars_in_table(orig_tables[0]);
}

fn verify_table_rev_all_and_simple(pkg: &OoxmlPackage, measurer: &ShapedTextMeasurer) {
    let run_mode = |mode: MarkupViewMode, filter: MarkupFilter| {
        layout_document_full(
            pkg,
            measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                markup_filter: filter,
                ..LayoutOptions::default()
            },
        )
        .expect("table revision layout")
    };

    // AllMarkup: all 5 rows + inserted second table visible, change bars and row decorations present.
    let all = run_mode(MarkupViewMode::AllMarkup, MarkupFilter::default());
    let all_tables = page_tables(&all, 0);
    assert_eq!(all_tables.len(), 2);
    assert_eq!(all_tables[0].rows.len(), 5);
    for row in all_tables[0].rows.iter() {
        let p0 = cell_paragraphs(&row.cells[0].blocks)[0];
        assert!(p0.lines[0].has_change_bar);
        assert!(p0.lines[0].change_bar_author_color.is_some());
    }
    let del_row_run = &cell_paragraphs(&all_tables[0].rows[1].cells[1].blocks)[0].lines[0].runs[0];
    assert_eq!(
        del_row_run.revision_decoration.map(|d| d.kind),
        Some(RevisionKind::TableRowDelete)
    );
    let ins_row_run = &cell_paragraphs(&all_tables[0].rows[2].cells[0].blocks)[0].lines[0].runs[0];
    assert_eq!(
        ins_row_run.revision_decoration.map(|d| d.kind),
        Some(RevisionKind::TableRowInsert)
    );
    let ins_tbl_p = cell_paragraphs(&all_tables[1].rows[0].cells[0].blocks)[0];
    assert!(ins_tbl_p.lines[0].has_change_bar);
    assert_eq!(
        ins_tbl_p.lines[0].runs[0]
            .revision_decoration
            .map(|d| d.kind),
        Some(RevisionKind::Insertion)
    );

    // SimpleMarkup: same rows as NoMarkup, with change bars on all revised rows.
    let simple = run_mode(MarkupViewMode::SimpleMarkup, MarkupFilter::default());
    let simple_tables = page_tables(&simple, 0);
    assert_eq!(simple_tables.len(), 2);
    assert_eq!(simple_tables[0].rows.len(), 3);
    for row in simple_tables[0].rows.iter() {
        let p0 = cell_paragraphs(&row.cells[0].blocks)[0];
        assert!(p0.lines[0].has_change_bar);
        assert!(
            p0.lines[0]
                .runs
                .iter()
                .all(|r| r.revision_decoration.is_none())
        );
    }

    // Hiding Bob in AllMarkup hides Bob's deleted rows while keeping Alice's rows.
    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..MarkupFilter::default()
    };
    let filtered = run_mode(MarkupViewMode::AllMarkup, hide_bob);
    let filtered_tables = page_tables(&filtered, 0);
    assert_eq!(filtered_tables[0].rows.len(), 3);
}

#[test]
fn table_revisions_filter_rows_resolve_pr_changes_and_emit_change_bars() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblPrChange w:id="1" w:author="Alice">
                        <w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr>
                    </w:tblPrChange>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr>
                        <w:trHeight w:val="600" w:hRule="exact"/>
                        <w:trPrChange w:id="2" w:author="Bob">
                            <w:trPr><w:trHeight w:val="300" w:hRule="exact"/></w:trPr>
                        </w:trPrChange>
                    </w:trPr>
                    <w:tc>
                        <w:tcPr>
                            <w:shd w:val="clear" w:color="auto" w:fill="FFCC00"/>
                            <w:tcPrChange w:id="3" w:author="Alice">
                                <w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="00CCFF"/></w:tcPr>
                            </w:tcPrChange>
                        </w:tcPr>
                        <w:p><w:r><w:t>R0C0</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:del w:id="4" w:author="Bob"/></w:trPr>
                    <w:tc><w:p><w:del w:id="5" w:author="Bob"><w:r><w:delText>DelRow0</w:delText></w:r></w:del></w:p></w:tc>
                    <w:tc><w:p><w:r><w:delText>DelRow1</w:delText></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:ins w:id="6" w:author="Alice"/></w:trPr>
                    <w:tc><w:p><w:r><w:t>InsRow0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>InsRow1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:del w:id="7" w:author="Bob">
                    <w:tr>
                        <w:tc><w:p><w:r><w:delText>WrapDel0</w:delText></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:delText>WrapDel1</w:delText></w:r></w:p></w:tc>
                    </w:tr>
                </w:del>
                <w:ins w:id="8" w:author="Alice">
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>WrapIns0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>WrapIns1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:ins>
            </w:tbl>
            <w:ins w:id="9" w:author="Alice">
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>InsTbl</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            </w:ins>
        </w:body></w:document>"#
    );
    let styles = default_styles();
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings);
    let measurer = bundled_measurer();

    verify_table_rev_no_markup_and_original(&pkg, &measurer);
    verify_table_rev_all_and_simple(&pkg, &measurer);
}

#[test]
fn table_cell_ins_del_merge_render_across_markup_modes_and_filters() {
    use rocx_contracts::RevisionKind;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:vMerge w:val="restart"/>
                            <w:cellMerge w:id="1" w:author="Carol" w:vMerge="rest"/>
                        </w:tcPr>
                        <w:p><w:r><w:t>Top</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:cellIns w:id="2" w:author="Alice"/></w:tcPr>
                        <w:p><w:r><w:t>InsCell</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:cellDel w:id="3" w:author="Bob"/></w:tcPr>
                        <w:p><w:r><w:delText>DelCell</w:delText></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:vMerge/>
                            <w:cellMerge w:id="4" w:author="Carol" w:vMerge="cont" w:vMergeOrig="rest"/>
                        </w:tcPr>
                        <w:p><w:r><w:t>Bot</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(
        &doc,
        &default_styles(),
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
    );
    let measurer = bundled_measurer();

    let run = |mode: MarkupViewMode, filter: MarkupFilter| {
        layout_document_full(
            &pkg,
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                markup_filter: filter,
                ..LayoutOptions::default()
            },
        )
        .expect("layout")
    };

    // NoMarkup omits cellDel cell and keeps cellIns + merged row_span=2
    let no_markup = run(MarkupViewMode::NoMarkup, MarkupFilter::default());
    let no_tbl = page_tables(&no_markup, 0)[0];
    assert_eq!(no_tbl.rows[0].cells.len(), 2);
    assert_eq!(no_tbl.rows[0].cells[0].row_span, 2);
    assert!(
        no_tbl.rows[0]
            .cells
            .iter()
            .all(|c| c.revision_decoration.is_none())
    );

    // Original excludes cellIns, restores cellDel, and restores vMergeOrig (unmerged row 0)
    let orig = run(MarkupViewMode::Original, MarkupFilter::default());
    let orig_tbl = page_tables(&orig, 0)[0];
    assert_eq!(orig_tbl.rows[0].cells.len(), 2);
    assert_eq!(orig_tbl.rows[0].cells[0].row_span, 1);
    let orig_del_len: u32 = cell_paragraphs(&orig_tbl.rows[0].cells[1].blocks)[0].lines[0]
        .runs
        .iter()
        .map(|r| r.utf16_len)
        .sum();
    assert_eq!(orig_del_len, 7, "Original restores DelCell delText run");

    // SimpleMarkup omits cellDel cell but emits row change bars
    let simple = run(MarkupViewMode::SimpleMarkup, MarkupFilter::default());
    let simple_tbl = page_tables(&simple, 0)[0];
    assert_eq!(simple_tbl.rows[0].cells.len(), 2);
    assert!(cell_paragraphs(&simple_tbl.rows[0].cells[0].blocks)[0].lines[0].has_change_bar);

    // AllMarkup includes all 3 cells with TableCellMerge, TableCellInsert, TableCellDelete decorations
    let all = run(MarkupViewMode::AllMarkup, MarkupFilter::default());
    let all_tbl = page_tables(&all, 0)[0];
    assert_eq!(all_tbl.rows[0].cells.len(), 3);
    assert_eq!(
        all_tbl.rows[0].cells[0].revision_decoration.map(|d| d.kind),
        Some(RevisionKind::TableCellMerge)
    );
    assert_eq!(
        all_tbl.rows[0].cells[1].revision_decoration.map(|d| d.kind),
        Some(RevisionKind::TableCellInsert)
    );
    assert_eq!(
        all_tbl.rows[0].cells[2].revision_decoration.map(|d| d.kind),
        Some(RevisionKind::TableCellDelete)
    );

    // Hiding Bob omits Bob's cellDel cell in AllMarkup
    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..MarkupFilter::default()
    };
    let filtered = run(MarkupViewMode::AllMarkup, hide_bob);
    assert_eq!(page_tables(&filtered, 0)[0].rows[0].cells.len(), 2);
}

#[test]
fn tracked_2x2_table_merge_projects_clean_grid_and_content_across_all_modes_and_round_trip() {
    use rocx_store::{
        StoryScope, TransactionOptions, TreeDocOp, TreePackageStore, validate_package_invariants,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(
        &doc,
        &default_styles(),
        &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#),
    );
    let mut store = TreePackageStore::new(pkg);
    let tbl_id = store.body().index().tables()[0];
    let tbl_el = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.id == tbl_id)
        .unwrap();
    let cell_ids: Vec<_> = tbl_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .flat_map(|r| {
            r.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.kind == NodeKind::TableCell)
                .map(|c| c.id)
        })
        .collect();
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::MergeTableCellsTracked {
                table_id: tbl_id,
                cell_ids,
                revision_id: 1,
                author: "Alice".to_owned(),
                date: "2026-12-15T00:00:00Z".to_owned(),
            }],
            TransactionOptions::default(),
        )
        .unwrap();
    validate_package_invariants(store.package()).unwrap();

    let measurer = bundled_measurer();
    let run = |mode: MarkupViewMode| {
        layout_document_full(
            store.package(),
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                markup_filter: MarkupFilter::default(),
                ..LayoutOptions::default()
            },
        )
        .expect("layout")
    };

    let no_doc = run(MarkupViewMode::NoMarkup);
    let no_tbl = page_tables(&no_doc, 0)[0];
    assert_eq!(no_tbl.rows[0].cells.len(), 1);
    assert_eq!(no_tbl.rows[0].cells[0].grid_span, 2);
    assert_eq!(no_tbl.rows[0].cells[0].row_span, 2);

    let simple_doc = run(MarkupViewMode::SimpleMarkup);
    let simple_tbl = page_tables(&simple_doc, 0)[0];
    assert_eq!(simple_tbl.rows[0].cells[0].grid_span, 2);
    assert_eq!(simple_tbl.rows[0].cells[0].row_span, 2);
    assert!(cell_paragraphs(&simple_tbl.rows[0].cells[0].blocks)[0].lines[0].has_change_bar);

    let all_doc = run(MarkupViewMode::AllMarkup);
    let all_tbl = page_tables(&all_doc, 0)[0];
    assert_eq!(all_tbl.rows[0].cells[0].grid_span, 2);
    assert_eq!(all_tbl.rows[0].cells[0].row_span, 2);
    assert_eq!(
        all_tbl.rows[0].cells[0].revision_decoration.map(|d| d.kind),
        Some(RevisionKind::TableCellMerge)
    );

    // Original restores all 4 cells cleanly with grid_span=1, row_span=1, and C in row 1 col 0
    let orig_doc = run(MarkupViewMode::Original);
    let orig_tbl = page_tables(&orig_doc, 0)[0];
    assert_eq!(orig_tbl.rows.len(), 2);
    assert_eq!(orig_tbl.rows[0].cells.len(), 2);
    assert_eq!(orig_tbl.rows[1].cells.len(), 2);
    assert_eq!(orig_tbl.rows[0].cells[0].grid_span, 1);
    assert_eq!(orig_tbl.rows[0].cells[0].row_span, 1);
    assert_eq!(orig_tbl.rows[1].cells[0].grid_span, 1);
    let len_of = |c: &rocx_layout::TableCellBox| -> u32 {
        cell_paragraphs(&c.blocks)
            .iter()
            .flat_map(|p| p.lines.iter())
            .flat_map(|l| l.runs.iter())
            .map(|r| r.utf16_len)
            .sum()
    };
    assert_eq!(len_of(&orig_tbl.rows[0].cells[0]), 1);
    assert_eq!(len_of(&orig_tbl.rows[0].cells[1]), 1);
    assert_eq!(len_of(&orig_tbl.rows[1].cells[0]), 1);
    assert_eq!(len_of(&orig_tbl.rows[1].cells[1]), 1);
}
