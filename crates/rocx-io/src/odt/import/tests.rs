use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{OoxmlPackage, list_comments, read_tracking_settings, serialize_ooxml_part};

use super::import_odt_to_package;
use crate::limits::MAX_ODT_NESTING_DEPTH;
use crate::odt::package::{
    ODF_DC_NS, ODF_DRAW_NS, ODF_FO_NS, ODF_LOEXT_NS, ODF_META_NS, ODF_OFFICE_NS, ODF_STYLE_NS,
    ODF_SVG_NS, ODF_TABLE_NS, ODF_TEXT_NS, ODF_XLINK_NS, OdtWriteEntry, write_odt_zip,
};
use crate::{CancellationToken, FormatId, ImportOptions, IoError};

fn wrap_content(auto_styles: &str, body_inner: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-content
                xmlns:office="{ODF_OFFICE_NS}"
                xmlns:style="{ODF_STYLE_NS}"
                xmlns:text="{ODF_TEXT_NS}"
                xmlns:table="{ODF_TABLE_NS}"
                xmlns:draw="{ODF_DRAW_NS}"
                xmlns:fo="{ODF_FO_NS}"
                xmlns:xlink="{ODF_XLINK_NS}"
                xmlns:dc="{ODF_DC_NS}"
                xmlns:meta="{ODF_META_NS}"
                xmlns:svg="{ODF_SVG_NS}"
                xmlns:loext="{ODF_LOEXT_NS}"
                office:version="1.2">
                <office:automatic-styles>{auto_styles}</office:automatic-styles>
                <office:body><office:text>{body_inner}</office:text></office:body>
            </office:document-content>"#
    )
    .into_bytes()
}

fn wrap_styles(inner: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles
                xmlns:office="{ODF_OFFICE_NS}"
                xmlns:style="{ODF_STYLE_NS}"
                xmlns:text="{ODF_TEXT_NS}"
                xmlns:table="{ODF_TABLE_NS}"
                xmlns:draw="{ODF_DRAW_NS}"
                xmlns:fo="{ODF_FO_NS}"
                xmlns:xlink="{ODF_XLINK_NS}"
                xmlns:svg="{ODF_SVG_NS}"
                xmlns:loext="{ODF_LOEXT_NS}"
                office:version="1.2">
                {inner}
            </office:document-styles>"#
    )
    .into_bytes()
}

fn build_odt(entries: &[OdtWriteEntry<'_>]) -> Vec<u8> {
    write_odt_zip(entries, &ResourceLimits::DEFAULT, &CancellationToken::new())
        .expect("write odt zip")
}

fn part_xml_str(pkg: &OoxmlPackage, path: &str) -> String {
    let pid = PartId::new(path).expect("valid part id");
    if let Some(part) = pkg.part(&pid) {
        let bytes = serialize_ooxml_part(part).expect("serialize part");
        return String::from_utf8(bytes).expect("utf8 xml");
    }
    let raw = pkg.raw_part(&pid).expect("part present");
    String::from_utf8(raw.to_vec()).expect("utf8 raw xml")
}

fn encode_png(w: u32, h: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            img.put_pixel(x, y, image::Rgba([40, 120, 200, 255]));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode png");
    out
}

fn assert_layout_succeeds(pkg: &OoxmlPackage) {
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let laid = layout_document_full(pkg, &measurer, None, &LayoutOptions::default())
        .expect("rocx-layout must accept imported ODT package");
    assert!(!laid.pages.is_empty());
}

#[test]
fn imports_metadata_whitespace_collapsing_headings_spans_and_page_breaks() {
    let styles = wrap_styles(
        r##"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
                <style:style style:name="Heading_20_1" style:family="paragraph" style:parent-style-name="Standard" style:default-outline-level="1">
                    <style:text-properties fo:font-size="16pt" fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="Strong" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
            </office:styles>
            "##,
    );
    let content = wrap_content(
        r##"
            <style:style style:name="PBreak" style:family="paragraph" style:parent-style-name="Standard">
                <style:paragraph-properties fo:break-before="page" fo:break-after="page"/>
            </style:style>
            <style:style style:name="TScaled" style:family="text">
                <style:text-properties fo:font-size="150%" fo:font-style="italic"/>
            </style:style>
            "##,
        r##"
            <text:h text:outline-level="1" text:style-name="Heading_20_1">  Title   Line  </text:h>
            <text:h text:outline-level="2" text:style-name="Standard">Subheading</text:h>
            <text:p text:style-name="Standard">   Hello
                <text:span text:style-name="Strong">  bold</text:span><text:span text:style-name="TScaled">  world</text:span><text:s text:c="3"/><text:tab/>tabbed<text:line-break/>next<text:soft-page-break/>   </text:p>
            <text:p text:style-name="PBreak">Breaks</text:p>
            "##,
    );
    let meta = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-meta xmlns:office="{ODF_OFFICE_NS}" xmlns:dc="{ODF_DC_NS}" xmlns:meta="{ODF_META_NS}">
                <office:meta>
                    <dc:title>Sample Title</dc:title>
                    <dc:subject>Subject</dc:subject>
                    <dc:creator>Ada</dc:creator>
                    <dc:description>Summary text</dc:description>
                    <dc:language>en-US</dc:language>
                    <meta:keyword>rust</meta:keyword>
                    <meta:keyword>odt</meta:keyword>
                    <meta:creation-date>2026-01-01T10:00:00Z</meta:creation-date>
                    <dc:date>2026-01-02T12:00:00Z</dc:date>
                </office:meta>
            </office:document-meta>"#
    );

    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "meta.xml",
            bytes: meta.as_bytes(),
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import succeeds");
    assert_eq!(res.format, FormatId::Odt);
    assert!(res.lossy_source);

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains(r#"<w:pStyle w:val="Heading1"/>"#));
    assert!(doc_xml.contains(r#"<w:outlineLvl w:val="1"/>"#));
    assert!(doc_xml.contains(">Title Line<"));
    assert!(doc_xml.contains(r#"xml:space="preserve">Hello <"#));
    assert!(doc_xml.contains(r#"xml:space="preserve">   <"#));
    assert!(doc_xml.contains("<w:tab/>"));
    assert!(doc_xml.contains("<w:br/>"));
    assert!(doc_xml.contains("<w:pageBreakBefore/>"));
    assert!(doc_xml.contains(r#"<w:br w:type="page"/>"#));

    let core_xml = part_xml_str(&res.package, "docProps/core.xml");
    assert!(core_xml.contains("<dc:title>Sample Title</dc:title>"));
    assert!(core_xml.contains("<cp:keywords>rust, odt</cp:keywords>"));
    assert!(core_xml.contains("2026-01-01T10:00:00Z"));
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_lists_with_headers_nested_levels_start_value_and_continuation() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <text:list-style style:name="NumList">
                    <text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/>
                    <text:list-level-style-number text:level="2" style:num-format="a" style:num-suffix=")"/>
                </text:list-style>
            </office:styles>
            "#,
    );
    let mut deep_open = String::new();
    let mut deep_close = String::new();
    for lvl in 0..10 {
        deep_open.push_str("<text:list><text:list-item>");
        if lvl == 9 {
            deep_open.push_str("<text:p>Leaf10</text:p>");
        }
        deep_close.push_str("</text:list-item></text:list>");
    }
    let body = format!(
        r#"
            <text:list xml:id="LMain" text:style-name="NumList">
                <text:list-header><text:p>HeaderNoNum</text:p></text:list-header>
                <text:list-item><text:p>One</text:p></text:list-item>
                <text:list-item text:start-value="5">
                    <text:p>Five</text:p>
                    <text:list><text:list-item><text:p>SubA</text:p></text:list-item></text:list>
                </text:list-item>
                <text:list-item><text:p>Six</text:p></text:list-item>
            </text:list>
            <text:list text:style-name="NumList" text:continue-numbering="true">
                <text:list-item><text:p>Seven</text:p></text:list-item>
            </text:list>
            <text:list text:continue-list="LMain">
                <text:list-item><text:p>Eight</text:p></text:list-item>
            </text:list>
            {deep_open}{deep_close}
            "#
    );
    let content = wrap_content("", &body);
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import lists");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("list level"))
    );

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    let num_xml = part_xml_str(&res.package, "word/numbering.xml");
    assert!(num_xml.contains(r#"<w:startOverride w:val="5"/>"#));

    // Header paragraph has no numPr; Five, Six, Seven, Eight share the start=5 numId (4).
    assert!(!doc_xml.contains(r#"<w:numPr/><w:r><w:t>HeaderNoNum"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Five"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Six"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Seven"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Eight"#));
    assert!(doc_xml.contains(r#"<w:ilvl w:val="8"/>"#));
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_tables_with_spans_nested_tables_and_trims_trailing_empty_repeats() {
    let content = wrap_content(
        r##"
            <style:style style:name="Tbl1" style:family="table">
                <style:table-properties style:width="6in"/>
            </style:style>
            <style:style style:name="C1" style:family="table-column">
                <style:table-column-properties style:column-width="2in"/>
            </style:style>
            <style:style style:name="R1" style:family="table-row">
                <style:table-row-properties style:min-row-height="0.4in" fo:keep-together="always"/>
            </style:style>
            <style:style style:name="CellBg" style:family="table-cell">
                <style:table-cell-properties fo:border="0.75pt solid #000000" fo:background-color="#e8eef5"/>
            </style:style>
            "##,
        r##"
            <table:table table:style-name="Tbl1">
                <table:table-column table:style-name="C1" table:number-columns-repeated="3"/>
                <table:table-column table:number-columns-repeated="16381"/>
                <table:table-header-rows>
                    <table:table-row table:style-name="R1">
                        <table:table-cell table:style-name="CellBg" table:number-columns-spanned="2"><text:p>HdrSpan</text:p></table:table-cell>
                        <table:covered-table-cell/>
                        <table:table-cell><text:p>H3</text:p></table:table-cell>
                        <table:table-cell table:number-columns-repeated="16381"/>
                    </table:table-row>
                </table:table-header-rows>
                <table:table-row>
                    <table:table-cell table:number-rows-spanned="2"><text:p>VMergeTop</text:p></table:table-cell>
                    <table:table-cell>
                        <table:table>
                            <table:table-column table:style-name="C1"/>
                            <table:table-row><table:table-cell><text:p>Inner</text:p></table:table-cell></table:table-row>
                        </table:table>
                    </table:table-cell>
                    <table:table-cell><text:p>R1C3</text:p></table:table-cell>
                </table:table-row>
                <table:table-row>
                    <table:covered-table-cell/>
                    <table:table-cell><text:p>R2C2</text:p></table:table-cell>
                    <table:table-cell><text:p>R2C3</text:p></table:table-cell>
                </table:table-row>
                <table:table-row table:number-rows-repeated="5000">
                    <table:table-cell table:number-columns-repeated="3"><text:p/></table:table-cell>
                </table:table-row>
            </table:table>
            "##,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import table");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Truncated)
    );
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:gridCol ").count(), 4); // 3 outer cols + 1 inner col
    assert!(doc_xml.contains("<w:tblHeader/>"));
    assert!(doc_xml.contains("<w:cantSplit/>"));
    assert!(doc_xml.contains(r#"<w:gridSpan w:val="2"/>"#));
    assert!(doc_xml.contains(r#"<w:vMerge w:val="restart"/>"#));
    assert!(doc_xml.contains("<w:vMerge/>"));
    assert_layout_succeeds(&res.package);

    // Non-empty repeated row exceeding MAX_ODT_REPEAT_COUNT must fail with LimitExceeded.
    let bad_content = wrap_content(
        "",
        r#"<table:table><table:table-row table:number-rows-repeated="1025"><table:table-cell><text:p>Data</text:p></table:table-cell></table:table-row></table:table>"#,
    );
    let bad_odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &bad_content,
        media_type: "text/xml",
    }]);
    assert!(matches!(
        import_odt_to_package(&bad_odt, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn imports_hyperlinks_spacing_bookmarks_and_fields() {
    let content = wrap_content(
        "",
        r##"
            <text:p>See <text:a xlink:href="https://example.com/path?a=1&amp;b=2"> this </text:a> and <text:a xlink:href="#sec1">anchor</text:a> or<text:a xlink:href="javascript:alert(1)"> bad</text:a>!</text:p>
            <text:p><text:bookmark-start text:name="sec1"/>Anchored<text:bookmark-end text:name="sec1"/><text:bookmark text:name="pt"/><text:bookmark-start text:name="dangling"/></text:p>
            <text:p><text:page-number>1</text:page-number>/<text:page-count>2</text:page-count> <text:date>2026</text:date> <text:bookmark-ref text:ref-name="sec1">ref</text:bookmark-ref></text:p>
            "##,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import links");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("hyperlink"))
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Repair && w.message.contains("dangling"))
    );

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    // Inter-element spacing: "See " + "this " (leading space collapsed) + "and " (leading space collapsed) + "or" + " bad" (kept)!
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve">See </w:t>"#));
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve">this </w:t>"#));
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve">and </w:t>"#));
    assert!(doc_xml.contains(r#"<w:t xml:space="preserve"> bad</w:t>"#));
    assert!(doc_xml.contains(r#"<w:hyperlink w:anchor="sec1">"#));
    assert!(doc_xml.contains(r#"<w:fldSimple w:instr="PAGE">"#));
    assert!(doc_xml.contains(r#"<w:fldSimple w:instr="NUMPAGES">"#));
    assert!(doc_xml.contains(r#"<w:fldSimple w:instr="REF sec1">"#));
    assert!(
        res.package
            .external_targets()
            .iter()
            .any(|e| e.raw_target == "https://example.com/path?a=1&b=2")
    );
}

#[test]
fn imports_images_svg_crop_rotation_opacity_and_rejects_external_or_corrupt() {
    let png = encode_png(20, 10);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="72pt" height="36pt"><rect width="72" height="36"/></svg>"#;
    let content = wrap_content(
        r#"
            <style:style style:name="GrBg" style:family="graphic">
                <style:graphic-properties style:wrap="run-through" style:run-through="background" style:horizontal-pos="center" style:horizontal-rel="page" style:vertical-pos="top" style:vertical-rel="page" fo:clip="rect(1pt, 2pt, 1pt, 2pt)" draw:image-opacity="50%"/>
            </style:style>
            "#,
        r#"
            <text:p>
                <draw:frame draw:name="InlinePng" text:anchor-type="as-char" svg:width="2in" svg:height="1in">
                    <draw:image xlink:href="Pictures/pic.png"/>
                    <svg:title>My Title</svg:title>
                    <svg:desc>My Desc</svg:desc>
                </draw:frame>
                <draw:frame draw:name="AnchorSvg" draw:style-name="GrBg" text:anchor-type="page" svg:width="1in" svg:height="0.5in" svg:x="1in" svg:y="1in" draw:transform="rotate(1.57079632679)">
                    <draw:image xlink:href="Pictures/vec.svg"/>
                </draw:frame>
                <draw:frame text:anchor-type="as-char" svg:width="1in" svg:height="1in">
                    <draw:image xlink:href="https://example.com/remote.png"/>
                </draw:frame>
                <draw:frame text:anchor-type="as-char" svg:width="1in" svg:height="1in">
                    <draw:image xlink:href="Pictures/bad.png"/>
                </draw:frame>
                <draw:custom-shape svg:width="1in" svg:height="1in"/>
            </text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "Pictures/pic.png",
            bytes: &png,
            media_type: "image/png",
        },
        OdtWriteEntry {
            path: "Pictures/vec.svg",
            bytes: svg,
            media_type: "image/svg+xml",
        },
        OdtWriteEntry {
            path: "Pictures/bad.png",
            bytes: b"\x89PNG\r\n\x1a\ncorrupt",
            media_type: "image/png",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import images");
    assert!(res.warnings.len() >= 3);
    assert!(
        res.package
            .raw_part(&PartId::new("word/media/img_1.png").expect("id"))
            .is_some()
    );
    assert!(
        res.package
            .raw_part(&PartId::new("word/media/img_2.svg").expect("id"))
            .is_some()
    );

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains("<wp:inline "));
    assert!(doc_xml.contains(r#"title="My Title""#));
    assert!(doc_xml.contains(r#"descr="My Desc""#));
    assert!(doc_xml.contains(r#"behindDoc="1""#));
    assert!(doc_xml.contains("<wp:wrapNone/>"));
    assert!(doc_xml.contains(r#"<a:alphaModFix amt="50000"/>"#));
    assert!(doc_xml.contains("<a:srcRect "));
    assert!(doc_xml.contains("rot=\""));
}

#[test]
fn imports_master_pages_headers_footers_and_footnotes_endnotes() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
                <text:notes-configuration text:note-class="footnote" style:num-format="1" text:start-value="1"/>
                <text:notes-configuration text:note-class="endnote" style:num-format="i" text:start-value="1"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                    <style:header-style><style:header-footer-properties fo:min-height="0.25in" fo:margin-bottom="0.1in"/></style:header-style>
                </style:page-layout>
                <style:page-layout style:name="pm2">
                    <style:page-layout-properties fo:page-width="11in" fo:page-height="8.5in" style:print-orientation="landscape" fo:margin="0.75in">
                        <style:columns fo:column-count="2" fo:column-gap="0.5in"><style:column-sep/></style:columns>
                    </style:page-layout-properties>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <style:header><text:p>StdHdr <text:a xlink:href="https://example.com/hdr">link</text:a></text:p></style:header>
                    <style:footer><text:p>StdFtr</text:p></style:footer>
                </style:master-page>
                <style:master-page style:name="Landscape" style:page-layout-name="pm2">
                    <loext:header-first><text:p>FirstHdr</text:p></loext:header-first>
                    <style:header-left><text:p>EvenHdr</text:p></style:header-left>
                    <style:footer><text:p>LandFtr</text:p></style:footer>
                </style:master-page>
            </office:master-styles>
            "#,
    );
    let content = wrap_content(
        r#"
            <style:style style:name="PLand" style:family="paragraph" style:master-page-name="Landscape">
                <style:paragraph-properties style:page-number="1">
                    <style:tab-stops>
                        <style:tab-stop style:position="3in" style:type="center" style:leader-style="dotted"/>
                    </style:tab-stops>
                </style:paragraph-properties>
            </style:style>
            "#,
        r#"
            <text:p>First section<text:note text:note-class="footnote"><text:note-body><text:p>Fn body</text:p></text:note-body></text:note></text:p>
            <text:p text:style-name="PLand">Second section<text:note text:note-class="endnote"><text:note-body><text:p>En body</text:p></text:note-body></text:note></text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import sections");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    let settings_xml = part_xml_str(&res.package, "word/settings.xml");
    let fn_xml = part_xml_str(&res.package, "word/footnotes.xml");
    let en_xml = part_xml_str(&res.package, "word/endnotes.xml");

    assert!(settings_xml.contains("<w:evenAndOddHeaders/>"));
    assert!(settings_xml.contains("<w:footnotePr>"));
    assert!(settings_xml.contains("<w:endnotePr>"));
    assert!(doc_xml.contains(r#"<w:tab w:leader="dot" w:pos="4320" w:val="center"/>"#));
    assert!(doc_xml.contains(r#"w:orient="landscape""#));
    assert!(doc_xml.contains("<w:titlePg/>"));
    assert!(doc_xml.contains(r#"<w:cols w:num="2""#));
    assert!(fn_xml.contains(r#"w:id="-1" w:type="separator""#));
    assert!(fn_xml.contains(r#"w:id="0" w:type="continuationSeparator""#));
    assert!(fn_xml.contains("<w:footnoteRef/>"));
    assert!(en_xml.contains(r#"w:id="-1" w:type="separator""#));
    assert!(en_xml.contains(r#"w:id="0" w:type="continuationSeparator""#));
    assert!(en_xml.contains("<w:endnoteRef/>"));
    assert!(
        res.package
            .external_targets()
            .iter()
            .any(|e| e.raw_target == "https://example.com/hdr")
    );
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_threaded_comments_mixed_unnamed_and_tracked_changes() {
    let content = wrap_content(
        "",
        r#"
            <text:tracked-changes>
                <text:changed-region xml:id="ct1"><text:insertion><office:change-info><dc:creator>Bob</dc:creator><dc:date>2026-01-01T00:00:00Z</dc:date></office:change-info></text:insertion></text:changed-region>
                <text:changed-region xml:id="ct2"><text:deletion><office:change-info><dc:creator>Bob</dc:creator></office:change-info><text:p>Removed</text:p></text:deletion></text:changed-region>
                <text:changed-region xml:id="ct3"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
            </text:tracked-changes>
            <text:p><office:annotation office:name="c1"><dc:creator>Alice</dc:creator><dc:date>2026-01-01T01:00:00Z</dc:date><text:p>Root note</text:p></office:annotation>Hello <office:annotation-end office:name="c1"/><office:annotation loext:parent-name="c1" loext:resolved="true"><dc:creator>Bob</dc:creator><text:p>Reply</text:p></office:annotation><office:annotation><dc:creator>Carl</dc:creator><text:p>Unnamed</text:p></office:annotation> <text:change-start text:change-id="ct1"/>Added<text:change-end text:change-id="ct1"/><text:change text:change-id="ct2"/><text:change-start text:change-id="ct3"/>Fmt<text:change-end text:change-id="ct3"/></text:p>
            "#,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import review");
    assert!(read_tracking_settings(&res.package).track_revisions);

    let comments = list_comments(&res.package);
    assert_eq!(comments.len(), 3);
    assert_eq!(comments[0].author, "Alice");
    assert_eq!(
        comments[1].parent_comment_id.as_deref(),
        Some(comments[0].id.as_str())
    );
    assert!(comments[1].done);
    assert_eq!(comments[2].author, "Carl");

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains(r#"<w:commentReference w:id="1"/>"#));
    assert!(!doc_xml.contains(r#"<w:commentReference w:id="2"/>"#));
    assert!(doc_xml.contains(r#"<w:commentReference w:id="3"/>"#));
    assert!(doc_xml.contains("<w:ins "));
    assert!(doc_xml.contains("<w:del "));
    assert!(doc_xml.contains("<w:delText>Removed</w:delText>"));
    assert!(doc_xml.contains("<w:rPrChange "));
}

#[test]
fn enforces_cancellation_invalid_roots_space_caps_and_nesting_depth() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_odt_to_package(
            b"x",
            &ImportOptions {
                cancel,
                ..ImportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );

    let ods_root = build_odt(&[OdtWriteEntry {
            path: "content.xml",
            bytes: br#"<office:document-spreadsheet xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"/>"#,
            media_type: "text/xml",
        }]);
    assert!(matches!(
        import_odt_to_package(&ods_root, &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(_))
    ));

    let big_spaces = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &wrap_content("", r#"<text:p><text:s text:c="5000"/></text:p>"#),
        media_type: "text/xml",
    }]);
    assert!(matches!(
        import_odt_to_package(&big_spaces, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let mut deep = String::new();
    for _ in 0..=(MAX_ODT_NESTING_DEPTH + 1) {
        deep.push_str("<text:span>");
    }
    deep.push('x');
    for _ in 0..=(MAX_ODT_NESTING_DEPTH + 1) {
        deep.push_str("</text:span>");
    }
    let deep_odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &wrap_content("", &format!("<text:p>{deep}</text:p>")),
        media_type: "text/xml",
    }]);
    assert!(matches!(
        import_odt_to_package(&deep_odt, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Malformed meta.xml produces UnreadablePart warning but document still imports.
    let bad_meta_odt = build_odt(&[
        OdtWriteEntry {
            path: "content.xml",
            bytes: &wrap_content("", "<text:p>Ok</text:p>"),
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "meta.xml",
            bytes: b"<broken",
            media_type: "text/xml",
        },
    ]);
    let ok_res = import_odt_to_package(&bad_meta_odt, &ImportOptions::default())
        .expect("bad meta is non-fatal");
    assert!(
        ok_res
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::UnreadablePart)
    );
}

#[test]
fn imports_44_col_table_with_22_horizontal_spans_and_header_cell_scope() {
    let mut row_cells = String::new();
    for i in 0..22 {
        let _ = std::fmt::Write::write_fmt(
            &mut row_cells,
            format_args!(
                r#"<table:table-cell table:number-columns-spanned="2"><text:p>S{i}</text:p></table:table-cell><table:covered-table-cell/>"#
            ),
        );
    }
    let styles = wrap_styles(
        r##"
            <office:automatic-styles>
                <style:style style:name="HdrCellShade" style:family="table-cell">
                    <style:table-cell-properties fo:background-color="#ffeedd"/>
                </style:style>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <style:header>
                        <table:table>
                            <table:table-column/>
                            <table:table-row table:number-rows-repeated="3">
                                <table:table-cell table:style-name="HdrCellShade"><text:p/></table:table-cell>
                            </table:table-row>
                        </table:table>
                    </style:header>
                </style:master-page>
            </office:master-styles>
            "##,
    );
    let content = wrap_content(
        "",
        &format!(
            r#"<table:table><table:table-column table:number-columns-repeated="44"/><table:table-row>{row_cells}</table:table-row></table:table>"#
        ),
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("44-col span table");
    assert!(
        !res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Truncated)
    );
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:gridCol ").count(), 44);
    assert_eq!(doc_xml.matches(r#"<w:gridSpan w:val="2"/>"#).count(), 22);
    let hdr_xml = part_xml_str(&res.package, "word/header1.xml");
    assert_eq!(hdr_xml.matches("<w:tr>").count(), 3);
    assert!(hdr_xml.contains(r#"w:fill="FFEEDD""#));
}

#[test]
fn imports_nested_named_spans_preserve_outer_link_and_char_styles() {
    let styles = wrap_styles(
        r##"
            <office:styles>
                <style:style style:name="Strong_20_Emphasis" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            "##,
    );
    let content = wrap_content(
        "",
        r#"
            <text:p>
                <text:a xlink:href="https://example.com/nested"><text:span text:style-name="Emphasis">LinkItal</text:span></text:a>
                <text:span text:style-name="Strong_20_Emphasis"><text:span text:style-name="Emphasis">BoldItal</text:span></text:span>
            </text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import nested spans");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(doc_xml.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr><w:t>LinkItal</w:t></w:r>"#
        ));
    assert!(doc_xml.contains(
        r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:b/><w:bCs/></w:rPr><w:t>BoldItal</w:t></w:r>"#
    ));

    let custom_styles = wrap_styles(
        r##"
            <office:styles>
                <style:style style:name="Internet_20_link" style:family="text">
                    <style:text-properties fo:color="#008000" style:text-underline-style="solid" style:text-underline-type="single"/>
                </style:style>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            "##,
    );
    let custom_content = wrap_content(
        "",
        r#"<text:p><text:span text:style-name="Internet_20_link"><text:span text:style-name="Emphasis">CustomLink</text:span></text:span></text:p>"#,
    );
    let custom_odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &custom_styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &custom_content,
            media_type: "text/xml",
        },
    ]);
    let custom_res =
        import_odt_to_package(&custom_odt, &ImportOptions::default()).expect("custom link");
    let custom_doc = part_xml_str(&custom_res.package, "word/document.xml");
    assert!(custom_doc.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="Emphasis"/><w:color w:val="008000"/><w:u w:val="single"/></w:rPr><w:t>CustomLink</w:t></w:r>"#
        ));
}

#[test]
fn imports_continued_list_without_style_keeps_numbering_on_start_value() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <text:list-style style:name="NumList">
                    <text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/>
                </text:list-style>
            </office:styles>
            "#,
    );
    let content = wrap_content(
        "",
        r#"
            <text:list text:style-name="NumList">
                <text:list-item><text:p>One</text:p></text:list-item>
            </text:list>
            <text:list text:continue-numbering="true">
                <text:list-item text:start-value="10"><text:p>Ten</text:p></text:list-item>
                <text:list-item><text:p>Eleven</text:p></text:list-item>
            </text:list>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res =
        import_odt_to_package(&odt, &ImportOptions::default()).expect("import continued list");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    let num_xml = part_xml_str(&res.package, "word/numbering.xml");
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Ten"#));
    assert!(doc_xml.contains(r#"<w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>Eleven"#));
    assert!(num_xml.contains(
            r#"<w:num w:numId="4"><w:abstractNumId w:val="3"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="10"/></w:lvlOverride></w:num>"#
        ));
    assert!(!num_xml.contains(r#"<w:num w:numId="4"><w:abstractNumId w:val="1"/>"#));
}

#[test]
fn imports_block_level_format_change_before_paragraph() {
    let content = wrap_content(
        "",
        r#"
            <text:tracked-changes>
                <text:changed-region xml:id="ctFmt"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
                <text:changed-region xml:id="ctEmpty"><text:format-change><office:change-info><dc:creator>Bob</dc:creator></office:change-info></text:format-change></text:changed-region>
            </text:tracked-changes>
            <text:change-start text:change-id="ctFmt"/>
            <text:p>ChangedBlock</text:p>
            <text:change-end text:change-id="ctFmt"/>
            <text:change-start text:change-id="ctEmpty"/>
            <text:change-end text:change-id="ctEmpty"/>
            <text:p>Untouched</text:p>
            "#,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import fmt change");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:pPrChange ").count(), 1);
    assert!(doc_xml.contains("ChangedBlock"));
    assert!(doc_xml.contains("<w:p><w:r><w:t>Untouched</w:t></w:r></w:p>"));
}

#[test]
fn imports_subsequent_section_without_first_header_shows_default_on_page_one() {
    let styles = wrap_styles(
        r#"
            <office:styles>
                <style:style style:name="Standard" style:family="paragraph"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1">
                    <loext:header-first><text:p>Sec1First</text:p></loext:header-first>
                    <style:header><text:p>Sec1Def</text:p></style:header>
                </style:master-page>
                <style:master-page style:name="SecondSec" style:page-layout-name="pm1">
                    <style:header><text:p>Sec2Def</text:p></style:header>
                </style:master-page>
            </office:master-styles>
            "#,
    );
    let content = wrap_content(
        r#"
            <style:style style:name="PSec2" style:family="paragraph" style:master-page-name="SecondSec">
                <style:paragraph-properties style:page-number="1"/>
            </style:style>
            "#,
        r#"
            <text:p>Section One</text:p>
            <text:p text:style-name="PSec2">Section Two</text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import sections");
    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert_eq!(doc_xml.matches("<w:titlePg/>").count(), 1);

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let laid = layout_document_full(&res.package, &measurer, None, &LayoutOptions::default())
        .expect("layout 2-section document");
    assert_eq!(laid.pages.len(), 2);
    assert_eq!(
        laid.pages[0].headers[0].role,
        rocx_layout::HeaderFooterRole::HeaderFirst
    );
    assert!(
        part_xml_str(&res.package, laid.pages[0].headers[0].part_id.as_str()).contains("Sec1First")
    );
    assert_eq!(
        laid.pages[1].headers[0].role,
        rocx_layout::HeaderFooterRole::HeaderDefault
    );
    assert!(
        part_xml_str(&res.package, laid.pages[1].headers[0].part_id.as_str()).contains("Sec2Def")
    );
}

#[test]
fn odt_import_clamps_or_rejects_malformed_drop_cap_and_line_numbering_attrs() {
    use rocx_contracts::{DropCapMode, DropCapSpec, HyphenationSettings, LineNumberingSpec};
    use rocx_store::{
        read_drop_cap_spec, read_hyphenation_settings, read_section_line_numbering,
        validate_package_invariants,
    };

    let styles = wrap_styles(
        r##"
            <office:styles>
                <style:default-style style:family="paragraph">
                    <style:paragraph-properties fo:hyphenation-ladder-count="9999"/>
                    <style:text-properties fo:hyphenate="true" fo:hyphenation-remain-char-count="999999" fo:hyphenation-push-char-count="-4"/>
                </style:default-style>
                <style:style style:name="Standard" style:family="paragraph"/>
                <text:linenumbering-configuration text:number-lines="true" text:increment="0" text:offset="-20pt" text:restart-on-page="true"/>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pmBad">
                    <style:page-layout-properties fo:page-width="8.5in" fo:page-height="11in" fo:margin="1in" fo:border="999pt solid #123456" fo:padding="999pt" fo:background-color="not-a-color"/>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pmBad"/>
            </office:master-styles>
            "##,
    );
    let content = wrap_content(
        r##"
            <style:style style:name="PDropBad" style:family="paragraph" style:parent-style-name="Standard">
                <style:paragraph-properties text:number-lines="false">
                    <style:drop-cap style:lines="-5" style:length="999" style:distance="NaNpt"/>
                </style:paragraph-properties>
            </style:style>
            "##,
        r##"
            <text:p text:style-name="PDropBad">Malformed drop cap paragraph text</text:p>
            "##,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);

    let res = import_odt_to_package(&odt, &ImportOptions::default())
        .expect("malformed ODT attrs must clamp cleanly without error/panic");
    validate_package_invariants(&res.package).expect("valid package invariants");
    assert!(
        !res.warnings.is_empty(),
        "expected warnings for malformed ODT attributes"
    );

    let body = res
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let first_p = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("p"))
        .expect("first para");

    let dc = read_drop_cap_spec(first_p).expect("clamped drop cap");
    assert_eq!(dc.mode, DropCapMode::Dropped);
    assert!(
        (DropCapSpec::MIN_LINES..=DropCapSpec::MAX_LINES).contains(&dc.lines),
        "clamped lines={}",
        dc.lines
    );
    assert_eq!(dc.distance_twips, 0);
    assert_eq!(dc.char_count, DropCapSpec::MAX_CHARS);
    dc.validate().expect("clamped drop cap validates");

    let ln = read_section_line_numbering(&res.package, None).expect("clamped line numbering");
    assert_eq!(ln.count_by, LineNumberingSpec::MIN_COUNT_BY);
    assert_eq!(ln.distance_twips, Some(0));
    ln.validate().expect("clamped line numbering validates");

    let hyph = read_hyphenation_settings(&res.package);
    assert!(hyph.auto_hyphenation);
    assert_eq!(hyph.min_leading_chars, HyphenationSettings::MAX_EDGE_CHARS);
    assert_eq!(hyph.min_trailing_chars, HyphenationSettings::MIN_EDGE_CHARS);
    assert_eq!(
        hyph.consecutive_hyphen_limit,
        HyphenationSettings::MAX_CONSECUTIVE_LIMIT
    );
    hyph.validate().expect("clamped hyphenation validates");

    let doc_xml = part_xml_str(&res.package, "word/document.xml");
    assert!(
        !doc_xml.contains("<w:background"),
        "invalid fo:background-color must not emit w:background: {doc_xml}"
    );
    assert_layout_succeeds(&res.package);
}

#[test]
fn imports_whole_word_drop_cap_standalone_drop_cap_and_empty_drop_cap() {
    use rocx_contracts::{DropCapMode, DropCapSpec};
    use rocx_store::{read_drop_cap_spec, validate_package_invariants};

    let content = wrap_content(
        r#"
            <style:style style:name="PDropWord" style:family="paragraph">
                <style:paragraph-properties>
                    <style:drop-cap style:lines="4" style:length="word"/>
                </style:paragraph-properties>
            </style:style>
            <style:style style:name="PDropSingle" style:family="paragraph">
                <style:paragraph-properties>
                    <style:drop-cap style:lines="3" style:length="1"/>
                </style:paragraph-properties>
            </style:style>
            "#,
        r#"
            <text:p text:style-name="PDropWord">Word body follows</text:p>
            <text:p text:style-name="PDropSingle">X</text:p>
            <text:p text:style-name="PDropSingle"/>
            "#,
    );
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &content,
        media_type: "text/xml",
    }]);

    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import");
    validate_package_invariants(&res.package).expect("valid package");
    let body = res
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let paras: Vec<_> = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .filter(|e| e.is_wml("p"))
        .collect();
    assert_eq!(paras.len(), 4);
    assert_eq!(
        read_drop_cap_spec(paras[0]),
        Some(DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 4,
            char_count: 4,
            ..DropCapSpec::default()
        })
    );
    assert!(read_drop_cap_spec(paras[1]).is_none());
    assert_eq!(
        read_drop_cap_spec(paras[2]),
        Some(DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 3,
            char_count: 1,
            ..DropCapSpec::default()
        })
    );
    assert!(read_drop_cap_spec(paras[3]).is_none());
}

#[test]
fn imports_coalesced_rpr_skips_wrapper_start_value_and_dedups_blank_hf() {
    let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}">
                <office:styles>
                    <style:style style:name="PBold" style:family="paragraph">
                        <style:text-properties fo:font-weight="bold"/>
                    </style:style>
                    <text:list-style style:name="LNum">
                        <text:list-level-style-number text:level="1" style:num-format="1"/>
                        <text:list-level-style-number text:level="2" style:num-format="1"/>
                    </text:list-style>
                </office:styles>
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                    <style:style style:name="TBoldCs" style:family="text">
                        <style:text-properties style:font-weight-complex="bold"/>
                    </style:style>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1">
                        <style:footer><text:p>Ftr</text:p></style:footer>
                        <style:footer-first><text:p>Ftr</text:p></style:footer-first>
                    </style:master-page>
                    <style:master-page style:name="MP2" style:page-layout-name="Mpm1">
                        <style:footer><text:p></text:p></style:footer>
                    </style:master-page>
                </office:master-styles>
            </office:document-styles>"#
        )
        .into_bytes();
    let content = wrap_content(
        r#"<style:style style:name="PMP2" style:family="paragraph" style:master-page-name="MP2"/>"#,
        r#"
            <text:p text:style-name="PBold"><text:span text:style-name="TBoldCs">PartA </text:span>PartB</text:p>
            <text:list text:style-name="LNum">
                <text:list-item text:start-value="1">
                    <text:list>
                        <text:list-item text:start-value="3"><text:p>DeepItem</text:p></text:list-item>
                    </text:list>
                </text:list-item>
            </text:list>
            <text:p text:style-name="PMP2">Sec2</text:p>
            "#,
    );
    let odt = build_odt(&[
        OdtWriteEntry {
            path: "styles.xml",
            bytes: &styles,
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: &content,
            media_type: "text/xml",
        },
    ]);
    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import");
    let doc = res.package.main_part();
    let digest = rocx_store::semantic_digest(&res.package);
    let main = digest
        .stories
        .iter()
        .find(|s| s.part_name == "word/document.xml")
        .expect("main story");
    assert_eq!(main.paragraphs[0].run_properties.len(), 1);
    assert_eq!(main.paragraphs[0].text, "PartA PartB");

    let num_raw = format!(
        "{:?}",
        res.package
            .parts()
            .get(&PartId::new("word/numbering.xml".to_owned()).unwrap())
            .expect("numbering")
            .root
    );
    assert!(
        !num_raw.contains(r#"ilvl="0""#) || num_raw.matches("lvlOverride").count() == 1,
        "wrapper level-0 start-value should not allocate lvlOverride: {num_raw}"
    );
    let footer_parts: Vec<_> = res
        .package
        .parts()
        .keys()
        .filter(|id| id.as_str().starts_with("word/footer"))
        .collect();
    assert_eq!(
        footer_parts.len(),
        2,
        "blank footer-first must reuse empty footer2: {footer_parts:?}"
    );
    let _ = doc;
}

#[test]
fn imports_single_office_document_xml_and_skips_textbox_annotation_orphans() {
    let single = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:draw="{ODF_DRAW_NS}" xmlns:dc="{ODF_DC_NS}">
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1"/>
                </office:master-styles>
                <office:body>
                    <office:text>
                        <text:p><draw:frame><draw:text-box><text:p><office:annotation><dc:creator>Box</dc:creator><text:p>Skipped</text:p></office:annotation>BoxText</text:p></draw:text-box></draw:frame><text:bookmark text:name="My Mark"/>See <text:bookmark-ref text:ref-name="My Mark">1</text:bookmark-ref></text:p>
                    </office:text>
                </office:body>
            </office:document>"#
        )
        .into_bytes();
    let odt = build_odt(&[OdtWriteEntry {
        path: "content.xml",
        bytes: &single,
        media_type: "text/xml",
    }]);
    let res = import_odt_to_package(&odt, &ImportOptions::default()).expect("import single");
    assert!(list_comments(&res.package).is_empty());
    let doc_bytes = serialize_ooxml_part(res.package.main_part()).expect("serialize");
    let doc_raw = String::from_utf8(doc_bytes).expect("utf8");
    assert!(
        doc_raw.contains(r#"REF &quot;My Mark&quot;"#),
        "expected quoted bookmark ref with space: {doc_raw}"
    );
}
