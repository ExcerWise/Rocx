//! Task 3 TDD integration tests for `rocx-layout`:
//! - Multi-page floating table splitting (`w:tblpPr` + `w:tblHeader`, preserving `float_x`)
//! - Exact `vertAnchor="page"` / `"margin"` Y positioning without `cursor_y` clamp
//! - Narrow floating table text wrap (`*FromText` padding) & `w:tblOverlap w:val="never"`

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{BlockBox, DocumentLayout, LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    WML_NS, write_zip_deterministic,
};

fn build_pkg(doc_xml: &str) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
</w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let entries = [
        (
            "[Content_Types].xml".to_owned(),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
  <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
</Types>"#
            )
            .into_bytes(),
        ),
        (
            "_rels/.rels".to_owned(),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdDoc" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
</Relationships>"#
            )
            .into_bytes(),
        ),
        (
            "word/_rels/document.xml.rels".to_owned(),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
  <Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
</Relationships>"#
            )
            .into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
    ];
    let refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let bytes = write_zip_deterministic(&refs).expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

fn layout_doc(doc_xml: &str) -> DocumentLayout {
    let pkg = build_pkg(doc_xml);
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout")
}

#[test]
fn floating_table_splits_across_pages_preserving_float_x_and_header_repeat() {
    let mut rows = String::from(
        r#"<w:tr><w:trPr><w:tblHeader/><w:trHeight w:val="720" w:hRule="atLeast"/></w:trPr>
             <w:tc><w:p><w:r><w:t>Hdr Col</w:t></w:r></w:p></w:tc></w:tr>"#,
    );
    for idx in 0..14 {
        rows.push_str(&format!(
            r#"<w:tr><w:trPr><w:trHeight w:val="1200" w:hRule="atLeast"/></w:trPr>
                 <w:tc><w:p><w:r><w:t>Row {idx}</w:t></w:r></w:p></w:tc></w:tr>"#
        ));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:tbl>
      <w:tblPr>
        <w:tblpPr w:horzAnchor="page" w:tblpX="2160" w:vertAnchor="margin" w:tblpY="0"/>
        <w:tblW w:w="5040" w:type="dxa"/>
      </w:tblPr>
      <w:tblGrid><w:gridCol w:w="5040"/></w:tblGrid>
      {rows}
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout = layout_doc(&doc);
    assert!(
        layout.pages.len() >= 2,
        "floating table must split across pages"
    );
    let BlockBox::Table(t0) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected table on page 0");
    };
    let BlockBox::Table(t1) = &layout.pages[1].columns[0].blocks[0] else {
        panic!("expected table continuation on page 1");
    };
    // tblpX = 2160 twips = 108pt (page left margin is 72pt, so 108pt tests true float_x preservation!)
    assert!(
        (t0.rect.x0 - 108.0).abs() < 0.5 && (t1.rect.x0 - 108.0).abs() < 0.5,
        "continuation fragment must preserve float x0=108pt, got {} and {}",
        t0.rect.x0,
        t1.rect.x0
    );
    assert!(
        t1.rows.first().is_some_and(|r| r.is_repeated_header),
        "page 1 must repeat tblHeader"
    );
}

#[test]
fn compute_float_y_honors_page_and_margin_anchors_without_cursor_clamp() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:pPr><w:spacing w:before="1440" w:after="1440"/></w:pPr><w:r><w:t>Pushed down cursor</w:t></w:r></w:p>
    <w:tbl>
      <w:tblPr>
        <w:tblpPr w:horzAnchor="page" w:tblpX="1440" w:vertAnchor="page" w:tblpY="720"/>
        <w:tblW w:w="2880" w:type="dxa"/>
      </w:tblPr>
      <w:tblGrid><w:gridCol w:w="2880"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>Top anchored</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout = layout_doc(&doc);
    let page = &layout.pages[0];
    let tbl = page.columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::Table(t) => Some(t),
            _ => None,
        })
        .expect("floating table block");
    // vertAnchor="page" tblpY="720" => 36pt even though preceding paragraph ends > 150pt!
    assert!(
        (tbl.rect.y0 - 36.0).abs() < 1.0,
        "page-anchored floating table must sit at y0=36pt, got {}",
        tbl.rect.y0
    );
}

#[test]
fn narrow_floating_table_wraps_adjacent_text_and_respects_overlap_never() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:tbl>
      <w:tblPr>
        <w:tblpPr w:horzAnchor="text" w:tblpX="0" w:vertAnchor="text" w:tblpY="0" w:rightFromText="360" w:bottomFromText="240"/>
        <w:tblOverlap w:val="never"/>
        <w:tblW w:w="2880" w:type="dxa"/>
      </w:tblPr>
      <w:tblGrid><w:gridCol w:w="2880"/></w:tblGrid>
      <w:tr><w:trPr><w:trHeight w:val="1440" w:hRule="atLeast"/></w:trPr><w:tc><w:p><w:r><w:t>Table 1</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:tbl>
      <w:tblPr>
        <w:tblpPr w:horzAnchor="text" w:tblpX="0" w:vertAnchor="text" w:tblpY="0"/>
        <w:tblOverlap w:val="never"/>
        <w:tblW w:w="2880" w:type="dxa"/>
      </w:tblPr>
      <w:tblGrid><w:gridCol w:w="2880"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>Table 2 non-overlapping</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p><w:r><w:t>Wrapped paragraph beside the narrow floating tables on the left side.</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout = layout_doc(&doc);
    let blocks = &layout.pages[0].columns[0].blocks;
    let BlockBox::Table(t1) = &blocks[0] else {
        panic!("expected t1");
    };
    let BlockBox::Table(t2) = &blocks[1] else {
        panic!("expected t2");
    };
    let BlockBox::Paragraph(p) = &blocks[2] else {
        panic!("expected wrapped para");
    };
    assert!(
        t2.rect.y0 >= t1.rect.y1 + 11.5,
        "tblOverlap=never must push t2 below t1 + bottomFromText(12pt): t2.y0={}, t1.y1={}",
        t2.rect.y0,
        t1.rect.y1
    );
    // Wrapped paragraph should start beside t1 (x0 >= 72 + 144 + 18 = 234pt and y0 < t1.y1)!
    assert!(
        p.lines[0].rect.x0 >= 230.0 && p.rect.y0 < t1.rect.y1,
        "paragraph should wrap beside narrow floating table: line0.x0={}, p.y0={}, t1.y1={}",
        p.lines[0].rect.x0,
        p.rect.y0,
        t1.rect.y1
    );
}
