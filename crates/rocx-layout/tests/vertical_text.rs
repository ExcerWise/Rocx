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
    BlockBox, DocumentLayout, DrawingBox, FormattingMarkKind, HitTargetKind, HitTestScope,
    InlineSpacerKind, LayoutOptions, LineBox, PageLayout, ParagraphBox, PositionedRunKind,
    TableBox, caret_at, hit_test, layout_document_full, selection_rects,
};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

fn build_pkg_with_numbering(
    doc_xml: &str,
    styles_xml: &str,
    numbering_xml: Option<&str>,
) -> OoxmlPackage {
    let num_ct = if numbering_xml.is_some() {
        format!(
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        )
    } else {
        String::new()
    };
    let num_rel = if numbering_xml.is_some() {
        format!(r#"<Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#)
    } else {
        String::new()
    };
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>{num_ct}</Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>{num_rel}</Relationships>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let mut entries: Vec<(String, Vec<u8>)> = vec![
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
    if let Some(num) = numbering_xml {
        entries.push(("word/numbering.xml".to_owned(), num.as_bytes().to_vec()));
    }
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn build_pkg(doc_xml: &str, styles_xml: &str) -> OoxmlPackage {
    build_pkg_with_numbering(doc_xml, styles_xml, None)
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
    assert!(
        saw_rotated_cw,
        "expected RotatedCw90 Latin run in tbRl paragraph"
    );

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
    assert!(
        caret.is_vertical && caret.width_pt > 0.0 && (caret.height_pt - 1.0).abs() < 1e-6,
        "vertical caret must be a horizontal bar across the column: {caret:?}"
    );
    let sel = selection_rects(&layout, &top_hit.position, &bot_hit.position);
    assert!(
        !sel.is_empty(),
        "expected non-empty vertical selection rects"
    );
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
    assert_eq!(
        l_vert.vertical_mode,
        VerticalLayoutMode::VerticalRotatedCwRl
    );
    assert_eq!(
        l_vert270.vertical_mode,
        VerticalLayoutMode::VerticalRotatedCcwLr
    );
    assert_eq!(
        l_wordart.vertical_mode,
        VerticalLayoutMode::StackedUprightLr
    );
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

#[test]
fn paragraph_text_direction_override_and_mixed_flow_never_collide() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    // Horizontal lrTb section (wide 400pt x short 140pt printable height) containing:
    // P1: horizontal lrTb, P2: pPr tbRl vertical override wrapping at ~140pt height, P3: horizontal lrTb.
    let long_vert = "VerticalOverrideWrapTestToken ";
    let p2_text = long_vert.repeat(4);
    let doc_horz_sec = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>P1 Horizontal Header</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="tbRl"/></w:pPr><w:r><w:t>{p2_text}</w:t></w:r></w:p>
            <w:p><w:r><w:t>P3 Horizontal Footer</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="10800" w:h="4320"/><w:pgMar w:top="360" w:right="720" w:bottom="360" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let l1 = layout_pkg(&doc_horz_sec, &styles);
    let mut blocks_p0 = Vec::new();
    for page in l1.pages.iter() {
        for col in page.columns.iter() {
            for b in col.blocks.iter() {
                blocks_p0.push((page.page_index, b.clone()));
            }
        }
    }
    assert!(blocks_p0.len() >= 3);
    // Find P2 (vertical override) and verify it wrapped against vertical height budget (not 400pt width)
    // and never overlapped P1 or P3 on the same page.
    let (p2_page, p2_blk) = blocks_p0
        .iter()
        .find(|(_, b)| matches!(b, BlockBox::Paragraph(p) if p.vertical_mode == VerticalLayoutMode::VerticalUax50Rl))
        .expect("vertical pPr override paragraph");
    let p2_para = match p2_blk {
        BlockBox::Paragraph(p) => p,
        _ => unreachable!(),
    };
    assert!(
        p2_para.lines.len() >= 2,
        "expected vertical pPr override to wrap to height budget into >=2 columns, got {}",
        p2_para.lines.len()
    );
    for (idx, (pg, b)) in blocks_p0.iter().enumerate() {
        if let Some((next_pg, next_b)) = blocks_p0.get(idx + 1)
            && pg == next_pg
        {
            assert!(
                next_b.rect().y0 >= b.rect().y1 - 0.1,
                "mixed-flow blocks overlapped on page {pg}: prev={:?} next={:?}",
                b.rect(),
                next_b.rect()
            );
        }
    }
    let _ = p2_page;

    // Also tbRl vertical section with a table and horizontal lrTb paragraph override: blocks never collide.
    let doc_vert_sec = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>縦書き第1段落</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>CellB</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:pPr><w:textDirection w:val="lrTb"/></w:pPr><w:r><w:t>Horizontal after table inside tbRl</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="10000" w:h="10000"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/><w:textDirection w:val="tbRl"/></w:sectPr>
        </w:body></w:document>"#
    );
    let l2 = layout_pkg(&doc_vert_sec, &styles);
    let col0 = &l2.pages[0].columns[0].blocks;
    assert_eq!(col0.len(), 3);
    assert!(
        col0[1].rect().y0 >= col0[0].rect().y1 - 0.1,
        "table overlapped vertical para: vert={:?} tbl={:?}",
        col0[0].rect(),
        col0[1].rect()
    );
    assert!(
        col0[2].rect().y0 >= col0[1].rect().y1 - 0.1,
        "horizontal para overlapped table: tbl={:?} horz={:?}",
        col0[1].rect(),
        col0[2].rect()
    );
}

#[test]
fn vertical_caret_empty_btlr_and_spacer_hit_test() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
            <w:p><w:pPr><w:textDirection w:val="btLr"/></w:pPr></w:p>
            <w:p>
                <w:r><w:t>前</w:t></w:r>
                <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="9" name="sq"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                <w:r><w:t>後</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/><w:textDirection w:val="tbRl"/></w:sectPr>
        </w:body></w:document>"#
    );
    let layout = layout_pkg(&doc, &styles);
    assert_eq!(layout.pages.len(), 2);
    let paras = collect_page_paragraphs(&layout.pages[0]);
    let empty_btlr = paras[0];
    assert!(empty_btlr.lines.is_empty());
    assert_eq!(
        empty_btlr.vertical_mode,
        VerticalLayoutMode::VerticalRotatedCcwLr
    );

    let caret = caret_at(
        &layout,
        &rocx_layout::CaretPosition {
            part_id: empty_btlr.part_id.clone(),
            paragraph_id: empty_btlr.paragraph_id,
            utf16_offset: 0,
        },
    )
    .expect("empty btLr caret");
    assert!(caret.is_vertical);
    assert_eq!(caret.height_pt, 1.0);
    assert!(caret.width_pt >= 10.0);
    assert!(
        caret.y_pt > empty_btlr.content_rect.y0 + 20.0,
        "empty btLr caret must sit at bottom baseline, not y0: caret={caret:?} rect={:?}",
        empty_btlr.content_rect
    );

    // Check inline DrawingBox shifted cleanly inside orient_line_box_vertical AND hit_test hits it!
    let p_draw = collect_page_paragraphs(&layout.pages[1])[0];
    let line = &p_draw.lines[0];
    let sp = line
        .spacers
        .iter()
        .find(|s| matches!(s.kind, InlineSpacerKind::InlineDrawing(Some(_))))
        .expect("inline drawing spacer");
    let db = match &sp.kind {
        InlineSpacerKind::InlineDrawing(Some(d)) => d,
        _ => unreachable!(),
    };
    assert!(
        (db.rect.x0 - sp.x_pt).abs() < 1e-3 && (db.rect.y0 - sp.y_pt).abs() < 1e-3,
        "DrawingBox rect must match vertical rotated spacer origin: db={:?} sp=({}, {})",
        db.rect,
        sp.x_pt,
        sp.y_pt
    );
    let hit = hit_test(
        &layout,
        1,
        Point::new(sp.x_pt + 4.0, sp.y_pt + sp.width_pt * 0.5),
        HitTestScope::Body,
    )
    .expect("hit inline drawing spacer on vertical line");
    assert_eq!(hit.target_kind, HitTargetKind::InlineDrawing);
}

#[test]
fn vertical_table_nested_table_vmerge_valign_and_para_override() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="1440"/><w:gridCol w:w="2160"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:textDirection w:val="btLr"/></w:tcPr>
                        <w:p><w:r><w:t>AboveNested</w:t></w:r></w:p>
                        <w:tbl><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>N1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>N2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:vMerge w:val="restart"/><w:vAlign w:val="center"/><w:textDirection w:val="btLr"/><w:tcMar><w:top w:w="144" w:type="dxa"/></w:tcMar></w:tcPr>
                        <w:p><w:r><w:t>MergedVert</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:p><w:pPr><w:textDirection w:val="tbRl"/></w:pPr><w:r><w:t>CellHorzParaVertLongHeader</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>R2C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let layout = layout_pkg(&doc, &styles);
    let tables = collect_page_tables(&layout.pages[0]);
    let tbl = tables[0];

    // 1. Nested table inside btLr cell is materialized (not dropped) and laid out inside parent width.
    let cell_a = &tbl.rows[0].cells[0];
    let nested_tbl = cell_a
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::Table(t) => Some(t),
            _ => None,
        })
        .expect("nested table inside vertical cell must be preserved");
    assert!(nested_tbl.rect.width() <= cell_a.rect.width() + 0.5);
    assert!(nested_tbl.rect.y0 >= cell_a.blocks[0].rect().y1 - 0.1);

    // 2. Carried vMerge cell keeps btLr direction and does not double-shift vertical top margin.
    let cell_b_merged = &tbl.rows[0].cells[1];
    assert_eq!(cell_b_merged.text_direction, TextDirection::BtLr);
    let merged_p = match &cell_b_merged.blocks[0] {
        BlockBox::Paragraph(p) => p,
        _ => unreachable!(),
    };
    assert!(
        (merged_p.rect.y0 - (cell_b_merged.rect.y0 + 7.2)).abs() < 1.0,
        "vMerge btLr cell must anchor at top margin without vertical vAlign double-shift: p={:?} cell={:?}",
        merged_p.rect,
        cell_b_merged.rect
    );

    // 3. lrTb cell containing tbRl pPr override aligns measurement & vertical layout.
    let cell_c = &tbl.rows[0].cells[2];
    let cell_c_p = match &cell_c.blocks[0] {
        BlockBox::Paragraph(p) => p,
        _ => unreachable!(),
    };
    assert_eq!(
        cell_c_p.lines[0].vertical_mode,
        VerticalLayoutMode::VerticalUax50Rl
    );
    assert!(cell_c_p.rect.y1 <= cell_c.rect.y1 + 0.5);
}

#[test]
fn vertical_linked_textbox_chain_flows_columns_and_overflows() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let content = "日本語縦書連結ボックスのテキスト確認".repeat(4);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
            <w:p>
                <w:r><w:drawing><wp:inline>
                    <wp:extent cx="685800" cy="1828800"/>
                    <wp:docPr id="51" name="linked_head"/>
                    <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                        <wps:wsp>
                            <wps:cNvSpPr/>
                            <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="685800" cy="1828800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                            <wps:txbx id="42"><w:txbxContent><w:p><w:r><w:t>{content}</w:t></w:r></w:p></w:txbxContent></wps:txbx>
                            <wps:bodyPr vert="eaVert" anchor="ctr" lIns="91440" tIns="91440" rIns="91440" bIns="91440"/>
                        </wps:wsp>
                    </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r>
                <w:r><w:drawing><wp:inline>
                    <wp:extent cx="1828800" cy="1828800"/>
                    <wp:docPr id="52" name="linked_tail"/>
                    <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                        <wps:wsp>
                            <wps:cNvSpPr/>
                            <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="1828800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                            <wps:linkedTxbx id="42" seq="1"/>
                            <wps:bodyPr vert="eaVert" anchor="ctr" lIns="91440" tIns="91440" rIns="91440" bIns="91440"/>
                        </wps:wsp>
                    </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let layout = layout_pkg(&doc, &styles);
    let para = collect_page_paragraphs(&layout.pages[0])[0];
    let drawings: Vec<&DrawingBox> = para.lines[0]
        .spacers
        .iter()
        .filter_map(|s| match &s.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some(d.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(drawings.len(), 2);
    assert!(!drawings[0].textbox_blocks.is_empty());
    assert!(
        !drawings[1].textbox_blocks.is_empty(),
        "follower vertical linkedTxbx must receive overflow columns"
    );
    let p_tail = match &drawings[1].textbox_blocks[0] {
        BlockBox::Paragraph(p) => p,
        _ => unreachable!(),
    };
    assert_eq!(p_tail.vertical_mode, VerticalLayoutMode::VerticalUax50Rl);
    assert_eq!(
        p_tail.lines[0].vertical_orientation_mode_check(),
        VerticalLayoutMode::VerticalUax50Rl
    );
}

trait VerticalModeLineExt {
    fn vertical_orientation_mode_check(&self) -> VerticalLayoutMode;
}

impl VerticalModeLineExt for LineBox {
    fn vertical_orientation_mode_check(&self) -> VerticalLayoutMode {
        self.vertical_mode
    }
}

#[test]
fn vertical_list_markers_and_formatting_marks_transform_cleanly() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="japaneseCounting"/>
                    <w:lvlText w:val="一"/>
                    <w:lvlJc w:val="left"/>
                    <w:suff w:val="space"/>
                </w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
        </w:numbering>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                <w:r><w:t>項目 本文</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/><w:textDirection w:val="tbRl"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_numbering(&doc, &styles, Some(&numbering));
    let measurer = bundled_measurer();
    let mut proof = ProofEngine::default();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout");
    let para = collect_page_paragraphs(&layout.pages[0])[0];
    let line = &para.lines[0];

    let marker_run = line
        .runs
        .iter()
        .find(|r| r.kind == PositionedRunKind::ListMarker)
        .expect("list marker run");
    assert_eq!(
        marker_run.vertical_orientation,
        VerticalRunOrientation::UprightVertical,
        "CJK list marker inside tbRl must orient upright vertically"
    );
    assert!(
        line.formatting_marks.iter().any(|fm| matches!(
            fm.kind,
            FormattingMarkKind::Space | FormattingMarkKind::ParagraphMark
        )),
        "expected space/paragraph formatting marks"
    );
    for fm in line.formatting_marks.iter() {
        assert!(
            fm.x_pt >= line.rect.x0 - 1.0 && fm.x_pt <= line.rect.x1 + 1.0,
            "formatting mark x_pt must transform into vertical line X range: fm={fm:?} line={:?}",
            line.rect
        );
        assert!(
            fm.baseline_y_pt >= line.rect.y0 - 2.0 && fm.baseline_y_pt <= line.rect.y1 + 2.0,
            "formatting mark baseline_y_pt must sit along vertical column Y range: fm={fm:?} line={:?}",
            line.rect
        );
    }
}

#[test]
fn mixed_flow_btlr_after_horizontal_and_tbrl_stays_within_col_bottom() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let long_btlr = "Vertical bottom-to-top wrapping words ".repeat(10);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Horizontal header line</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="btLr"/></w:pPr><w:r><w:t>Short btLr</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="btLr"/></w:pPr><w:r><w:t>{long_btlr}</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="tbRl"/></w:pPr><w:r><w:t>TopToBottomRight</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="btLr"/></w:pPr><w:r><w:t>FollowTbRl</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_numbering(&doc, &styles, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    assert!(!layout.pages.is_empty());
    for page in layout.pages.iter() {
        let col_top = page.content_rect.y0;
        let col_bottom = page.content_rect.y1;
        for blk in page.columns[0].blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                assert!(
                    p.content_rect.y0 >= col_top - 0.5 && p.content_rect.y1 <= col_bottom + 0.5,
                    "mixed-flow paragraph exceeded page content_rect [{col_top}, {col_bottom}]: p.rect={:?}",
                    p.content_rect
                );
                for line in p.lines.iter() {
                    assert!(
                        line.rect.y0 >= col_top - 0.5 && line.rect.y1 <= col_bottom + 0.5,
                        "mixed-flow line exceeded page bounds [{col_top}, {col_bottom}]: line={:?}",
                        line.rect
                    );
                }
            }
        }
    }

    let p0_paras = collect_page_paragraphs(&layout.pages[0]);
    assert!(
        p0_paras.len() >= 3,
        "expected horizontal + short btLr + rebroken btLr on page 0, got {}",
        p0_paras.len()
    );
    let horz = p0_paras[0];
    let short_btlr = p0_paras[1];
    let long_btlr_p = p0_paras[2];
    assert!(
        short_btlr.content_rect.y0 >= horz.content_rect.y1 - 0.5,
        "short btLr must start below horizontal paragraph: horz={:?} short_btlr={:?}",
        horz.content_rect,
        short_btlr.content_rect
    );
    assert!(
        long_btlr_p.lines.len() >= 2,
        "long btLr following horizontal paragraph must rebreak into remaining band height instead of overflowing: lines={}",
        long_btlr_p.lines.len()
    );
}

#[test]
fn horizontal_table_cell_vertical_para_override_and_split_vmerge_vertical_slicing() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let cell_vert_text = "CellWrapBudgetCheck ".repeat(8);
    // Page 400x260pt (content_rect height = 188pt).
    // Table 1 (lrTb) has width 260pt (`inner_w ~ 248pt`) and exact row height 72pt (`1440` twips):
    // a vertical `tbRl` paragraph override inside `lrTb` cell MUST wrap to ~64pt height (multiple lines <= 72pt),
    // NOT wrap at horizontal `inner_w = 248pt` into 1 tall line!
    // Table 2 spans a page break with `<w:vMerge>` vertical `tbRl` cell containing 4 vertical columns (~55pt tall)
    // alongside trailing paragraphs across Row 0 (~80pt on Page 0) and Row 1 (~120pt on Page 1).
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:tbl>
                <w:tblPr><w:tblW w:w="5200" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="5200"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="1440" w:hRule="exact"/></w:trPr>
                    <w:tc>
                        <w:p><w:pPr><w:textDirection w:val="tbRl"/></w:pPr><w:r><w:t>{cell_vert_text}</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
            <w:tbl>
                <w:tblPr><w:tblW w:w="5200" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="2600"/><w:gridCol w:w="2600"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="1600" w:hRule="atLeast"/></w:trPr>
                    <w:tc>
                        <w:tcPr><w:vMerge w:val="restart"/><w:textDirection w:val="tbRl"/></w:tcPr>
                        <w:p><w:r><w:t>ColOneText</w:t><w:br/><w:t>ColTwoText</w:t><w:br/><w:t>ColThree</w:t><w:br/><w:t>ColFour</w:t></w:r></w:p>
                        <w:p><w:pPr><w:textDirection w:val="lrTb"/><w:spacing w:before="600"/></w:pPr><w:r><w:t>AfterVertLine1</w:t></w:r></w:p>
                        <w:p><w:pPr><w:textDirection w:val="lrTb"/></w:pPr><w:r><w:t>AfterVertLine2</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>Row0Right</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="2400" w:hRule="atLeast"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>Row1RightSplitToNextPage</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr><w:pgSz w:w="8000" w:h="5200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_numbering(&doc, &styles, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let BlockBox::Table(t1) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected Table 1 on page 0");
    };
    let BlockBox::Paragraph(override_p) = &t1.rows[0].cells[0].blocks[0] else {
        panic!("expected vertical override paragraph inside Table 1 horizontal cell");
    };
    assert!(
        override_p.lines.len() >= 2,
        "vertical paragraph inside horizontal 72pt exact-height cell must wrap against vertical height (~64pt), not horizontal inner_w (~248pt): lines={}",
        override_p.lines.len()
    );
    for line in override_p.lines.iter() {
        assert!(
            line.rect.height() <= 72.5,
            "wrapped vertical line in 72pt exact row must stay <= 72pt, got {:?}",
            line.rect
        );
    }

    // Table 2 must split across pages and keep ALL vertical band lines from Row 0 together cleanly
    // instead of slicing vertical lines one-per-row by summing `line.rect.height()`.
    assert!(
        layout.pages.len() >= 2,
        "expected Table 2 vMerge row split across >=2 pages, got {}",
        layout.pages.len()
    );
    let p0_tbl2 = layout.pages[0].columns[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            BlockBox::Table(t) => Some(t.as_ref()),
            _ => None,
        })
        .nth(1)
        .expect("Table 2 fragment on page 0");
    let vmerge_p0_cell = &p0_tbl2.rows[0].cells[0];
    let first_vert_p = vmerge_p0_cell
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.as_ref()),
            _ => None,
        })
        .expect("vertical band in vMerge page 0 cell");
    assert!(
        first_vert_p.lines.len() >= 2,
        "vertical band in split vMerge cell must keep all columns of the band together instead of splitting 1 line per page: lines={}",
        first_vert_p.lines.len()
    );
    // Verify total blocks across Page 0 + Page 1 vMerge continuation preserve all 3 cell paragraphs.
    let p1_tbl2 = layout.pages[1].columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::Table(t) => Some(t.as_ref()),
            _ => None,
        })
        .expect("Table 2 continuation fragment on page 1");
    let total_vmerge_blocks: usize =
        vmerge_p0_cell.blocks.len() + p1_tbl2.rows[0].cells[0].blocks.len();
    assert_eq!(
        total_vmerge_blocks, 3,
        "expected all 3 paragraphs (1 vertical band + 2 horizontal) across split vMerge cell fragments"
    );
}

#[test]
fn mixed_flow_aligned_and_indented_btlr_and_tbrl_subbands_stay_bounded() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let horz_filler: String = (0..18)
        .map(|i| format!(r#"<w:p><w:r><w:t>HorzTopLine {i}</w:t></w:r></w:p>"#))
        .collect();
    // Page 7200 x 14400 twips (360 x 720 pt, margins 36 pt => col_top=36, col_bottom=684, content_h=648).
    // 18 horizontal lines take ~300-400pt so the sub-band starts well below col_top.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {horz_filler}
            <w:p><w:pPr><w:textDirection w:val="btLr"/><w:jc w:val="right"/></w:pPr><w:r><w:t>BtRight</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="btLr"/><w:jc w:val="center"/></w:pPr><w:r><w:t>BtCtr</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="btLr"/><w:ind w:left="1440"/></w:pPr><w:r><w:t>BtInd</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="tbRl"/><w:jc w:val="right"/></w:pPr><w:r><w:t>TbRight</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="tbRl"/><w:jc w:val="center"/></w:pPr><w:r><w:t>TbCtr</w:t></w:r></w:p>
            <w:p><w:pPr><w:textDirection w:val="tbRl"/><w:ind w:left="9000"/></w:pPr><w:r><w:t>TooWideIndent</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="7200" w:h="14400"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_numbering(&doc, &styles, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    assert!(
        layout.pages.len() >= 2,
        "oversized vertical indent in sub-band must overflow cleanly to next page"
    );
    for page in layout.pages.iter() {
        let col_top = page.content_rect.y0;
        let col_bottom = page.content_rect.y1;
        for blk in page.columns[0].blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                assert!(
                    p.content_rect.y0 >= col_top - 0.5 && p.content_rect.y1 <= col_bottom + 0.5,
                    "paragraph exceeded page bounds [{col_top}, {col_bottom}]: rect={:?}",
                    p.content_rect
                );
                for line in p.lines.iter() {
                    assert!(
                        line.rect.y0 >= col_top - 0.5 && line.rect.y1 <= col_bottom + 0.5,
                        "line exceeded page bounds [{col_top}, {col_bottom}]: line={:?}",
                        line.rect
                    );
                }
            }
        }
    }

    let p0_paras = collect_page_paragraphs(&layout.pages[0]);
    let horz_bottom = p0_paras[17].content_rect.y1;
    let col_bottom = layout.pages[0].content_rect.y1;
    assert!(
        p0_paras.len() >= 22,
        "expected horz + aligned btLr + tbRl paras on page 0, got {}",
        p0_paras.len()
    );

    let bt_right = p0_paras[18];
    let bt_center = p0_paras[19];
    let bt_ind = p0_paras[20];
    let tb_right = p0_paras[21];
    let tb_center = p0_paras[22];

    for p in [bt_right, bt_center, bt_ind] {
        assert!(
            p.content_rect.y0 >= horz_bottom - 0.5 && p.content_rect.y1 <= col_bottom + 0.5,
            "btLr sub-band para must stay in [{horz_bottom}, {col_bottom}], not overlap top: {:?}",
            p.content_rect
        );
    }
    assert!(
        (bt_right.content_rect.y0 - horz_bottom).abs() < 8.0,
        "right-aligned btLr sub-band should anchor near sub-band top {horz_bottom}, got {:?}",
        bt_right.content_rect
    );
    let expected_mid = 0.5 * (horz_bottom + col_bottom);
    let bt_mid = 0.5 * (bt_center.content_rect.y0 + bt_center.content_rect.y1);
    assert!(
        (bt_mid - expected_mid).abs() < 12.0,
        "center-aligned btLr sub-band should center around {expected_mid}, got {bt_mid} ({:?})",
        bt_center.content_rect
    );

    let bt_subband_bottom = bt_right
        .content_rect
        .y1
        .max(bt_center.content_rect.y1)
        .max(bt_ind.content_rect.y1);
    for p in [tb_right, tb_center] {
        assert!(
            p.content_rect.y0 >= bt_subband_bottom - 0.5 && p.content_rect.y1 <= col_bottom + 0.5,
            "tbRl sub-band after btLr must stay in [{bt_subband_bottom}, {col_bottom}]: {:?}",
            p.content_rect
        );
    }
    assert!(
        (tb_right.content_rect.y1 - col_bottom).abs() < 8.0,
        "right-aligned tbRl sub-band should reach near col_bottom {col_bottom}, got {:?}",
        tb_right.content_rect
    );
}
