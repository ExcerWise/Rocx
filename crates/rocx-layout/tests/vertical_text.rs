//! Integration tests for Task 2.1: Vertical Text Layout & Query Engine (`rocx-layout`).

#![forbid(unsafe_code)]

use std::sync::Arc;

use kurbo::Point;
use rocx_contracts::ResourceLimits;
use rocx_fonts::{
    DiscoveryMode, FontRegistry, ShapedTextMeasurer, TextDirection, VerticalLayoutMode,
    VerticalRunOrientation,
};
use rocx_layout::{
    BlockBox, DocumentLayout, DrawingBox, HitTestScope, LayoutOptions, LineBox, PageLayout,
    ParagraphBox, TableBox, caret_at, hit_test, layout_document_full, selection_rects,
};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

fn build_pkg(doc_xml: &str, styles_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()),
        ("word/settings.xml".to_owned(), settings.into_bytes()),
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

fn layout_pkg(doc_xml: &str, styles_xml: &str) -> DocumentLayout {
    let pkg = build_pkg(doc_xml, styles_xml);
    let measurer = bundled_measurer();
    let mut proof = ProofEngine::default();
    layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout")
}

fn collect_page_paragraphs(page: &PageLayout) -> Vec<&ParagraphBox> {
    page.columns
        .iter()
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.as_ref()),
            _ => None,
        })
        .collect()
}

fn collect_page_tables(page: &PageLayout) -> Vec<&TableBox> {
    page.columns
        .iter()
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::Table(t) => Some(t.as_ref()),
            _ => None,
        })
        .collect()
}

#[test]
fn horizontal_baseline_and_explicit_lrtb_produce_identical_layout_and_hashes() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let doc_default = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Hello horizontal baseline text.</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let doc_explicit = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Hello horizontal baseline text.</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:textDirection w:val="lrTb"/></w:sectPr>
        </w:body></w:document>"#
    );

    let l_default = layout_pkg(&doc_default, &styles);
    let l_explicit = layout_pkg(&doc_explicit, &styles);

    assert_eq!(l_default.pages[0].text_direction, TextDirection::LrTb);
    assert_eq!(l_explicit.pages[0].text_direction, TextDirection::LrTb);
    assert_eq!(
        l_default.pages[0].content_hash(),
        l_explicit.pages[0].content_hash()
    );
    let p0 = collect_page_paragraphs(&l_default.pages[0])[0];
    let p1 = collect_page_paragraphs(&l_explicit.pages[0])[0];
    assert_eq!(p0.lines[0].rect, p1.lines[0].rect);
    assert_eq!(p0.lines[0].vertical_mode, VerticalLayoutMode::Horizontal);
}

#[test]
fn section_text_direction_parses_all_six_ooxml_values() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let cases = [
        ("lrTb", TextDirection::LrTb, VerticalLayoutMode::Horizontal),
        (
            "tbRl",
            TextDirection::TbRl,
            VerticalLayoutMode::VerticalUax50Rl,
        ),
        (
            "btLr",
            TextDirection::BtLr,
            VerticalLayoutMode::VerticalRotatedCcwLr,
        ),
        (
            "lrTbV",
            TextDirection::LrTbV,
            VerticalLayoutMode::HorizontalRotatedCcw,
        ),
        (
            "tbRlV",
            TextDirection::TbRlV,
            VerticalLayoutMode::VerticalRotatedCwRl,
        ),
        (
            "tbLrV",
            TextDirection::TbLrV,
            VerticalLayoutMode::VerticalUax50Lr,
        ),
    ];

    for (val, expected_dir, expected_mode) in cases {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Word</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="6000" w:h="6000"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/><w:textDirection w:val="{val}"/></w:sectPr>
            </w:body></w:document>"#
        );
        let layout = layout_pkg(&doc, &styles);
        assert_eq!(
            layout.pages[0].text_direction, expected_dir,
            "failed for w:textDirection={val}"
        );
        let paras = collect_page_paragraphs(&layout.pages[0]);
        assert_eq!(paras[0].lines[0].vertical_mode, expected_mode);
    }
}

#[test]
fn japanese_tbrl_section_wraps_columns_right_to_left_with_mixed_upright_cjk_and_rotated_latin() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    // Compact square page: 240pt x 240pt, 36pt margins -> 168pt printable column height & width.
    // Repeat Japanese + Latin phrase enough times to force at least 2 right-to-left vertical columns.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>東京ABC日本語テスト縦書きレイアウト東京ABC日本語テスト縦書きレイアウト東京ABC</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="4800" w:h="4800"/>
                <w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>
                <w:textDirection w:val="tbRl"/>
            </w:sectPr>
        </w:body></w:document>"#
    );

    let layout = layout_pkg(&doc, &styles);
    assert_eq!(layout.pages[0].text_direction, TextDirection::TbRl);
    let para = collect_page_paragraphs(&layout.pages[0])[0];
    assert!(
        para.lines.len() >= 2,
        "expected vertical wrap into >= 2 columns, got {}",
        para.lines.len()
    );

    let l0: &LineBox = &para.lines[0];
    let l1: &LineBox = &para.lines[1];
    assert_eq!(l0.vertical_mode, VerticalLayoutMode::VerticalUax50Rl);
    // First column sits to the right of the second column (right-to-left stacking).
    assert!(
        l0.rect.x0 > l1.rect.x0,
        "expected tbRl col 0 right of col 1: l0={:?} l1={:?}",
        l0.rect,
        l1.rect
    );
    assert!(l0.rect.height() > 50.0);

    // Verify mixed CJK upright vs rotated Latin run orientations on line 0.
    let mut saw_upright = false;
    let mut saw_rotated_cw = false;
    for run in l0.runs.iter() {
        match run.vertical_orientation {
            VerticalRunOrientation::UprightVertical => {
                saw_upright = true;
                if run.glyphs.len() >= 2 {
                    assert!(
                        run.glyphs[1].y_pt > run.glyphs[0].y_pt,
                        "upright glyphs must step downward: {:?}",
                        run.glyphs
                    );
                }
            }
            VerticalRunOrientation::RotatedCw90 => {
                saw_rotated_cw = true;
                if run.glyphs.len() >= 2 {
                    assert!(
                        run.glyphs[1].y_pt > run.glyphs[0].y_pt,
                        "rotated Latin glyphs must step downward: {:?}",
                        run.glyphs
                    );
                }
            }
            other => panic!("unexpected orientation in tbRl line: {other:?}"),
        }
    }
    assert!(saw_upright, "expected upright CJK run in tbRl paragraph");
    assert!(saw_rotated_cw, "expected RotatedCw90 Latin run in tbRl paragraph");

    // Verify vertical hit-testing, caret geometry, and selection rectangles on vertical column.
    let top_hit = hit_test(
        &layout,
        0,
        Point::new(l0.rect.center().x, l0.rect.y0 + 4.0),
        HitTestScope::Body,
    )
    .expect("top hit in vertical column");
    let bot_hit = hit_test(
        &layout,
        0,
        Point::new(l0.rect.center().x, l0.rect.y1 - 4.0),
        HitTestScope::Body,
    )
    .expect("bottom hit in vertical column");
    assert!(
        bot_hit.position.utf16_offset > top_hit.position.utf16_offset,
        "moving downward in tbRl column must advance utf16 offset: top={top_hit:?} bot={bot_hit:?}"
    );

    let caret = caret_at(&layout, &top_hit.position).expect("caret in vertical line");
    assert!(caret.height_pt > 0.0);
    let sel = selection_rects(&layout, &top_hit.position, &bot_hit.position);
    assert!(!sel.is_empty(), "expected non-empty vertical selection rects");
    assert!(sel[0].rect.height() > sel[0].rect.width());
}

#[test]
fn tbrl_vertical_section_overflows_cleanly_to_multiple_pages() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let para_text = "縦書き改ページ検証用テキスト。".repeat(6);
    let mut body = String::new();
    for _ in 0..12 {
        body.push_str(&format!("<w:p><w:r><w:t>{para_text}</w:t></w:r></w:p>"));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {body}
            <w:sectPr>
                <w:pgSz w:w="3600" w:h="3600"/>
                <w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>
                <w:textDirection w:val="tbRl"/>
            </w:sectPr>
        </w:body></w:document>"#
    );

    let layout = layout_pkg(&doc, &styles);
    assert!(
        layout.pages.len() >= 2,
        "expected narrow tbRl section to overflow across >= 2 pages, got {}",
        layout.pages.len()
    );
    for page in layout.pages.iter() {
        assert_eq!(page.text_direction, TextDirection::TbRl);
    }
}

#[test]
fn table_cell_btlr_and_tbrl_headers_measure_vertical_row_height_and_stack_cleanly() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="table" w:styleId="VertCellTbl">
                <w:tcPr><w:textDirection w:val="tbRlV"/></w:tcPr>
            </w:style>
        </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr><w:tblStyle w:val="VertCellTbl"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="720"/><w:gridCol w:w="2880"/><w:gridCol w:w="1440"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:textDirection w:val="btLr"/></w:tcPr>
                        <w:p><w:r><w:t>Rotated Header Label</w:t></w:r></w:p>
                        <w:p><w:r><w:t>Second Col</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:textDirection w:val="lrTb"/></w:tcPr>
                        <w:p><w:r><w:t>Body Content</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:p><w:r><w:t>Style Inherited Vertical</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );

    let layout = layout_pkg(&doc, &styles);
    let tables = collect_page_tables(&layout.pages[0]);
    assert_eq!(tables.len(), 1);
    let row = &tables[0].rows[0];
    let cell_btlr = &row.cells[0];
    let cell_horz = &row.cells[1];
    let cell_style = &row.cells[2];

    assert_eq!(cell_btlr.text_direction, TextDirection::BtLr);
    assert_eq!(cell_horz.text_direction, TextDirection::LrTb);
    assert_eq!(cell_style.text_direction, TextDirection::TbRlV);

    // Narrow 36pt btLr column must expand vertically to accommodate the rotated string length.
    assert!(
        row.rect.height() >= 80.0,
        "expected row height expanded for btLr label, got {}",
        row.rect.height()
    );

    let p0 = match &cell_btlr.blocks[0] {
        BlockBox::Paragraph(p) => p,
        other => panic!("expected paragraph inside btLr cell, got {other:?}"),
    };
    let p1 = match &cell_btlr.blocks[1] {
        BlockBox::Paragraph(p) => p,
        other => panic!("expected second paragraph inside btLr cell, got {other:?}"),
    };
    assert_eq!(
        p0.lines[0].vertical_mode,
        VerticalLayoutMode::VerticalRotatedCcwLr
    );
    assert_eq!(
        p0.lines[0].runs[0].vertical_orientation,
        VerticalRunOrientation::RotatedCcw90
    );
    // In btLr, glyphs advance bottom-to-top (decreasing Y) and multiple paragraphs stack left-to-right.
    let g0 = &p0.lines[0].runs[0].glyphs;
    assert!(
        g0.last().unwrap().y_pt < g0.first().unwrap().y_pt,
        "btLr glyphs must step upward: {g0:?}"
    );
    assert!(
        p1.lines[0].rect.x0 > p0.lines[0].rect.x0,
        "btLr paragraphs must stack left-to-right: p0={:?} p1={:?}",
        p0.lines[0].rect,
        p1.lines[0].rect
    );

    // Hit-test inside rotated table cell targets cell paragraph cleanly.
    let cell_mid_x = cell_btlr.rect.center().x;
    let bot_c = hit_test(
        &layout,
        0,
        Point::new(cell_mid_x, cell_btlr.rect.y1 - 12.0),
        HitTestScope::Body,
    )
    .expect("bottom hit in btLr cell");
    let top_c = hit_test(
        &layout,
        0,
        Point::new(cell_mid_x, cell_btlr.rect.y0 + 12.0),
        HitTestScope::Body,
    )
    .expect("top hit in btLr cell");
    assert_ne!(bot_c.position, top_c.position);
}

#[test]
fn drawingml_bodypr_vert_renders_vertical_textbox_and_anchor_centering() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let make_shape = |id: u32, vert: &str, anchor: &str, text: &str| {
        format!(
            r#"<w:p><w:r><w:drawing><wp:inline>
                <wp:extent cx="1828800" cy="1828800"/>
                <wp:docPr id="{id}" name="vertbox_{id}"/>
                <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                    <wps:wsp>
                        <wps:cNvSpPr/>
                        <wps:spPr>
                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="1828800"/></a:xfrm>
                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                        </wps:spPr>
                        <wps:txbx><w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent></wps:txbx>
                        <wps:bodyPr vert="{vert}" anchor="{anchor}" lIns="91440" tIns="91440" rIns="91440" bIns="91440"/>
                    </wps:wsp>
                </a:graphicData></a:graphic>
            </wp:inline></w:drawing></w:r></w:p>"#
        )
    };
    let shapes = format!(
        "{}{}{}{}",
        make_shape(1, "eaVert", "t", "日本語Text"),
        make_shape(2, "vert", "ctr", "Clockwise Centered"),
        make_shape(3, "vert270", "b", "CounterClockwise"),
        make_shape(4, "wordArtVert", "t", "STACK")
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>{shapes}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body>
        </w:document>"#
    );

    let layout = layout_pkg(&doc, &styles);
    let paras = collect_page_paragraphs(&layout.pages[0]);
    fn extract_drawing(p: &ParagraphBox) -> &DrawingBox {
        match &p.lines[0].spacers[0].kind {
            rocx_layout::InlineSpacerKind::InlineDrawing(Some(d)) => d.as_ref(),
            other => panic!("expected inline drawing spacer, got {other:?}"),
        }
    }
    let extract_txbx_line = |p: &ParagraphBox| -> LineBox {
        let db = extract_drawing(p);
        match &db.textbox_blocks[0] {
            BlockBox::Paragraph(tp) => tp.lines[0].clone(),
            other => panic!("expected textbox paragraph, got {other:?}"),
        }
    };

    let l_eavert = extract_txbx_line(paras[0]);
    let l_vert = extract_txbx_line(paras[1]);
    let l_vert270 = extract_txbx_line(paras[2]);
    let l_wordart = extract_txbx_line(paras[3]);

    assert_eq!(l_eavert.vertical_mode, VerticalLayoutMode::VerticalUax50Rl);
    assert_eq!(l_vert.vertical_mode, VerticalLayoutMode::VerticalRotatedCwRl);
    assert_eq!(
        l_vert270.vertical_mode,
        VerticalLayoutMode::VerticalRotatedCcwLr
    );
    assert_eq!(l_wordart.vertical_mode, VerticalLayoutMode::StackedUprightLr);
    assert_eq!(
        l_vert.runs[0].vertical_orientation,
        VerticalRunOrientation::RotatedCw90
    );
    assert_eq!(
        l_vert270.runs[0].vertical_orientation,
        VerticalRunOrientation::RotatedCcw90
    );
    assert_eq!(
        l_wordart.runs[0].vertical_orientation,
        VerticalRunOrientation::UprightVertical
    );
    // Anchor="ctr" centers the vertical column near the horizontal midpoint of the 144pt shape.
    let shape_bounds_vert = extract_drawing(paras[1]).rect;
    assert!(
        (l_vert.rect.center().x - shape_bounds_vert.center().x).abs() < 15.0,
        "expected anchor=ctr vertical column near shape center x: line={:?} shape={shape_bounds_vert:?}",
        l_vert.rect
    );
}
