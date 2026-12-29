//! Task 7 TDD integration tests for `rocx-layout`:
//! multi-section orientation/margins/mirrorMargins/gutter/even-odd parity/nextColumn,
//! continuous multi-column balancing (`NoColumnBalance` aware) & column separators,
//! dynamic headers/footers (`first`/`even`/`default`, slot inheritance, `PAGE`/`NUMPAGES`/`SECTIONPAGES`/`STYLEREF`,
//! signed & expanded top/bottom margins), VML text & picture watermarks, page borders + vAlign,
//! and footnotes/endnotes (`footnotePr`/`endnotePr`, derived marks, custom marks, separators,
//! bottom negotiation, overflow/continuation pages, `beneathText`, `sectEnd`/`docEnd`, `w:noEndnote`).

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::{DocumentViewMode, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    AnchorPlacement, BlockBox, BorderEdgeKind, CaretPosition, DocumentLayout, HeaderFooterRole,
    HitTestScope, IncrementalLayoutCache, InlineSpacerKind, LayoutOptions, PageLayout,
    ParagraphBox, RgbColor, caret_at, hit_test, layout_document_full, layout_document_incremental,
};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, VML_NS, WML_NS, write_zip_deterministic,
};

struct ExtraPart<'a> {
    part_path: &'a str,
    rel_id: Option<&'a str>,
    rel_type: Option<&'a str>,
    target: Option<&'a str>,
    content_type: &'a str,
    bytes: Vec<u8>,
}

fn build_pkg_with_extras(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    extras: &[ExtraPart<'_>],
) -> OoxmlPackage {
    let mut ct_overrides = String::new();
    let mut doc_rels = format!(
        r#"<Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for extra in extras {
        if extra.part_path.ends_with(".xml") {
            ct_overrides.push_str(&format!(
                r#"<Override PartName="/{}" ContentType="{}"/>"#,
                extra.part_path, extra.content_type
            ));
        }
        if let (Some(rid), Some(rtype), Some(target)) = (extra.rel_id, extra.rel_type, extra.target)
        {
            doc_rels.push_str(&format!(
                r#"<Relationship Id="{rid}" Type="{rtype}" Target="{target}"/>"#
            ));
        }
        entries.push((extra.part_path.to_owned(), extra.bytes.clone()));
    }

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>{ct_overrides}</Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{doc_rels}</Relationships>"#
    );
    entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    entries.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels_xml.into_bytes(),
    ));
    entries.push(("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()));
    entries.push(("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()));
    entries.push((
        "word/settings.xml".to_owned(),
        settings_xml.as_bytes().to_vec(),
    ));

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
                <w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
            </w:style>
        </w:styles>"#
    )
}

fn default_settings(extra_children: &str) -> String {
    format!(r#"<w:settings xmlns:w="{WML_NS}">{extra_children}</w:settings>"#)
}

fn layout_pkg(pkg: &OoxmlPackage) -> DocumentLayout {
    let measurer = bundled_measurer();
    layout_document_full(pkg, &measurer, None, &LayoutOptions::default()).expect("layout")
}

fn para_glyph_ids(p: &ParagraphBox) -> Vec<u32> {
    let mut ids = Vec::new();
    for line in p.lines.iter() {
        for run in line.runs.iter() {
            for g in run.glyphs.iter() {
                ids.push(g.glyph_id);
            }
        }
    }
    ids
}

fn blocks_glyph_ids(blocks: &[BlockBox]) -> Vec<u32> {
    let mut ids = Vec::new();
    for blk in blocks {
        if let BlockBox::Paragraph(p) = blk {
            ids.extend(para_glyph_ids(p));
        }
    }
    ids
}

fn expected_glyphs_for(text: &str) -> Vec<u32> {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p></w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &[]);
    let layout = layout_pkg(&pkg);
    blocks_glyph_ids(&layout.pages[0].columns[0].blocks)
}

fn glyph_subseq_present(haystack: &[u32], needle: &[u32]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn blocks_contain_text(blocks: &[BlockBox], text: &str) -> bool {
    let hay = blocks_glyph_ids(blocks);
    let needle = expected_glyphs_for(text);
    glyph_subseq_present(&hay, &needle)
}

fn para_contains_text(p: &ParagraphBox, text: &str) -> bool {
    let hay = para_glyph_ids(p);
    let needle = expected_glyphs_for(text);
    glyph_subseq_present(&hay, &needle)
}

fn page_body_contains_text(doc: &DocumentLayout, page_idx: usize, text: &str) -> bool {
    let needle = expected_glyphs_for(text);
    doc.pages[page_idx]
        .columns
        .iter()
        .any(|col| glyph_subseq_present(&blocks_glyph_ids(&col.blocks), &needle))
}

fn simple_para(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn styled_para(style: &str, text: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
    )
}

fn wrap_hdr(inner: &str) -> String {
    format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:v="{VML_NS}">{inner}</w:hdr>"#
    )
}

fn wrap_ftr(inner: &str) -> String {
    format!(
        r#"<w:ftr xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{inner}</w:ftr>"#
    )
}

fn assert_page_geo(
    page: &rocx_layout::PageLayout,
    disp_num: u32,
    blank: bool,
    sec_idx: usize,
    dims: (f64, f64),
    lr_margins: (f64, f64),
) {
    assert_eq!(page.is_blank_filler, blank);
    assert_eq!(page.display_page_number, disp_num);
    assert_eq!(page.section_index, sec_idx);
    assert!((page.width_pt - dims.0).abs() < 0.1);
    assert!((page.height_pt - dims.1).abs() < 0.1);
    assert!((page.content_rect.x0 - lr_margins.0).abs() < 0.1);
    assert!(((page.width_pt - page.content_rect.x1) - lr_margins.1).abs() < 0.1);
}

#[test]
fn section_breaks_switch_orientation_margins_and_even_odd_parity() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1080" w:bottom="1440" w:left="1440" w:gutter="720"/>
            </w:sectPr></w:pPr><w:r><w:t>Section zero portrait odd start</w:t></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:type w:val="oddPage"/>
                <w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>
                <w:pgMar w:top="1440" w:right="1080" w:bottom="1440" w:left="1440" w:gutter="720"/>
            </w:sectPr></w:pPr><w:r><w:t>Section one landscape odd start</w:t></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:type w:val="evenPage"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1080" w:bottom="1440" w:left="1440" w:gutter="720"/>
            </w:sectPr></w:pPr><w:r><w:t>Section two portrait even direct</w:t></w:r></w:p>
            <w:p><w:r><w:t>Section three even after even inserts filler</w:t></w:r></w:p>
            <w:sectPr>
                <w:type w:val="evenPage"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1080" w:bottom="1440" w:left="1440" w:gutter="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = default_settings("<w:mirrorMargins/>");
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &settings, &[]);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 6);
    assert_page_geo(&layout.pages[0], 1, false, 0, (612.0, 792.0), (108.0, 54.0));
    // Word gives blank even/odd parity filler pages the incoming section's page dimensions.
    assert_page_geo(&layout.pages[1], 2, true, 0, (792.0, 612.0), (54.0, 108.0));
    assert_page_geo(&layout.pages[2], 3, false, 1, (792.0, 612.0), (108.0, 54.0));
    assert_eq!(layout.pages[2].section_page_index, 0);
    assert_page_geo(&layout.pages[3], 4, false, 2, (612.0, 792.0), (54.0, 108.0));
    assert_page_geo(&layout.pages[4], 5, true, 2, (612.0, 792.0), (108.0, 54.0));
    assert_page_geo(&layout.pages[5], 6, false, 3, (612.0, 792.0), (54.0, 108.0));
}

#[test]
fn continuous_section_balances_multi_column_flow() {
    let mut items = String::new();
    for i in 1..=9 {
        items.push_str(&simple_para(&format!("Col item {i}")));
    }
    let build_doc = || {
        format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr></w:pPr><w:r><w:t>Intro single column banner</w:t></w:r></w:p>
                {items}
                <w:p><w:pPr><w:sectPr>
                    <w:type w:val="continuous"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                    <w:cols w:num="3" w:space="720" w:sep="1"/>
                </w:sectPr></w:pPr><w:r><w:t>Col item 10</w:t></w:r></w:p>
                <w:p><w:r><w:t>Trailing balanced footer</w:t></w:r></w:p>
                <w:sectPr>
                    <w:type w:val="continuous"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body></w:document>"#
        )
    };

    let col_item_prefix = expected_glyphs_for("Col item");

    // Word 2013+ (default): columns MUST balance across the 3 columns.
    let pkg_bal =
        build_pkg_with_extras(&build_doc(), &default_styles(), &default_settings(""), &[]);
    let layout_bal = layout_pkg(&pkg_bal);
    assert_eq!(layout_bal.pages.len(), 1);
    let page = &layout_bal.pages[0];

    let three_col_band: Vec<_> = page
        .columns
        .iter()
        .filter(|c| glyph_subseq_present(&blocks_glyph_ids(&c.blocks), &col_item_prefix))
        .collect();
    assert_eq!(
        three_col_band.len(),
        3,
        "all 3 balanced columns must be populated"
    );

    let heights: Vec<f64> = three_col_band
        .iter()
        .map(|col| {
            let max_b = col
                .blocks
                .iter()
                .map(|b| b.rect().y1)
                .fold(col.rect.y0, f64::max);
            max_b - col.rect.y0
        })
        .collect();
    let max_h = heights.iter().copied().fold(0.0_f64, f64::max);
    let min_h = heights.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        max_h - min_h <= 20.0,
        "balanced 3-col heights should stay within one line height: {heights:?}"
    );
    assert_eq!(
        page.column_separators
            .iter()
            .filter(|s| s.edge == BorderEdgeKind::ColumnSeparator)
            .count(),
        2,
        "3 columns with w:sep=1 must emit 2 vertical separator rules"
    );

    // CompatibilityRule::NoColumnBalance (legacy compatibilityMode=12 + w:noColumnBalance): must NOT balance early.
    let legacy_settings = default_settings(
        r#"<w:compat>
            <w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word/2013/wordml" w:val="12"/>
            <w:noColumnBalance/>
        </w:compat>"#,
    );
    let pkg_nobal = build_pkg_with_extras(&build_doc(), &default_styles(), &legacy_settings, &[]);
    let layout_nobal = layout_pkg(&pkg_nobal);
    let p_nb = &layout_nobal.pages[0];
    let populated_cols_nb = p_nb
        .columns
        .iter()
        .filter(|c| glyph_subseq_present(&blocks_glyph_ids(&c.blocks), &col_item_prefix))
        .count();
    assert_eq!(
        populated_cols_nb, 1,
        "with NoColumnBalance compat all 10 short items stack in col 0 without balancing"
    );
}

#[test]
fn headers_and_footers_resolve_first_even_default_and_push_margins() {
    let first_hdr = wrap_hdr(&format!(
        "{}{}{}{}{}",
        simple_para("First Header Line 1"),
        simple_para("First Header Line 2"),
        simple_para("First Header Line 3"),
        simple_para("First Header Line 4"),
        simple_para("First Header Line 5"),
    ));
    let even_hdr = wrap_hdr(&simple_para("Even Header Text"));
    let default_hdr = wrap_hdr(&simple_para("Odd Default Header Text"));
    let first_ftr = wrap_ftr(&simple_para("First Footer Text"));
    let default_ftr = wrap_ftr(&simple_para("Default Odd Footer Text"));

    let extras = [
        ExtraPart {
            part_path: "word/header1.xml",
            rel_id: Some("rIdHFirst"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: first_hdr.into_bytes(),
        },
        ExtraPart {
            part_path: "word/header2.xml",
            rel_id: Some("rIdHEven"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header2.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: even_hdr.into_bytes(),
        },
        ExtraPart {
            part_path: "word/header3.xml",
            rel_id: Some("rIdHDef"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header3.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: default_hdr.into_bytes(),
        },
        ExtraPart {
            part_path: "word/footer1.xml",
            rel_id: Some("rIdFFirst"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer1.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: first_ftr.into_bytes(),
        },
        ExtraPart {
            part_path: "word/footer2.xml",
            rel_id: Some("rIdFDef"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer2.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: default_ftr.into_bytes(),
        },
    ];

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:r><w:t>Sec 0 Page 1</w:t><w:br w:type="page"/></w:r></w:p>
            <w:p><w:r><w:t>Sec 0 Page 2</w:t><w:br w:type="page"/></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:headerReference w:type="first" r:id="rIdHFirst"/>
                <w:headerReference w:type="even" r:id="rIdHEven"/>
                <w:headerReference w:type="default" r:id="rIdHDef"/>
                <w:footerReference w:type="first" r:id="rIdFFirst"/>
                <w:footerReference w:type="default" r:id="rIdFDef"/>
                <w:titlePg/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec 0 Page 3</w:t></w:r></w:p>
            <w:p><w:r><w:t>Sec 1 Inherited HF Page 4</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );

    let settings = default_settings("<w:evenAndOddHeaders/>");
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &settings, &extras);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 4);

    // Page 0 (Sec 0 first page): HeaderFirst + FooterFirst, and 5-line header pushes content_rect.y0 past nominal 36pt
    let p0 = &layout.pages[0];
    assert_eq!(p0.headers.len(), 1);
    assert_eq!(p0.headers[0].role, HeaderFooterRole::HeaderFirst);
    assert!(blocks_contain_text(
        &p0.headers[0].blocks,
        "First Header Line 5"
    ));
    assert!(
        p0.content_rect.y0 > 80.0,
        "tall 5-line first header must push body top margin below nominal 36pt, got {}",
        p0.content_rect.y0
    );
    assert_eq!(p0.footers.len(), 1);
    assert_eq!(p0.footers[0].role, HeaderFooterRole::FooterFirst);
    assert!(blocks_contain_text(
        &p0.footers[0].blocks,
        "First Footer Text"
    ));

    // Page 1 (Sec 0 page 2, even): HeaderEven, and MISSING footerEven renders BLANK (never falls back to default!)
    let p1 = &layout.pages[1];
    assert_eq!(p1.headers.len(), 1);
    assert_eq!(p1.headers[0].role, HeaderFooterRole::HeaderEven);
    assert!(blocks_contain_text(
        &p1.headers[0].blocks,
        "Even Header Text"
    ));
    assert!(
        p1.footers.is_empty(),
        "absent even footer must stay blank when evenAndOddHeaders is active"
    );

    // Page 2 (Sec 0 page 3, odd): HeaderDefault + FooterDefault
    let p2 = &layout.pages[2];
    assert_eq!(p2.headers.len(), 1);
    assert_eq!(p2.headers[0].role, HeaderFooterRole::HeaderDefault);
    assert_eq!(p2.footers.len(), 1);
    assert_eq!(p2.footers[0].role, HeaderFooterRole::FooterDefault);

    // Page 3 (Sec 1 page 4, even): inherits Sec 0's even/default HF (without titlePg)
    let p3 = &layout.pages[3];
    assert_eq!(p3.section_index, 1);
    assert_eq!(p3.headers.len(), 1);
    assert_eq!(p3.headers[0].role, HeaderFooterRole::HeaderEven);
    assert!(p3.footers.is_empty());
}

#[test]
fn header_watermark_vml_shape_extracts_rotated_backdrop() {
    let tiny_png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let text_wm_shape = r##"<w:p><w:r><w:pict>
            <v:shapetype id="_x0000_t136" coordsize="21600,21600" path="m@7,l@8,m@5,21600l@6,21600e"/>
            <v:shape id="PowerPlusWaterMarkObject1" type="#_x0000_t136"
                style="position:absolute;margin-left:0;margin-top:0;width:468pt;height:117pt;rotation:315;z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
                fillcolor="#C0C0C0" stroked="f">
                <v:fill opacity=".5"/>
                <v:textpath style="font-family:&quot;Calibri&quot;;font-size:1pt" string="CONFIDENTIAL"/>
            </v:shape>
        </w:pict></w:r></w:p>"##;
    let text_wm_hdr = wrap_hdr(&format!("{text_wm_shape}{}", simple_para("Small Header")));
    let pic_wm_hdr = wrap_hdr(
        r#"<w:p><w:r><w:pict>
            <v:shape id="WordPictureWatermark1"
                style="position:absolute;margin-left:0;margin-top:0;width:200pt;height:100pt;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin">
                <v:imagedata r:id="rIdImgWm" o:title="Logo" xmlns:o="urn:schemas-microsoft-com:office:office"/>
            </v:shape>
        </w:pict></w:r></w:p>"#,
    );
    let hdr2_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdImgWm" Type="{REL_TYPE_IMAGE}" Target="media/wm.png"/></Relationships>"#
    );

    let extras = [
        ExtraPart {
            part_path: "word/header1.xml",
            rel_id: Some("rIdHTxt"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: text_wm_hdr.into_bytes(),
        },
        ExtraPart {
            part_path: "word/header2.xml",
            rel_id: Some("rIdHPic"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header2.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: pic_wm_hdr.into_bytes(),
        },
        ExtraPart {
            part_path: "word/_rels/header2.xml.rels",
            rel_id: None,
            rel_type: None,
            target: None,
            content_type: CONTENT_TYPE_RELS,
            bytes: hdr2_rels.into_bytes(),
        },
        ExtraPart {
            part_path: "word/media/wm.png",
            rel_id: None,
            rel_type: None,
            target: None,
            content_type: "image/png",
            bytes: tiny_png,
        },
    ];

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:pPr><w:sectPr>
                <w:headerReference w:type="default" r:id="rIdHTxt"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr></w:pPr><w:r><w:t>Body with text watermark</w:t></w:r></w:p>
            <w:p><w:r><w:t>Body with picture watermark</w:t></w:r></w:p>
            <w:sectPr>
                <w:headerReference w:type="default" r:id="rIdHPic"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );

    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 2);
    let p0 = &layout.pages[0];
    assert!(
        (p0.content_rect.y0 - 72.0).abs() < 0.5,
        "watermark VML shape must not inflate header height past 72pt margin, got {}",
        p0.content_rect.y0
    );
    assert_eq!(p0.watermarks.len(), 1);
    let wm = &p0.watermarks[0];
    assert_eq!(wm.text.as_ref(), "CONFIDENTIAL");
    assert_eq!(wm.font_family.as_ref(), "Calibri");
    assert!((wm.rotation_deg - 315.0).abs() < 0.01);
    assert_eq!(wm.color, RgbColor::new(0xC0, 0xC0, 0xC0));
    assert!((wm.opacity - 0.5).abs() < 0.01);
    assert!(
        wm.font_size_pt > 12.0,
        "fit-shape 1pt sentinel must auto-scale"
    );
    assert!((wm.rect.width() - 468.0).abs() < 0.5);
    assert!((wm.rect.height() - 117.0).abs() < 0.5);

    // Picture watermark page must not inflate top margin either, and yields behind-doc AnchorPlacement
    let p1 = &layout.pages[1];
    assert!((p1.content_rect.y0 - 72.0).abs() < 0.5);
    assert!(
        p1.floating_anchors
            .iter()
            .any(|a| a.behind_doc && (a.rect.width() - 200.0).abs() < 0.5),
        "picture watermark must emit behind_doc AnchorPlacement"
    );
}

#[test]
fn footnotes_reserve_bottom_space_emit_separators_and_continue_on_overflow() {
    let mut fn20_paras = String::new();
    for idx in 1..=35 {
        let ref_mark = if idx == 1 { "<w:footnoteRef/> " } else { "" };
        fn20_paras.push_str(&format!(
            r#"<w:p><w:r>{ref_mark}<w:t>Overflow footnote line {idx} carrying extended commentary text across page boundary.</w:t></w:r></w:p>"#
        ));
    }
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="10"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> First note brief body.</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="20">{fn20_paras}</w:footnote>
        </w:footnotes>"#
    );
    let mut body_paras = String::new();
    for i in 1..=20 {
        body_paras.push_str(&simple_para(&format!(
            "Body line {i} preceding note citations."
        )));
    }
    body_paras.push_str(
        r#"<w:p><w:r><w:t>First cite</w:t><w:footnoteReference w:id="10"/><w:t xml:space="preserve"> and heavy cite</w:t><w:footnoteReference w:id="20"/><w:t>.</w:t></w:r></w:p>"#,
    );

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {body_paras}
            <w:sectPr>
                <w:footnotePr><w:numFmt w:val="decimal"/><w:numStart w:val="1"/><w:numRestart w:val="continuous"/></w:footnotePr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let extras = [ExtraPart {
        part_path: "word/footnotes.xml",
        rel_id: Some("rIdFn"),
        rel_type: Some(REL_TYPE_FOOTNOTES),
        target: Some("footnotes.xml"),
        content_type: CONTENT_TYPE_FOOTNOTES,
        bytes: footnotes_xml.into_bytes(),
    }];
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let layout = layout_pkg(&pkg);

    assert!(
        layout.pages.len() >= 2,
        "35-line overflowing footnote must spill onto a continuation page, got {} page(s)",
        layout.pages.len()
    );

    let p0 = &layout.pages[0];
    let g1 = expected_glyphs_for("1");
    let g2 = expected_glyphs_for("2");
    let mut found_1 = false;
    let mut found_2 = false;
    for col in p0.columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                for line in p.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let InlineSpacerKind::NoteReference {
                            note_id,
                            is_footnote,
                        } = sp.kind
                        {
                            assert!(is_footnote);
                            let run_glyphs: Vec<u32> = line
                                .runs
                                .iter()
                                .filter(|r| (r.x_pt - sp.x_pt).abs() < 1.0)
                                .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
                                .collect();
                            if note_id == 10 && run_glyphs == g1 {
                                found_1 = true;
                            }
                            if note_id == 20 && run_glyphs == g2 {
                                found_2 = true;
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(found_1, "XML footnote id 10 must render derived mark '1'");
    assert!(found_2, "XML footnote id 20 must render derived mark '2'");

    assert!(
        p0.note_separators
            .iter()
            .any(|s| s.edge == BorderEdgeKind::NoteSeparator && s.rect.width() <= 145.0),
        "page 0 must emit <=144pt normal footnote separator: {:?}",
        p0.note_separators
    );
    assert!(!p0.footnotes.is_empty());
    assert!(blocks_contain_text(
        &p0.footnotes,
        "1 First note brief body"
    ));
    assert!(blocks_contain_text(
        &p0.footnotes,
        "Overflow footnote line 1 "
    ));

    let max_body_y1 = p0
        .columns
        .iter()
        .flat_map(|c| c.blocks.iter())
        .map(|b| b.rect().y1)
        .fold(0.0_f64, f64::max);
    let min_fn_y0 = p0
        .footnotes
        .iter()
        .map(|b| b.rect().y0)
        .fold(f64::INFINITY, f64::min);
    assert!(
        max_body_y1 <= min_fn_y0 + 0.5,
        "body bottom ({max_body_y1}) must not overlap page 0 footnote top ({min_fn_y0})"
    );

    // Page 1: full-width continuationSeparator + overflowing continuation footnote lines
    let p1 = &layout.pages[1];
    assert!(
        p1.note_separators.iter().any(|s| {
            s.edge == BorderEdgeKind::NoteSeparator
                && (s.rect.width() - p1.content_rect.width()).abs() < 1.5
        }),
        "overflow page 1 must emit full-width continuationSeparator: {:?}",
        p1.note_separators
    );
    assert!(!p1.footnotes.is_empty());
    assert!(blocks_contain_text(
        &p1.footnotes,
        "Overflow footnote line 35"
    ));
}

#[test]
fn styleref_page_numpages_sectionpages_in_headers_and_footers() {
    let hdr_xml = wrap_hdr(
        r#"<w:p>
            <w:r><w:t xml:space="preserve">Topic: </w:t></w:r>
            <w:fldSimple w:instr=" STYLEREF &quot;Heading 1&quot; "><w:r><w:t>X</w:t></w:r></w:fldSimple>
            <w:r><w:t xml:space="preserve"> | SecPage </w:t></w:r>
            <w:fldSimple w:instr=" SECTIONPAGES "><w:r><w:t>0</w:t></w:r></w:fldSimple>
        </w:p>"#,
    );
    let ftr_xml = wrap_ftr(
        r#"<w:p>
            <w:r><w:t xml:space="preserve">Page </w:t></w:r>
            <w:fldSimple w:instr=" PAGE "><w:r><w:t>0</w:t></w:r></w:fldSimple>
            <w:r><w:t xml:space="preserve"> of </w:t></w:r>
            <w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>0</w:t></w:r></w:fldSimple>
            <w:r><w:t xml:space="preserve"> (Sec </w:t></w:r>
            <w:fldSimple w:instr=" SECTION "><w:r><w:t>0</w:t></w:r></w:fldSimple>
            <w:r><w:t>)</w:t></w:r>
        </w:p>"#,
    );
    let extras = [
        ExtraPart {
            part_path: "word/header1.xml",
            rel_id: Some("rIdH1"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: hdr_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/footer1.xml",
            rel_id: Some("rIdF1"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer1.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: ftr_xml.into_bytes(),
        },
    ];
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            {}
            <w:p><w:r><w:br w:type="page"/></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:headerReference w:type="default" r:id="rIdH1"/>
                <w:footerReference w:type="default" r:id="rIdF1"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec 0 P2</w:t></w:r></w:p>
            {}
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr>
        </w:body></w:document>"#,
        styled_para("Heading1", "AlphaChapter"),
        styled_para("Heading1", "BetaChapter")
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 3);
    assert!(blocks_contain_text(
        &layout.pages[0].headers[0].blocks,
        "Topic: AlphaChapter | SecPage 2"
    ));
    assert!(blocks_contain_text(
        &layout.pages[0].footers[0].blocks,
        "Page 1 of 3 (Sec 1)"
    ));
    assert!(blocks_contain_text(
        &layout.pages[1].footers[0].blocks,
        "Page 2 of 3 (Sec 1)"
    ));
    assert!(blocks_contain_text(
        &layout.pages[2].headers[0].blocks,
        "Topic: BetaChapter | SecPage 1"
    ));
    assert!(blocks_contain_text(
        &layout.pages[2].footers[0].blocks,
        "Page 3 of 3 (Sec 2)"
    ));
}

#[test]
fn negative_exact_margins_page_borders_and_valign() {
    let tall_hdr = wrap_hdr(&format!(
        "{}{}{}{}",
        simple_para("Tall Exact Line 1"),
        simple_para("Tall Exact Line 2"),
        simple_para("Tall Exact Line 3"),
        simple_para("Tall Exact Line 4"),
    ));
    let extras = [ExtraPart {
        part_path: "word/header1.xml",
        rel_id: Some("rIdH1"),
        rel_type: Some(REL_TYPE_HEADER),
        target: Some("header1.xml"),
        content_type: CONTENT_TYPE_HEADER,
        bytes: tall_hdr.into_bytes(),
    }];
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:pPr><w:sectPr>
                <w:headerReference w:type="default" r:id="rIdH1"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="-1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
                <w:pgBorders w:offsetFrom="page" w:display="notFirstPage">
                    <w:top w:val="single" w:sz="12" w:space="24" w:color="FF0000"/>
                    <w:bottom w:val="single" w:sz="12" w:space="24" w:color="FF0000"/>
                </w:pgBorders>
                <w:vAlign w:val="center"/>
            </w:sectPr></w:pPr><w:r><w:t>Centered exact margin body</w:t></w:r></w:p>
            <w:p><w:r><w:t>Second page bordered body</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
                <w:pgBorders w:offsetFrom="text">
                    <w:top w:val="single" w:sz="8" w:space="12" w:color="0000FF"/>
                    <w:left w:val="single" w:sz="8" w:space="12" w:color="0000FF"/>
                </w:pgBorders>
                <w:vAlign w:val="bottom"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 2);
    let p0 = &layout.pages[0];
    // Signed negative w:top="-1440" keeps exact 72pt top margin despite 4-line header!
    assert!((p0.content_rect.y0 - 72.0).abs() < 0.25);
    assert!(p0.page_borders.is_empty());
    let BlockBox::Paragraph(para0) = &p0.columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    let expected_center = (p0.content_rect.y0 + p0.content_rect.y1) * 0.5;
    let para_mid = (para0.rect.y0 + para0.rect.y1) * 0.5;
    assert!(
        (para_mid - expected_center).abs() < 2.0,
        "vAlign center expected ~{expected_center}, got {para_mid}"
    );

    let p1 = &layout.pages[1];
    assert!(
        p1.page_borders
            .iter()
            .filter(|b| b.edge == BorderEdgeKind::PageBorder)
            .count()
            >= 2
    );
    let BlockBox::Paragraph(para1) = &p1.columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    assert!(
        (para1.rect.y1 - p1.content_rect.y1).abs() < 2.0,
        "vAlign bottom expected ~{}, got {}",
        p1.content_rect.y1,
        para1.rect.y1
    );
}

#[test]
fn page_borders_offset_from_page_accounts_for_gutter() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Left gutter page border test</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:gutter="720"/>
                <w:pgBorders w:offsetFrom="page" w:zOrder="back">
                    <w:top w:val="single" w:sz="12" w:space="24" w:color="111111"/>
                    <w:left w:val="single" w:sz="12" w:space="24" w:color="222222"/>
                    <w:right w:val="single" w:sz="12" w:space="24" w:color="333333"/>
                </w:pgBorders>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &[]);
    let layout = layout_pkg(&pkg);
    let p0 = &layout.pages[0];
    let left_edge = p0
        .page_borders
        .iter()
        .find(|b| b.color == RgbColor::new(0x22, 0x22, 0x22))
        .expect("left border");
    let right_edge = p0
        .page_borders
        .iter()
        .find(|b| b.color == RgbColor::new(0x33, 0x33, 0x33))
        .expect("right border");
    // Left gutter (720 twips = 36pt) + left border space (24pt) => mid_x == 60pt.
    let left_mid_x = (left_edge.rect.x0 + left_edge.rect.x1) * 0.5;
    let right_mid_x = (right_edge.rect.x0 + right_edge.rect.x1) * 0.5;
    assert!(
        (left_mid_x - 60.0).abs() < 0.5,
        "left page border with 36pt gutter + 24pt space expected ~60.0, got {left_mid_x}"
    );
    assert!(
        (right_mid_x - (612.0 - 24.0)).abs() < 0.5,
        "right page border expected ~588.0, got {right_mid_x}"
    );
}

#[test]
fn footnote_restarts_custom_mark_beneath_text_and_endnotes() {
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Page one note</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Page two restarted</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="3"><w:p><w:r><w:t>* Custom symbol note</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> Deferred endnote</w:t></w:r></w:p></w:endnote>
        </w:endnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Sec0 note</w:t><w:footnoteReference w:id="1"/><w:t xml:space="preserve"> and endnote</w:t><w:endnoteReference w:id="1"/><w:br w:type="page"/></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:noEndnote/>
                <w:footnotePr><w:pos w:val="beneathText"/><w:numFmt w:val="lowerRoman"/><w:numStart w:val="1"/><w:numRestart w:val="eachPage"/></w:footnotePr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr></w:pPr><w:r><w:t>Page 2 fn</w:t><w:footnoteReference w:id="2"/><w:t xml:space="preserve"> + custom</w:t><w:footnoteReference w:customMarkFollows="1" w:id="3"/><w:t>*</w:t></w:r></w:p>
            <w:p><w:r><w:t>Sec 1 collects sectEnd endnotes</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = default_settings(
        r#"<w:endnotePr><w:pos w:val="sectEnd"/><w:numFmt w:val="lowerRoman"/></w:endnotePr>"#,
    );
    let extras = [
        ExtraPart {
            part_path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/endnotes.xml",
            rel_id: Some("rIdEn"),
            rel_type: Some(REL_TYPE_ENDNOTES),
            target: Some("endnotes.xml"),
            content_type: CONTENT_TYPE_ENDNOTES,
            bytes: endnotes_xml.into_bytes(),
        },
    ];
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &settings, &extras);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 3);
    let p0 = &layout.pages[0];
    assert!(!p0.footnotes.is_empty());
    let fn0_y0 = p0.footnotes[0].rect().y0;
    assert!(
        fn0_y0 < 400.0,
        "beneathText must sit just below body text, got y0={fn0_y0}"
    );
    assert!(blocks_contain_text(&p0.footnotes, "i Page one note"));

    let p1 = &layout.pages[1];
    assert!(blocks_contain_text(&p1.footnotes, "i Page two restarted"));
    assert!(blocks_contain_text(&p1.footnotes, "* Custom symbol note"));
    assert!(
        p1.endnotes.is_empty(),
        "sec 0 has w:noEndnote so no endnotes on sec 0 end"
    );

    // Verify customMarkFollows suppresses rendered mark for id=3
    let BlockBox::Paragraph(body_p1) = &p1.columns[0].blocks[0] else {
        panic!("expected body paragraph");
    };
    let custom_spacer_runs = body_p1
        .lines
        .iter()
        .flat_map(|l| l.spacers.iter().zip(std::iter::repeat(l)))
        .filter(|(sp, _)| {
            matches!(
                sp.kind,
                InlineSpacerKind::NoteReference {
                    note_id: 3,
                    is_footnote: true
                }
            )
        })
        .count();
    assert_eq!(custom_spacer_runs, 1);
    assert!(para_contains_text(body_p1, "*"));

    let p2 = &layout.pages[2];
    assert!(blocks_contain_text(&p2.endnotes, "i Deferred endnote"));
}

#[test]
fn next_column_section_break_resets_section_page_index() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Sec 0 Col 0</w:t></w:r></w:p>
            <w:p><w:r><w:br w:type="column"/><w:t>Sec 0 Col 1 last col</w:t></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:cols w:num="2" w:space="720"/>
            </w:sectPr></w:pPr></w:p>
            <w:p><w:r><w:t>Sec 1 starts on new page via nextColumn overflow</w:t></w:r></w:p>
            <w:sectPr>
                <w:type w:val="nextColumn"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &[]);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 2);
    assert_eq!(layout.pages[1].section_index, 1);
    assert_eq!(
        layout.pages[1].section_page_index, 0,
        "Task 5 deferred fix: NextColumn overflow onto a new page must set section_page_index = 0"
    );
    assert_eq!(layout.pages[1].section_page_count, 1);
    assert!(page_body_contains_text(&layout, 1, "Sec 1 starts"));
}

#[test]
fn picture_watermark_content_hash_tracks_rotation_and_embed_rel_id() {
    let build_pic_wm_layout = |rel_id: &str, rot_css: &str| -> DocumentLayout {
        let tiny_png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let hdr_xml = wrap_hdr(&format!(
            r#"<w:p><w:r><w:pict>
                <v:shape id="WordPictureWatermark1"
                    style="position:absolute;margin-left:0;margin-top:0;width:200pt;height:100pt;{rot_css}mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin">
                    <v:imagedata r:id="{rel_id}" o:title="Logo" xmlns:o="urn:schemas-microsoft-com:office:office"/>
                </v:shape>
            </w:pict></w:r></w:p>"#,
        ));
        let hdr_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="{rel_id}" Type="{REL_TYPE_IMAGE}" Target="media/wm.png"/></Relationships>"#
        );
        let extras = [
            ExtraPart {
                part_path: "word/header1.xml",
                rel_id: Some("rIdHPic"),
                rel_type: Some(REL_TYPE_HEADER),
                target: Some("header1.xml"),
                content_type: CONTENT_TYPE_HEADER,
                bytes: hdr_xml.into_bytes(),
            },
            ExtraPart {
                part_path: "word/_rels/header1.xml.rels",
                rel_id: None,
                rel_type: None,
                target: None,
                content_type: CONTENT_TYPE_RELS,
                bytes: hdr_rels.into_bytes(),
            },
            ExtraPart {
                part_path: "word/media/wm.png",
                rel_id: None,
                rel_type: None,
                target: None,
                content_type: "image/png",
                bytes: tiny_png,
            },
        ];
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>Picture watermark hash probe</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHPic"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let pkg =
            build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
        layout_pkg(&pkg)
    };

    let base = build_pic_wm_layout("rIdImgWmA", "rotation:45;");
    let diff_rel = build_pic_wm_layout("rIdImgWmB", "rotation:45;");
    let diff_rot = build_pic_wm_layout("rIdImgWmA", "rotation:315;");

    let h_base = base.pages[0].content_hash();
    let h_rel = diff_rel.pages[0].content_hash();
    let h_rot = diff_rot.pages[0].content_hash();
    assert_ne!(
        h_base, h_rel,
        "changing picture watermark embed_rel_id must change PageLayout::content_hash"
    );
    assert_ne!(
        h_base, h_rot,
        "changing picture watermark rotation_deg must change PageLayout::content_hash"
    );

    let mut poly_changed: PageLayout = (*base.pages[0]).clone();
    let orig_anchor = poly_changed.floating_anchors[0].clone();
    poly_changed.floating_anchors = Arc::from(vec![AnchorPlacement {
        wrap_polygon_pt: Arc::from(vec![kurbo::Point::new(10.0, 20.0)]),
        ..orig_anchor
    }]);
    assert_ne!(
        h_base,
        poly_changed.content_hash(),
        "changing AnchorPlacement.wrap_polygon_pt must change PageLayout::content_hash"
    );
}

#[test]
fn continuous_same_page_section_keeps_endnotes_and_each_sect_restarts() {
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> FN sec0</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> FN sec1</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="3"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> FN sec2</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> EN sec0</w:t></w:r></w:p></w:endnote>
            <w:endnote w:id="2"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> EN sec1</w:t></w:r></w:p></w:endnote>
            <w:endnote w:id="3"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> EN sec2</w:t></w:r></w:p></w:endnote>
        </w:endnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:sectPr>
                <w:footnotePr><w:numFmt w:val="decimal"/><w:numStart w:val="1"/><w:numRestart w:val="eachSect"/></w:footnotePr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec0 body</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:type w:val="continuous"/>
                <w:footnotePr><w:numFmt w:val="lowerRoman"/><w:numStart w:val="1"/><w:numRestart w:val="eachSect"/></w:footnotePr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec1 continuous</w:t><w:footnoteReference w:id="2"/><w:endnoteReference w:id="2"/></w:r></w:p>
            <w:p><w:r><w:t>Sec2 continuous</w:t><w:footnoteReference w:id="3"/><w:endnoteReference w:id="3"/></w:r></w:p>
            <w:sectPr>
                <w:type w:val="continuous"/>
                <w:footnotePr><w:numFmt w:val="upperLetter"/><w:numStart w:val="1"/><w:numRestart w:val="eachSect"/></w:footnotePr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = default_settings(r#"<w:endnotePr><w:pos w:val="docEnd"/></w:endnotePr>"#);
    let extras = [
        ExtraPart {
            part_path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/endnotes.xml",
            rel_id: Some("rIdEn"),
            rel_type: Some(REL_TYPE_ENDNOTES),
            target: Some("endnotes.xml"),
            content_type: CONTENT_TYPE_ENDNOTES,
            bytes: endnotes_xml.into_bytes(),
        },
    ];
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &settings, &extras);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 1);
    let p0 = &layout.pages[0];
    assert!(blocks_contain_text(&p0.footnotes, "1 FN sec0"));
    assert!(blocks_contain_text(&p0.footnotes, "i FN sec1"));
    assert!(blocks_contain_text(&p0.footnotes, "A FN sec2"));
    assert!(blocks_contain_text(&p0.endnotes, "EN sec0"));
    assert!(
        blocks_contain_text(&p0.endnotes, "EN sec1"),
        "continuous sec1 endnote must not be dropped"
    );
    assert!(
        blocks_contain_text(&p0.endnotes, "EN sec2"),
        "continuous sec2 endnote must not be dropped"
    );
}

#[test]
fn static_header_and_footer_receive_proofing_squiggles() {
    let hdr_xml = wrap_hdr(r#"<w:p><w:r><w:t>Header zzqqww word</w:t></w:r></w:p>"#);
    let ftr_xml = wrap_ftr(r#"<w:p><w:r><w:t>Footer mmxxyy word</w:t></w:r></w:p>"#);
    let extras = [
        ExtraPart {
            part_path: "word/header1.xml",
            rel_id: Some("rIdH1"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: hdr_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/footer1.xml",
            rel_id: Some("rIdF1"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer1.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: ftr_xml.into_bytes(),
        },
    ];
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:r><w:t>Page one body</w:t><w:br w:type="page"/></w:r></w:p>
            <w:p><w:r><w:t>Page two body</w:t></w:r></w:p>
            <w:sectPr>
                <w:headerReference w:type="default" r:id="rIdH1"/>
                <w:footerReference w:type="default" r:id="rIdF1"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let measurer = bundled_measurer();
    let mut proof = ProofEngine::new();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("static HF proofing");

    assert_eq!(layout.pages.len(), 2);
    for page_idx in 0..2 {
        let BlockBox::Paragraph(hdr_p) = &layout.pages[page_idx].headers[0].blocks[0] else {
            panic!("expected header paragraph");
        };
        assert!(
            !hdr_p.proof_spans.is_empty() && !hdr_p.proof_squiggles.is_empty(),
            "static header on page {page_idx} must receive proofing squiggles"
        );
        let BlockBox::Paragraph(ftr_p) = &layout.pages[page_idx].footers[0].blocks[0] else {
            panic!("expected footer paragraph");
        };
        assert!(
            !ftr_p.proof_spans.is_empty() && !ftr_p.proof_squiggles.is_empty(),
            "static footer on page {page_idx} must receive proofing squiggles"
        );
    }
}

#[test]
fn overflowing_footnotes_do_not_overlap_doc_end_or_sect_end_endnotes() {
    let assert_no_note_overlap = |layout: &DocumentLayout, label: &str| {
        for (p_idx, page) in layout.pages.iter().enumerate() {
            for fn_blk in page.footnotes.iter() {
                for en_blk in page.endnotes.iter() {
                    let fr = fn_blk.rect();
                    let er = en_blk.rect();
                    let disjoint = fr.y1 <= er.y0 + 0.5 || er.y1 <= fr.y0 + 0.5;
                    assert!(
                        disjoint,
                        "[{label}] page {p_idx}: footnote rect {fr:?} overlaps endnote rect {er:?}"
                    );
                }
            }
        }
    };

    let mut fn_paras = String::new();
    for idx in 1..=35 {
        let mark = if idx == 1 { "<w:footnoteRef/> " } else { "" };
        fn_paras.push_str(&format!(
            r#"<w:p><w:r>{mark}<w:t>Overflow footnote line {idx} carrying extended commentary text across page boundary.</w:t></w:r></w:p>"#
        ));
    }
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1">{fn_paras}</w:footnote>
        </w:footnotes>"#
    );
    let mut en_paras = String::new();
    for idx in 1..=4 {
        let mark = if idx == 1 { "<w:endnoteRef/> " } else { "" };
        en_paras.push_str(&format!(
            r#"<w:p><w:r>{mark}<w:t>Endnote paragraph {idx} testing non-overlap against footnotes.</w:t></w:r></w:p>"#
        ));
    }
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1">{en_paras}</w:endnote>
        </w:endnotes>"#
    );

    let mut body_paras = String::new();
    for i in 1..=20 {
        body_paras.push_str(&simple_para(&format!("Body filler line {i} before note.")));
    }

    // Subcase A: docEnd endnotes + overflowing footnotes
    let doc_end_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {body_paras}
            <w:p><w:r><w:t>Cite</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let extras = [
        ExtraPart {
            part_path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.clone().into_bytes(),
        },
        ExtraPart {
            part_path: "word/endnotes.xml",
            rel_id: Some("rIdEn"),
            rel_type: Some(REL_TYPE_ENDNOTES),
            target: Some("endnotes.xml"),
            content_type: CONTENT_TYPE_ENDNOTES,
            bytes: endnotes_xml.clone().into_bytes(),
        },
    ];
    let pkg_doc_end = build_pkg_with_extras(
        &doc_end_xml,
        &default_styles(),
        &default_settings(r#"<w:endnotePr><w:pos w:val="docEnd"/></w:endnotePr>"#),
        &extras,
    );
    let layout_doc_end = layout_pkg(&pkg_doc_end);
    assert_no_note_overlap(&layout_doc_end, "docEnd");
    assert!(
        layout_doc_end
            .pages
            .iter()
            .any(|p| blocks_contain_text(&p.endnotes, "Endnote paragraph 4")),
        "docEnd endnotes must all render"
    );
    assert!(
        layout_doc_end
            .pages
            .iter()
            .any(|p| blocks_contain_text(&p.footnotes, "Overflow footnote line 35")),
        "overflowing footnotes must all render"
    );

    // Subcase B: mid-document sectEnd endnotes + overflowing footnotes in Section 0 before Section 1
    let sect_end_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {body_paras}
            <w:p><w:pPr><w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec0 cite</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
            <w:p><w:r><w:t>Section 1 trailing page</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg_sect_end = build_pkg_with_extras(
        &sect_end_xml,
        &default_styles(),
        &default_settings(r#"<w:endnotePr><w:pos w:val="sectEnd"/></w:endnotePr>"#),
        &extras,
    );
    let layout_sect_end = layout_pkg(&pkg_sect_end);
    assert_no_note_overlap(&layout_sect_end, "sectEnd");
    assert!(
        layout_sect_end
            .pages
            .iter()
            .any(|p| blocks_contain_text(&p.endnotes, "Endnote paragraph 4")),
        "sectEnd endnotes must all render"
    );
}

#[test]
fn continuous_section_balance_never_drops_tail_blocks_on_tight_cap() {
    let mut band_paras = String::new();
    for idx in 1..=6 {
        band_paras.push_str(&format!(
            r#"<w:p><w:pPr><w:spacing w:before="120"/><w:keepLines/></w:pPr><w:r><w:t>TailCheckPara-{idx} line one with enough characters to wrap cleanly inside narrow three-column layout.</w:t></w:r></w:p>"#
        ));
    }
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {band_paras}
            <w:p><w:pPr><w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:cols w:num="3" w:space="360"/>
            </w:sectPr></w:pPr><w:r><w:t>TailCheckPara-Final balanced anchor.</w:t></w:r></w:p>
            <w:p><w:r><w:t>Following continuous band</w:t></w:r></w:p>
            <w:sectPr>
                <w:type w:val="continuous"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &[]);
    let layout = layout_pkg(&pkg);

    for idx in 1..=6 {
        let marker = format!("TailCheckPara-{idx}");
        assert!(
            page_body_contains_text(&layout, 0, &marker),
            "continuous 3-col balancing must preserve {marker}"
        );
    }
    assert!(
        page_body_contains_text(&layout, 0, "TailCheckPara-Final"),
        "continuous 3-col balancing must never drop tail column paragraph"
    );
}

#[test]
fn same_page_next_column_section_break_attributes_notes_per_column() {
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Col0 fn</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Col1 fn</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> Col0 en</w:t></w:r></w:p></w:endnote>
            <w:endnote w:id="2"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> Col1 en</w:t></w:r></w:p></w:endnote>
        </w:endnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:sectPr>
                <w:footnotePr><w:numFmt w:val="decimal"/><w:numStart w:val="1"/><w:numRestart w:val="eachSect"/></w:footnotePr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:cols w:num="2" w:space="720"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec0 in col 0</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
            <w:p><w:r><w:t>Sec1 nextColumn in col 1</w:t><w:footnoteReference w:id="2"/><w:endnoteReference w:id="2"/></w:r></w:p>
            <w:sectPr>
                <w:type w:val="nextColumn"/>
                <w:footnotePr><w:numFmt w:val="lowerRoman"/><w:numStart w:val="1"/><w:numRestart w:val="eachSect"/></w:footnotePr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:cols w:num="2" w:space="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = default_settings(r#"<w:endnotePr><w:pos w:val="docEnd"/></w:endnotePr>"#);
    let extras = [
        ExtraPart {
            part_path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/endnotes.xml",
            rel_id: Some("rIdEn"),
            rel_type: Some(REL_TYPE_ENDNOTES),
            target: Some("endnotes.xml"),
            content_type: CONTENT_TYPE_ENDNOTES,
            bytes: endnotes_xml.into_bytes(),
        },
    ];
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &settings, &extras);
    let layout = layout_pkg(&pkg);

    assert_eq!(layout.pages.len(), 1);
    let p0 = &layout.pages[0];
    assert_eq!(p0.columns.len(), 2);
    assert!(blocks_contain_text(&p0.columns[0].blocks, "Sec0 in col 0"));
    assert!(blocks_contain_text(
        &p0.columns[1].blocks,
        "Sec1 nextColumn in col 1"
    ));
    assert!(blocks_contain_text(&p0.footnotes, "1 Col0 fn"));
    assert!(
        blocks_contain_text(&p0.footnotes, "i Col1 fn"),
        "same-page nextColumn section must restart footnote numbering and apply lowerRoman"
    );
    assert!(blocks_contain_text(&p0.endnotes, "Col0 en"));
    assert!(
        blocks_contain_text(&p0.endnotes, "Col1 en"),
        "same-page nextColumn section must preserve col 1 endnote"
    );
}

#[test]
fn custom_columns_clamp_oversized_widths_and_mirror_bidi_cleanly() {
    // 1. Oversized second column + bidi mirroring on 468pt content width (612 - 72 - 72):
    //    col0 = 300pt (6000 twips), space = 36pt (720 twips), col1 = 99999 twips -> clamped to 132pt.
    //    Under w:bidi="1", col0 mirrors to [168..468] and col1 mirrors to [0..132] relative to left margin.
    let doc_bidi_partial = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>First col text</w:t></w:r></w:p>
            <w:p><w:r><w:br w:type="column"/><w:t>Second col text</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:cols w:equalWidth="0" w:bidi="1">
                    <w:col w:w="6000" w:space="720"/>
                    <w:col w:w="99999" w:space="720"/>
                </w:cols>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let layout_partial = layout_pkg(&build_pkg_with_extras(
        &doc_bidi_partial,
        &default_styles(),
        &default_settings(""),
        &[],
    ));
    let p_partial = &layout_partial.pages[0];
    assert_eq!(p_partial.columns.len(), 2);
    let c0 = p_partial.columns[0].rect;
    let c1 = p_partial.columns[1].rect;
    // Content rect is [72.0 .. 540.0].
    assert!(c0.x0 >= 72.0 - 1e-3 && c0.x1 <= 540.0 + 1e-3);
    assert!(c1.x0 >= 72.0 - 1e-3 && c1.x1 <= 540.0 + 1e-3);
    assert!(
        c1.x1 <= c0.x0 - 35.0,
        "bidi mirrored columns must be ordered right-to-left without overlapping or stacking at 0.0: c0={c0:?} c1={c1:?}"
    );
    assert!((c0.width() - 300.0).abs() < 0.5);
    assert!((c1.width() - 132.0).abs() < 0.5);

    // 2. Oversized first column (99999 twips) consumes full 468pt width; subsequent columns must not overflow or stack at 0.0.
    let doc_bidi_full = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Single full width col</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:cols w:equalWidth="0" w:bidi="1">
                    <w:col w:w="99999" w:space="720"/>
                    <w:col w:w="2880" w:space="720"/>
                    <w:col w:w="2880" w:space="720"/>
                </w:cols>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let layout_full = layout_pkg(&build_pkg_with_extras(
        &doc_bidi_full,
        &default_styles(),
        &default_settings(""),
        &[],
    ));
    let p_full = &layout_full.pages[0];
    assert_eq!(p_full.columns.len(), 1);
    assert!((p_full.columns[0].rect.x0 - 72.0).abs() < 0.5);
    assert!((p_full.columns[0].rect.x1 - 540.0).abs() < 0.5);
}

#[test]
fn multicolumn_footnote_bodies_follow_column_reading_order() {
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Col zero bottom footnote</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Col one top footnote</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let mut col0_lead = String::new();
    for i in 1..=9 {
        col0_lead.push_str(&format!(
            r#"<w:p><w:pPr><w:spacing w:line="480" w:lineRule="exact"/></w:pPr><w:r><w:t>Col zero filler {i}</w:t></w:r></w:p>"#
        ));
    }
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {col0_lead}
            <w:p><w:pPr><w:spacing w:line="480" w:lineRule="exact"/></w:pPr><w:r><w:t>Col zero bottom cite</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
            <w:p><w:pPr><w:spacing w:line="480" w:lineRule="exact"/></w:pPr><w:r><w:br w:type="column"/><w:t>Col one top cite</w:t><w:footnoteReference w:id="2"/></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:cols w:num="2" w:space="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let extras = [ExtraPart {
        part_path: "word/footnotes.xml",
        rel_id: Some("rIdFn"),
        rel_type: Some(REL_TYPE_FOOTNOTES),
        target: Some("footnotes.xml"),
        content_type: CONTENT_TYPE_FOOTNOTES,
        bytes: footnotes_xml.into_bytes(),
    }];
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let layout = layout_pkg(&pkg);
    assert_eq!(layout.pages.len(), 1);
    let p0 = &layout.pages[0];
    assert_eq!(p0.columns.len(), 2);

    let BlockBox::Paragraph(col0_last) = p0.columns[0].blocks.last().expect("col 0 cite para")
    else {
        panic!("expected paragraph");
    };
    let BlockBox::Paragraph(col1_first) = p0.columns[1].blocks.first().expect("col 1 cite para")
    else {
        panic!("expected paragraph");
    };
    assert!(
        col0_last.lines[0].rect.y0 > col1_first.lines[0].rect.y0,
        "precondition: col 0 cite ({}) must sit vertically lower than col 1 cite ({})",
        col0_last.lines[0].rect.y0,
        col1_first.lines[0].rect.y0
    );

    assert_eq!(p0.footnotes.len(), 2);
    assert!(
        blocks_contain_text(&[p0.footnotes[0].clone()], "1 Col zero bottom footnote"),
        "first footnote body must be col 0 citation '1'"
    );
    assert!(
        blocks_contain_text(&[p0.footnotes[1].clone()], "2 Col one top footnote"),
        "second footnote body must be col 1 citation '2'"
    );
    assert!(p0.footnotes[0].rect().y0 < p0.footnotes[1].rect().y0);
}

fn count_layout_lines(layout: &DocumentLayout) -> usize {
    layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .map(|b| match b {
            BlockBox::Paragraph(p) => p.lines.len(),
            BlockBox::Table(t) => t.rows.len(),
            BlockBox::SubDocument(_) => 1,
        })
        .sum()
}

#[test]
fn web_layout_reflows_continuously_to_viewport_width_without_auto_page_breaks() {
    let hdr_xml = wrap_hdr(r#"<w:p><w:r><w:t>Running Header</w:t></w:r></w:p>"#);
    let ftr_xml = wrap_ftr(r#"<w:p><w:r><w:t>Running Footer</w:t></w:r></w:p>"#);
    let extras = [
        ExtraPart {
            part_path: "word/header1.xml",
            rel_id: Some("rIdH1"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: hdr_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/footer1.xml",
            rel_id: Some("rIdF1"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer1.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: ftr_xml.into_bytes(),
        },
    ];
    let long_sentence = "Continuous pageless web layout reflows long paragraphs cleanly across the available viewport width without inserting automatic page breaks. ";
    let mut paras = String::new();
    for idx in 0..45 {
        paras.push_str(&format!(
            "<w:p><w:r><w:t>Paragraph {idx}: {long_sentence}{long_sentence}</w:t></w:r></w:p>"
        ));
    }
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            {paras}
            <w:sectPr>
                <w:headerReference w:type="default" r:id="rIdH1"/>
                <w:footerReference w:type="default" r:id="rIdF1"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let measurer = bundled_measurer();

    let print_layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("print");
    assert!(
        print_layout.pages.len() >= 3,
        "precondition: print layout spans >= 3 pages, got {}",
        print_layout.pages.len()
    );
    assert_eq!(print_layout.view_mode, DocumentViewMode::PrintLayout);
    assert_eq!(print_layout.viewport_width_pt, None);

    let opts_900 = LayoutOptions {
        view_mode: DocumentViewMode::WebLayout,
        viewport_width_pt: Some(900.0),
        ..LayoutOptions::default()
    };
    let opts_450 = LayoutOptions {
        view_mode: DocumentViewMode::WebLayout,
        viewport_width_pt: Some(450.0),
        ..LayoutOptions::default()
    };
    let full_900 = layout_document_full(&pkg, &measurer, None, &opts_900).expect("web 900");
    let full_450 = layout_document_full(&pkg, &measurer, None, &opts_450).expect("web 450");

    assert_eq!(full_900.view_mode, DocumentViewMode::WebLayout);
    assert_eq!(full_900.viewport_width_pt, Some(900));
    assert_eq!(full_450.viewport_width_pt, Some(450));
    assert_eq!(full_900.pages.len(), 1);
    assert_eq!(full_450.pages.len(), 1);
    assert!(full_900.pages[0].headers.is_empty());
    assert!(full_900.pages[0].footers.is_empty());
    assert!(full_450.pages[0].headers.is_empty());
    assert!(full_450.pages[0].footers.is_empty());

    let lines_900 = count_layout_lines(&full_900);
    let lines_450 = count_layout_lines(&full_450);
    assert!(
        lines_450 > lines_900,
        "narrower 450pt viewport ({lines_450} lines) must wrap more lines than 900pt ({lines_900} lines)"
    );
    assert!(
        full_450.pages[0].height_pt > full_900.pages[0].height_pt,
        "narrower 450pt viewport ({} pt) must produce taller sheet than 900pt ({} pt)",
        full_450.pages[0].height_pt,
        full_900.pages[0].height_pt
    );

    // Clamp & quantize guard: 900.2 == 900.4; 100.0 -> 240; 9000.0 -> 4096.
    let opts_900_jitter = LayoutOptions {
        view_mode: DocumentViewMode::WebLayout,
        viewport_width_pt: Some(900.4),
        ..LayoutOptions::default()
    };
    let opts_low = LayoutOptions {
        view_mode: DocumentViewMode::WebLayout,
        viewport_width_pt: Some(100.0),
        ..LayoutOptions::default()
    };
    let opts_high = LayoutOptions {
        view_mode: DocumentViewMode::WebLayout,
        viewport_width_pt: Some(9000.0),
        ..LayoutOptions::default()
    };
    assert_eq!(
        layout_document_full(&pkg, &measurer, None, &opts_900_jitter)
            .expect("jitter")
            .layout_hash(),
        full_900.layout_hash()
    );
    assert_eq!(
        layout_document_full(&pkg, &measurer, None, &opts_low)
            .expect("low")
            .viewport_width_pt,
        Some(240)
    );
    assert_eq!(
        layout_document_full(&pkg, &measurer, None, &opts_high)
            .expect("high")
            .viewport_width_pt,
        Some(4096)
    );

    // D12 incremental cache switches cleanly Print -> Web(900) -> Web(450) -> Print.
    let mut cache = IncrementalLayoutCache::new();
    let inc_print_1 = layout_document_incremental(
        &pkg,
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("inc print 1");
    assert_eq!(inc_print_1.layout_hash(), print_layout.layout_hash());
    let inc_900 = layout_document_incremental(&pkg, &measurer, None, &opts_900, &mut cache, None)
        .expect("inc web 900");
    assert_eq!(inc_900.layout_hash(), full_900.layout_hash());
    let inc_450 = layout_document_incremental(&pkg, &measurer, None, &opts_450, &mut cache, None)
        .expect("inc web 450");
    assert_eq!(inc_450.layout_hash(), full_450.layout_hash());
    let inc_print_2 = layout_document_incremental(
        &pkg,
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("inc print 2");
    assert_eq!(inc_print_2.layout_hash(), print_layout.layout_hash());
}

#[test]
fn draft_view_strips_page_chrome_and_preserves_editable_text_geometry() {
    let hdr_xml = format!(
        r##"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}">
            <w:p><w:r><w:pict>
                <v:shape id="PowerPlusWaterMarkObject1"
                    style="position:absolute;margin-left:0;margin-top:0;width:400pt;height:100pt;rotation:315"
                    fillcolor="#C0C0C0" stroked="f">
                    <v:textpath string="CONFIDENTIAL" style="font-family:Calibri;font-size:1pt"/>
                </v:shape>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:t>Draft Hidden Header</w:t></w:r></w:p>
        </w:hdr>"##
    );
    let ftr_xml = wrap_ftr(r#"<w:p><w:r><w:t>Draft Hidden Footer</w:t></w:r></w:p>"#);
    let extras = [
        ExtraPart {
            part_path: "word/header1.xml",
            rel_id: Some("rIdH1"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: hdr_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/footer1.xml",
            rel_id: Some("rIdF1"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer1.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: ftr_xml.into_bytes(),
        },
    ];
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:r><w:t>First draft paragraph</w:t></w:r></w:p>
            <w:p><w:r><w:br w:type="page"/></w:r></w:p>
            <w:p><w:r><w:t>Second draft paragraph after break</w:t></w:r></w:p>
            <w:sectPr>
                <w:headerReference w:type="default" r:id="rIdH1"/>
                <w:footerReference w:type="default" r:id="rIdF1"/>
                <w:pgBorders w:offsetFrom="page">
                    <w:top w:val="single" w:sz="12" w:space="12" w:color="112233"/>
                    <w:bottom w:val="single" w:sz="12" w:space="12" w:color="112233"/>
                </w:pgBorders>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let measurer = bundled_measurer();

    let print_layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("print");
    assert_eq!(print_layout.pages.len(), 2);
    assert!(!print_layout.pages[0].headers.is_empty());
    assert!(!print_layout.pages[0].footers.is_empty());
    assert!(!print_layout.pages[0].watermarks.is_empty());
    assert!(!print_layout.pages[0].page_borders.is_empty());

    let draft_opts = LayoutOptions {
        view_mode: DocumentViewMode::Draft,
        ..LayoutOptions::default()
    };
    let draft = layout_document_full(&pkg, &measurer, None, &draft_opts).expect("draft");
    assert_eq!(draft.view_mode, DocumentViewMode::Draft);
    assert_eq!(draft.pages.len(), 1);
    let page0 = &draft.pages[0];
    assert!(page0.headers.is_empty());
    assert!(page0.footers.is_empty());
    assert!(page0.watermarks.is_empty());
    assert!(page0.page_borders.is_empty());

    let body_paras: Vec<&ParagraphBox> = page0
        .columns
        .iter()
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.as_ref()),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .collect();
    assert_eq!(body_paras.len(), 3);

    let main_part_id = PartId::new("word/document.xml").expect("part id");
    for para in [body_paras[0], body_paras[2]] {
        let caret = caret_at(
            &draft,
            &CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: para.paragraph_id,
                utf16_offset: 3,
            },
        )
        .expect("caret navigable in draft");
        assert_eq!(caret.page_index, 0);

        let line = &para.lines[0];
        let pt = kurbo::Point::new(line.rect.x0 + 6.0, (line.rect.y0 + line.rect.y1) * 0.5);
        let hit = hit_test(&draft, 0, pt, HitTestScope::Body).expect("hit testable in draft");
        assert_eq!(hit.position.paragraph_id, para.paragraph_id);
    }

    let mut cache = IncrementalLayoutCache::new();
    let inc_draft =
        layout_document_incremental(&pkg, &measurer, None, &draft_opts, &mut cache, None)
            .expect("inc draft");
    assert_eq!(inc_draft.layout_hash(), draft.layout_hash());
}

#[test]
fn web_and_draft_keep_single_sheet_with_tables_notes_page_break_before_and_incremental_edits() {
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:id="1"><w:p><w:r><w:t>FN one</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:id="1"><w:p><w:r><w:t>EN one</w:t></w:r></w:p></w:endnote>
        </w:endnotes>"#
    );
    let mut table_rows = String::new();
    for r in 0..30 {
        table_rows.push_str(&format!(
            "<w:tr><w:tc><w:p><w:r><w:t>Row {r}</w:t></w:r></w:p></w:tc></w:tr>"
        ));
    }
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Intro</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
            <w:p><w:pPr><w:sectPr><w:type w:val="nextPage"/></w:sectPr></w:pPr></w:p>
            <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>After empty section</w:t></w:r></w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="5000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="5000"/></w:tblGrid>
                {table_rows}
            </w:tbl>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let extras = [
        ExtraPart {
            part_path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/endnotes.xml",
            rel_id: Some("rIdEn"),
            rel_type: Some(REL_TYPE_ENDNOTES),
            target: Some("endnotes.xml"),
            content_type: CONTENT_TYPE_ENDNOTES,
            bytes: endnotes_xml.into_bytes(),
        },
    ];
    let pkg = build_pkg_with_extras(&doc_xml, &default_styles(), &default_settings(""), &extras);
    let measurer = bundled_measurer();

    // PrintLayout ignores viewport_width_pt jitter cleanly.
    let print_a = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            viewport_width_pt: Some(450.0),
            ..LayoutOptions::default()
        },
    )
    .expect("print a");
    let print_b =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("print b");
    assert_eq!(print_a.layout_hash(), print_b.layout_hash());
    assert_eq!(print_a.viewport_width_pt, None);
    assert!(print_a.pages.len() >= 2);

    for opts in [
        LayoutOptions {
            view_mode: DocumentViewMode::WebLayout,
            viewport_width_pt: Some(500.0),
            ..LayoutOptions::default()
        },
        LayoutOptions {
            view_mode: DocumentViewMode::Draft,
            ..LayoutOptions::default()
        },
    ] {
        let mut cache = IncrementalLayoutCache::new();
        let full = layout_document_full(&pkg, &measurer, None, &opts).expect("full continuous");
        assert_eq!(full.pages.len(), 1);
        assert!(blocks_contain_text(&full.pages[0].footnotes, "FN one"));
        assert!(blocks_contain_text(&full.pages[0].endnotes, "EN one"));
        let fn_max_y1 = full.pages[0]
            .footnotes
            .iter()
            .map(|b| b.rect().y1)
            .fold(f64::NEG_INFINITY, f64::max);
        let en_min_y0 = full.pages[0]
            .endnotes
            .iter()
            .map(|b| b.rect().y0)
            .fold(f64::INFINITY, f64::min);
        assert!(
            fn_max_y1 < en_min_y0,
            "continuous footnotes (max_y1={fn_max_y1}) must sit strictly above endnotes (min_y0={en_min_y0})"
        );

        let inc = layout_document_incremental(&pkg, &measurer, None, &opts, &mut cache, None)
            .expect("inc cold");
        assert_eq!(inc.layout_hash(), full.layout_hash());

        // Edit first paragraph in store and verify incremental layout matches full hash.
        let mut store = rocx_store::TreePackageStore::new(pkg.clone());
        let first_para_id = match &full.pages[0].columns[0].blocks[0] {
            BlockBox::Paragraph(p) => p.paragraph_id,
            BlockBox::Table(t) => t.node_id,
            BlockBox::SubDocument(s) => s.node_id,
        };
        let change = store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertText {
                    paragraph_id: first_para_id,
                    offset: 0,
                    text: "Edited ".to_owned(),
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("edit first para");
        let inc_after = layout_document_incremental(
            store.package(),
            &measurer,
            None,
            &opts,
            &mut cache,
            Some(&change),
        )
        .expect("inc edited");
        let full_after =
            layout_document_full(store.package(), &measurer, None, &opts).expect("full edited");
        assert_eq!(inc_after.layout_hash(), full_after.layout_hash());
    }
}

#[test]
fn line_numbers_handle_restart_modes_suppression_rtl_and_d12_parity() {
    use rocx_layout::{
        CompatibilityProfile, PositionedLineNumber, ResolvedParagraphStyle, StyleCascade,
        ThemeCatalog,
    };

    // 1. Style cascade: suppressLineNumbers inherits and honors w:val="0"/"false" override.
    assert!(std::mem::size_of::<ResolvedParagraphStyle>() <= 256);
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="SuppressedBase">
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:suppressLineNumbers/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="UnsuppressedChild">
                <w:basedOn w:val="SuppressedBase"/>
                <w:pPr><w:suppressLineNumbers w:val="0"/></w:pPr>
            </w:style>
            <w:style w:type="character" w:styleId="LineNumber">
                <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="16"/></w:rPr>
            </w:style>
        </w:styles>"#
    );

    // 2. Document without <w:lnNumType> keeps line_numbers empty.
    let plain_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>Plain line</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let plain_pkg = build_pkg_with_extras(&plain_doc, &styles_xml, &default_settings(""), &[]);
    let cascade = StyleCascade::from_package(
        &plain_pkg,
        &ThemeCatalog::from_package(&plain_pkg),
        &CompatibilityProfile::from_package(&plain_pkg),
    );
    assert!(
        !cascade
            .resolve_paragraph(Some("Normal"), None, None)
            .suppress_line_numbers()
    );
    assert!(
        cascade
            .resolve_paragraph(Some("SuppressedBase"), None, None)
            .suppress_line_numbers()
    );
    assert!(
        !cascade
            .resolve_paragraph(Some("UnsuppressedChild"), None, None)
            .suppress_line_numbers()
    );
    let plain_layout = layout_pkg(&plain_pkg);
    assert!(plain_layout.pages[0].line_numbers.is_empty());

    // 3. Multi-section document exercising NewPage, NewSection, Continuous, countBy=2, start=10,
    //    direct & style suppression (preserving line height), tables, headers/footers, blank parity filler.
    let hdr_xml =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:hdr>"#);
    let doc_modes = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:r><w:t>Sec0 Page1 Line A</w:t></w:r></w:p>
            <w:p><w:pPr><w:suppressLineNumbers/></w:pPr><w:r><w:t>Direct suppressed</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="SuppressedBase"/></w:pPr><w:r><w:t>Style suppressed</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="UnsuppressedChild"/></w:pPr><w:r><w:t>Child override counted</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2880"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Table skipped</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Sec0 Page2 Line</w:t></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:headerReference w:type="default" r:id="rIdHdr"/>
                <w:lnNumType w:countBy="1" w:start="1" w:restart="newPage"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec0 Page2 End</w:t></w:r></w:p>
            <w:p><w:r><w:t>Sec1 EvenPage Line A</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
            <w:p><w:pPr><w:sectPr>
                <w:type w:val="evenPage"/>
                <w:lnNumType w:countBy="2" w:start="10" w:distance="360" w:restart="newSection"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr></w:pPr><w:r><w:t>Sec1 Page2 Line B</w:t></w:r></w:p>
            <w:p><w:r><w:t>Sec2 Continuous Line</w:t></w:r></w:p>
            <w:sectPr>
                <w:lnNumType w:countBy="1" w:start="1" w:restart="continuous"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let extras = [ExtraPart {
        part_path: "word/header1.xml",
        rel_id: Some("rIdHdr"),
        rel_type: Some(REL_TYPE_HEADER),
        target: Some("header1.xml"),
        content_type: CONTENT_TYPE_HEADER,
        bytes: hdr_xml.into_bytes(),
    }];
    let modes_pkg = build_pkg_with_extras(&doc_modes, &styles_xml, &default_settings(""), &extras);
    let modes_layout = layout_pkg(&modes_pkg);

    // Sec0 Page1: Line 1 ("Sec0 Page1 Line A"), suppressed direct, suppressed style, Line 2 ("Child override counted"), table skipped.
    let p0_nums: Vec<u32> = modes_layout.pages[0]
        .line_numbers
        .iter()
        .map(|n| n.number)
        .collect();
    assert_eq!(
        p0_nums,
        vec![1, 2],
        "p0 line numbers: {:?}",
        modes_layout.pages[0].line_numbers
    );
    let first_ln: &PositionedLineNumber = &modes_layout.pages[0].line_numbers[0];
    assert_eq!(first_ln.font_family.as_ref(), "Arial");
    assert!((first_ln.font_size_pt - 8.0).abs() < 0.01);
    assert!(first_ln.x_pt < modes_layout.pages[0].columns[0].rect.x0);

    // Suppressed paragraphs keep exact same line height as normal paragraphs.
    let p0_paras: Vec<&ParagraphBox> = modes_layout.pages[0].columns[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.as_ref()),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .collect();
    assert!((p0_paras[0].lines[0].rect.height() - p0_paras[1].lines[0].rect.height()).abs() < 1e-6);

    // Sec0 Page2 restarts at 1 (NewPage).
    let p1_nums: Vec<u32> = modes_layout.pages[1]
        .line_numbers
        .iter()
        .map(|n| n.number)
        .collect();
    assert_eq!(p1_nums, vec![1, 2]);

    // Blank parity filler page between Sec0 Page2 and Sec1 oddPage has zero line numbers.
    let filler = modes_layout
        .pages
        .iter()
        .find(|p| p.is_blank_filler)
        .expect("blank filler page");
    assert!(filler.line_numbers.is_empty());

    // Sec1 uses start=10, countBy=2, NewSection (line 10 emitted on Sec1 page 0; line 11 skipped on Sec1 page 1 -> next continuous = 12).
    let sec1_pages: Vec<_> = modes_layout
        .pages
        .iter()
        .filter(|p| p.section_index == 1 && !p.is_blank_filler)
        .collect();
    let sec1_p0_nums: Vec<u32> = sec1_pages[0]
        .line_numbers
        .iter()
        .map(|n| n.number)
        .collect();
    assert_eq!(sec1_p0_nums, vec![10]);
    let sec1_p1_nums: Vec<u32> = sec1_pages[1]
        .line_numbers
        .iter()
        .map(|n| n.number)
        .collect();
    assert!(sec1_p1_nums.is_empty(), "line 11 suppressed by countBy=2");

    // Sec2 Continuous continues at 12 after Sec1's line 11.
    let sec2_page = modes_layout
        .pages
        .iter()
        .find(|p| p.section_index == 2)
        .expect("sec2 page");
    let sec2_nums: Vec<u32> = sec2_page.line_numbers.iter().map(|n| n.number).collect();
    assert_eq!(sec2_nums, vec![12]);

    // 4. RTL section places line numbers in the right gutter (left-aligned at col_x1 + distance_pt).
    let rtl_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>שלום</w:t></w:r></w:p>
            <w:sectPr>
                <w:lnNumType w:countBy="1" w:start="1" w:distance="360" w:restart="newPage"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:bidi/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let rtl_pkg = build_pkg_with_extras(&rtl_doc, &styles_xml, &default_settings(""), &[]);
    let rtl_layout = layout_pkg(&rtl_pkg);
    let rtl_col = &rtl_layout.pages[0].columns[0];
    let rtl_ln = &rtl_layout.pages[0].line_numbers[0];
    assert!(
        rtl_ln.x_pt >= rtl_col.rect.x1 + 17.5 && rtl_ln.x_pt <= rtl_layout.pages[0].width_pt - 4.0,
        "RTL line number must sit in right gutter >= col_x1+18pt: x_pt={}, col_x1={}",
        rtl_ln.x_pt,
        rtl_col.rect.x1
    );

    // 5. D12 incremental parity under Continuous and NewSection when editing line count on page 1.
    for restart_attr in ["continuous", "newSection"] {
        let d12_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Page 1 line</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Page 2 line</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Page 3 line</w:t></w:r></w:p>
                <w:sectPr>
                    <w:lnNumType w:countBy="1" w:start="1" w:restart="{restart_attr}"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let pkg0 = build_pkg_with_extras(&d12_doc, &styles_xml, &default_settings(""), &[]);
        let mut store = rocx_store::TreePackageStore::new(pkg0);
        let measurer = bundled_measurer();
        let opts = LayoutOptions::default();
        let mut cache = IncrementalLayoutCache::new();
        let cold =
            layout_document_incremental(store.package(), &measurer, None, &opts, &mut cache, None)
                .expect("cold d12");
        assert_eq!(cold.pages.len(), 3);
        assert_eq!(cold.pages[2].line_numbers[0].number, 3);

        // Grow page 1 from 1 line to multiple wrapped lines without pushing onto page 2.
        let p0_id = store.body().index().paragraphs()[0];
        let chg = store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertText {
                    paragraph_id: p0_id,
                    offset: 0,
                    text: "Very long wrapping sentence added to page one so that line count increases across page one and shifts downstream line numbers cleanly ".repeat(4),
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("edit page 1");
        let inc = layout_document_incremental(
            store.package(),
            &measurer,
            None,
            &opts,
            &mut cache,
            Some(&chg),
        )
        .expect("inc d12");
        let full = layout_document_full(store.package(), &measurer, None, &opts).expect("full d12");
        assert_eq!(
            inc.layout_hash(),
            full.layout_hash(),
            "{restart_attr} D12 hash parity"
        );
        assert_eq!(inc.pages, full.pages, "{restart_attr} D12 page parity");
        assert!(inc.pages[2].line_numbers[0].number > 3);
    }
}

#[test]
fn pg_num_type_start_zero_preserves_zero_for_title_pg_and_non_title_pg() {
    let first_ftr = wrap_ftr(&simple_para("Cover"));
    let default_ftr = wrap_ftr(
        r#"<w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>99</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
    );
    let extras = vec![
        ExtraPart {
            part_path: "word/footer1.xml",
            rel_id: Some("rIdFFirst"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer1.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: first_ftr.into_bytes(),
        },
        ExtraPart {
            part_path: "word/footer2.xml",
            rel_id: Some("rIdFDef"),
            rel_type: Some(REL_TYPE_FOOTER),
            target: Some("footer2.xml"),
            content_type: CONTENT_TYPE_FOOTER,
            bytes: default_ftr.clone().into_bytes(),
        },
    ];

    let doc_title_pg = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:r><w:t>Cover</w:t><w:br w:type="page"/></w:r></w:p>
            <w:p><w:r><w:t>Introduction</w:t><w:br w:type="page"/></w:r></w:p>
            <w:p><w:r><w:t>System</w:t></w:r></w:p>
            <w:sectPr>
                <w:footerReference w:type="first" r:id="rIdFFirst"/>
                <w:footerReference w:type="default" r:id="rIdFDef"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
                <w:pgNumType w:start="0"/>
                <w:titlePg/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg_with_extras(
        &doc_title_pg,
        &default_styles(),
        &default_settings(""),
        &extras,
    );
    let layout = layout_pkg(&pkg);
    assert_eq!(layout.pages.len(), 3);
    assert_eq!(layout.pages[0].display_page_number, 0);
    assert_eq!(layout.pages[1].display_page_number, 1);
    assert_eq!(layout.pages[2].display_page_number, 2);
    assert!(blocks_contain_text(
        &layout.pages[0].footers[0].blocks,
        "Cover"
    ));
    assert!(blocks_contain_text(
        &layout.pages[1].footers[0].blocks,
        "Page 1"
    ));
    assert!(blocks_contain_text(
        &layout.pages[2].footers[0].blocks,
        "Page 2"
    ));

    // Without titlePg: page 1 evaluates PAGE as "0", page 2 as "1".
    let doc_no_title = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
            <w:p><w:r><w:t>First</w:t><w:br w:type="page"/></w:r></w:p>
            <w:p><w:r><w:t>Second</w:t></w:r></w:p>
            <w:sectPr>
                <w:footerReference w:type="default" r:id="rIdFDef"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
                <w:pgNumType w:start="0"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let extras_no_title = vec![ExtraPart {
        part_path: "word/footer2.xml",
        rel_id: Some("rIdFDef"),
        rel_type: Some(REL_TYPE_FOOTER),
        target: Some("footer2.xml"),
        content_type: CONTENT_TYPE_FOOTER,
        bytes: default_ftr.into_bytes(),
    }];
    let pkg2 = build_pkg_with_extras(
        &doc_no_title,
        &default_styles(),
        &default_settings(""),
        &extras_no_title,
    );
    let layout2 = layout_pkg(&pkg2);
    assert_eq!(layout2.pages.len(), 2);
    assert_eq!(layout2.pages[0].display_page_number, 0);
    assert_eq!(layout2.pages[1].display_page_number, 1);
    assert!(blocks_contain_text(
        &layout2.pages[0].footers[0].blocks,
        "Page 0"
    ));
    assert!(blocks_contain_text(
        &layout2.pages[1].footers[0].blocks,
        "Page 1"
    ));
}
