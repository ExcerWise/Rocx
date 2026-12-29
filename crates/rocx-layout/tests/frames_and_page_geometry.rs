//! Task 7 TDD integration tests for `rocx-layout`:
//! - `w:framePr` attribute merging across style inheritance & multi-paragraph grouping (`tdf105035_framePrB`)
//! - `<w:gutterAtTop/>` vertical gutter allocation (`gutter-top`)
//! - Section-boundary page break & bottom-spacing collapse (`fdo74605`, `tdf140182`, `tdf149313`, `tdf166510`)
//! - `LayoutOptions::default_section_size` A4 vs Letter fallback (`NullHeader`)

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::{PageSize, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{BlockBox, DocumentLayout, LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    WML_NS, write_zip_deterministic,
};

fn build_pkg(doc_xml: &str, styles_xml: &str, settings_xml: &str) -> OoxmlPackage {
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
        ("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()),
        (
            "word/settings.xml".to_owned(),
            settings_xml.as_bytes().to_vec(),
        ),
    ];
    let refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let bytes = write_zip_deterministic(&refs).expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::default())
        .expect("parse")
        .0
}

fn default_styles() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
</w:styles>"#
}

fn default_settings() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#
}

fn layout_with_opts(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    opts: &LayoutOptions<'_>,
) -> DocumentLayout {
    let pkg = build_pkg(doc_xml, styles_xml, settings_xml);
    let registry = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(registry);
    layout_document_full(&pkg, &measurer, None, opts).expect("layout")
}

#[test]
fn frame_pr_inheritance_merges_attributes_and_groups_consecutive_paragraphs() {
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:customStyle="1" w:styleId="Cm">
    <w:name w:val="Cm"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr>
      <w:framePr w:w="6480" w:hSpace="180" w:vSpace="240" w:wrap="notBeside" w:vAnchor="text" w:hAnchor="page" w:xAlign="center" w:y="1"/>
      <w:jc w:val="center"/>
    </w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:customStyle="1" w:styleId="Authors">
    <w:name w:val="Authors"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr>
      <w:framePr w:w="6480" w:hSpace="180" w:vSpace="240" w:wrap="notBeside" w:vAnchor="text" w:hAnchor="page" w:xAlign="center" w:y="1"/>
      <w:jc w:val="center"/>
    </w:pPr>
  </w:style>
</w:styles>"#
    );
    // Direct pPr has `<w:framePr w:wrap="notBeside"/>` overriding only wrap, plus identical geometry between Cm and Authors.
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Cm"/><w:framePr w:wrap="notBeside"/></w:pPr><w:r><w:t>Centered Paper Title</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Authors"/><w:framePr w:wrap="notBeside"/></w:pPr><w:r><w:t>First Author, Second Author</w:t></w:r></w:p>
    <w:p><w:r><w:t>Body text starts below the notBeside frame.</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout = layout_with_opts(&doc, &styles, default_settings(), &LayoutOptions::default());
    assert_eq!(layout.pages.len(), 1);
    let page = &layout.pages[0];

    // Framed paragraphs must be emitted inside a positioned floating anchor, NOT as raw full-width body blocks.
    assert_eq!(
        page.floating_anchors.len(),
        1,
        "consecutive matching framePr paragraphs must group into one floating frame"
    );
    let frame = &page.floating_anchors[0];
    // w=6480 twips = 324pt, hAnchor="page", xAlign="center" on 612pt page => x0 = (612 - 324)/2 = 144.0pt
    assert!(
        (frame.rect.width() - 324.0).abs() < 1.0,
        "expected width 324pt, got {}",
        frame.rect.width()
    );
    assert!(
        (frame.rect.x0 - 144.0).abs() < 1.0,
        "expected centered x0=144pt, got {}",
        frame.rect.x0
    );
    let db = frame.drawing.as_ref().expect("frame drawing payload");
    assert_eq!(
        db.textbox_blocks.len(),
        2,
        "both framed paragraphs should be grouped inside the frame"
    );

    // Normal body paragraph must be positioned below frame.rect.y1 + vSpace (240 twips = 12pt) because wrap="notBeside".
    assert_eq!(page.columns[0].blocks.len(), 1);
    let BlockBox::Paragraph(body_p) = &page.columns[0].blocks[0] else {
        panic!("expected body paragraph block");
    };
    assert!(
        body_p.rect.y0 >= frame.rect.y1 + 11.5,
        "notBeside frame must push body paragraph below y1 + vSpace: body_p.y0={}, frame.y1={}",
        body_p.rect.y0,
        frame.rect.y1
    );
}

#[test]
fn gutter_at_top_adds_gutter_to_top_margin_not_left_margin() {
    let settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:settings xmlns:w="{WML_NS}">
  <w:gutterAtTop/>
</w:settings>"#
    );
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Top gutter test paragraph.</w:t></w:r></w:p>
    <w:sectPr>
      <w:pgSz w:w="12240" w:h="15840"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:gutter="720"/>
    </w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout = layout_with_opts(&doc, default_styles(), &settings, &LayoutOptions::default());
    let page = &layout.pages[0];
    // Left margin must remain 72pt (NOT 72+36=108pt); top must become 72+36=108pt.
    assert!(
        (page.content_rect.x0 - 72.0).abs() < 0.5,
        "gutterAtTop should keep left margin at 72pt, got {}",
        page.content_rect.x0
    );
    assert!(
        (page.content_rect.y0 - 108.0).abs() < 0.5,
        "gutterAtTop should add 36pt gutter to top margin -> 108pt, got {}",
        page.content_rect.y0
    );
}

#[test]
fn trailing_page_break_before_section_change_does_not_create_blank_page() {
    // Pattern A: fdo74605 (section-ending paragraph carries both trailing <w:br w:type="page"/> and <w:sectPr>)
    let doc_a = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:pPr><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:pPr>
      <w:r><w:t>Landscape Sec 0</w:t><w:br w:type="page"/></w:r>
    </w:p>
    <w:p><w:r><w:t>Portrait Sec 1</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout_a = layout_with_opts(
        &doc_a,
        default_styles(),
        default_settings(),
        &LayoutOptions::default(),
    );
    assert_eq!(
        layout_a.pages.len(),
        2,
        "pattern A must produce 2 pages, not 3"
    );
    assert!(layout_a.pages[0].width_pt > layout_a.pages[0].height_pt);
    assert!(layout_a.pages[1].height_pt > layout_a.pages[1].width_pt);

    // Pattern B: tdf149313 / tdf140182 (Para 0 ends with <w:br w:type="page"/>, Para 1 is empty with continuous sectPr, Sec 1 changes pgSz)
    let doc_b = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Page 1</w:t><w:br w:type="page"/></w:r></w:p>
    <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="5000" w:h="5000"/></w:sectPr></w:pPr></w:p>
    <w:p><w:r><w:t>Page 2</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="8000" w:h="5000"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout_b = layout_with_opts(
        &doc_b,
        default_styles(),
        default_settings(),
        &LayoutOptions::default(),
    );
    assert_eq!(
        layout_b.pages.len(),
        2,
        "pattern B must produce 2 pages, not 3"
    );
    assert!((layout_b.pages[0].width_pt - 250.0).abs() < 1.0);
    assert!((layout_b.pages[1].width_pt - 400.0).abs() < 1.0);
}

#[test]
fn trailing_empty_sect_pr_after_large_space_after_stays_on_section_page() {
    // Pattern: tdf166510_sectPr_bottomSpacing
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:pPr><w:spacing w:after="4000"/></w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:customStyle="1" w:styleId="Default"><w:name w:val="Default"/></w:style>
</w:styles>"#
    );
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Page 1</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Default"/><w:sectPr><w:pgSz w:w="8392" w:h="5954" w:orient="landscape"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr></w:p>
    <w:p><w:pPr><w:spacing w:before="4000"/></w:pPr><w:r><w:t>Page 2</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="5954" w:h="8392"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let layout = layout_with_opts(&doc, &styles, default_settings(), &LayoutOptions::default());
    assert_eq!(
        layout.pages.len(),
        2,
        "trailing empty sectPr para must not spill to phantom sec0 page"
    );
    assert!(layout.pages[0].width_pt > layout.pages[0].height_pt);
    assert!(layout.pages[1].height_pt > layout.pages[1].width_pt);
}

#[test]
fn default_section_size_respects_a4_override_when_pg_sz_absent() {
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Missing sectPr fallback size test.</w:t></w:r></w:p>
  </w:body>
</w:document>"#
    );
    let letter = layout_with_opts(
        &doc,
        default_styles(),
        default_settings(),
        &LayoutOptions::default(),
    );
    assert!((letter.pages[0].width_pt - 612.0).abs() < 0.5);
    assert!((letter.pages[0].height_pt - 792.0).abs() < 0.5);

    let a4_opts = LayoutOptions {
        default_section_size: Some(PageSize::A4),
        ..LayoutOptions::default()
    };
    let a4 = layout_with_opts(&doc, default_styles(), default_settings(), &a4_opts);
    assert!((a4.pages[0].width_pt - PageSize::A4.width.to_points().value()).abs() < 0.5);
    assert!((a4.pages[0].height_pt - PageSize::A4.height.to_points().value()).abs() < 0.5);
}
