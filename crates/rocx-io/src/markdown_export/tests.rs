use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rocx_contracts::{ImportWarningKind, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, DRAWINGML_NS, MC_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    OoxmlPackage, PIC_NS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, VML_NS, WML_NS, WP_NS, WPS_NS,
    write_zip_deterministic,
};
use sha2::{Digest, Sha256};

use super::{
    InlineAtom, MAX_INLINE_DEPTH, MarkdownExportOptions, MarkdownExportOutput, MarkdownExporter,
    MarkdownLossCategory, export_document_to_markdown, inspect_markdown_save_loss,
    slice_atoms_by_utf16,
};
use crate::{
    CancellationToken, CodecCapabilities, DocumentExporter, ExportContext, ExportOptions, FormatId,
    FormatRegistry, ImportOptions, IoError, import_markdown_to_package,
};

const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

struct ExtraPart<'a> {
    path: &'a str,
    content_type: &'a str,
    bytes: &'a [u8],
}

fn build_custom_package(
    doc_xml: &str,
    styles_xml: &str,
    numbering_xml: Option<&str>,
    doc_rels_extra: &str,
    extra_parts: &[ExtraPart<'_>],
) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );

    let mut owned: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(num) = numbering_xml {
        let _ = write!(
            ct,
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        );
        let _ = write!(
            doc_rels,
            r#"<Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
        );
        owned.push(("word/numbering.xml".to_owned(), num.as_bytes().to_vec()));
    }
    for part in extra_parts {
        if !part.content_type.is_empty() {
            let _ = write!(
                ct,
                r#"<Override PartName="/{}" ContentType="{}"/>"#,
                part.path, part.content_type
            );
        }
        owned.push((part.path.to_owned(), part.bytes.to_vec()));
    }
    ct.push_str("</Types>");
    doc_rels.push_str(doc_rels_extra);
    doc_rels.push_str("</Relationships>");

    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    );

    owned.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    owned.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    owned.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    ));
    owned.push(("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()));
    owned.push(("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()));
    owned.push(("word/settings.xml".to_owned(), settings_xml.into_bytes()));

    let borrowed: Vec<(String, &[u8])> = owned
        .iter()
        .map(|(p, b)| (p.clone(), b.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open package")
        .0
}

#[test]
fn exports_logical_markdown_with_headings_lists_tables_links_media_and_footnotes() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                <w:rPr><w:b/></w:rPr>
              </w:style>
              <w:style w:type="paragraph" w:styleId="Heading2">
                <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
              </w:style>
            </w:styles>"#
    );
    let numbering_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:numbering xmlns:w="{WML_NS}">
              <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="o"/></w:lvl>
              </w:abstractNum>
              <w:abstractNum w:abstractNumId="2">
                <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
                <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%2."/></w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
              <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
            </w:numbering>"#
    );
    let footnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:footnotes xmlns:w="{WML_NS}">
              <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
              <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
              <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Footnote explanation.</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="{WPS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Main Title</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub Title</w:t></w:r></w:p>
                <w:p>
                  <w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> bold </w:t></w:r>
                  <w:r><w:rPr><w:i/></w:rPr><w:t>ital</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:rPr><w:strike/></w:rPr><w:t>old</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:rPr><w:rFonts w:ascii="Courier New"/></w:rPr><w:t>fn()</w:t></w:r>
                  <w:ins w:id="1" w:author="a"><w:r><w:t xml:space="preserve"> kept</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="a"><w:r><w:delText>deleted</w:delText></w:r></w:del>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r>
                  <w:r><w:footnoteReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                  <w:hyperlink r:id="rId10"><w:r><w:t>Safe</w:t></w:r></w:hyperlink>
                  <w:r><w:t xml:space="preserve"> and </w:t></w:r>
                  <w:hyperlink r:id="rId11"><w:r><w:t>Unsafe</w:t></w:r></w:hyperlink>
                </w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet A</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet Nested</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>First</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>SubFirst</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Second</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Col | One</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Col Two</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Line 1</w:t></w:r></w:p><w:p><w:r><w:t>Line 2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>42</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="9525" cy="9525"/>
                        <wp:docPr id="1" name="image1.png" descr="Sample Diagram"/>
                        <a:graphic>
                          <a:graphicData uri="{PIC_NS}">
                            <pic:pic>
                              <pic:nvPicPr><pic:cNvPr id="1" name="image1.png"/><pic:cNvPicPr/></pic:nvPicPr>
                              <pic:blipFill><a:blip r:embed="rId12"/></pic:blipFill>
                            </pic:pic>
                          </a:graphicData>
                        </a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="914400" cy="457200"/>
                        <wp:docPr id="2" name="BoxShape" descr="Diagram Box"/>
                        <a:graphic>
                          <a:graphicData uri="{WPS_NS}">
                            <wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Shape text</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp>
                          </a:graphicData>
                        </a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
                <w:p>
                  <m:oMath><m:r><m:t>x+y</m:t></m:r></m:oMath>
                </w:p>
              </w:body>
            </w:document>"#
    );

    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/ok" TargetMode="External"/><Relationship Id="rId11" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/><Relationship Id="rId12" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId13" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
    );

    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        Some(&numbering_xml),
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/media/image1.png",
                content_type: "",
                bytes: TINY_PNG_BYTES,
            },
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.as_bytes(),
            },
        ],
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let sidecar_opts = ExportOptions {
        markdown: MarkdownExportOptions {
            embed_media_as_data_uri: false,
            ..MarkdownExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let out = export_document_to_markdown(&ctx, &sidecar_opts).expect("export logical markdown");

    assert_logical_markdown_assertions(&out);
}

fn assert_logical_markdown_assertions(out: &MarkdownExportOutput) {
    let expected_snippets = [
        "# Main Title",
        "## Sub Title",
        "**bold**",
        "*ital*",
        "~~old~~",
        "`fn()`",
        "kept",
        "[Safe](https://example.org/ok)",
        "Unsafe",
        "- Bullet A",
        "  - Bullet Nested",
        "1. First",
        "   1. SubFirst",
        "2. Second",
        r"| Col \| One | Col Two |",
        "| --- | ---: |",
        "| Line 1<br>Line 2 | 42 |",
        "![Sample Diagram](media/img-001.png)",
        "[^1]",
        "[^1]: Footnote explanation.",
        "Shape text",
        "x+y",
    ];
    for snippet in expected_snippets {
        assert!(
            out.markdown.contains(snippet),
            "missing `{snippet}` in:\n{}",
            out.markdown
        );
    }
    for forbidden in ["deleted", "hidden", "javascript:"] {
        assert!(!out.markdown.contains(forbidden));
    }

    assert_eq!(out.media.len(), 1);
    assert_eq!(out.media[0].path, "media/img-001.png");
    assert_eq!(out.media[0].mime_type, "image/png");
    assert_eq!(out.media[0].bytes.as_ref(), TINY_PNG_BYTES);
    assert_eq!(out.media[0].sha256_hex, sha256_hex(TINY_PNG_BYTES));

    let loss_count = out
        .warnings
        .iter()
        .filter(|w| w.kind == ImportWarningKind::Loss)
        .count();
    assert!(
        loss_count >= 3,
        "expected Loss warnings for unsafe URL, vector shape, and OMML, got {:?}",
        out.warnings
    );
}

#[test]
fn exports_per_page_projections_using_layout_and_keeps_headers_out_of_logical() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let header_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Confidential Header Banner</w:t></w:r></w:p></w:hdr>"#
    );
    let footer_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">Footer Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
    );

    let long_text: String = (1..=350)
        .map(|i| format!("word{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:r><w:t>{long_text}</w:t></w:r></w:p>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rId10"/>
                  <w:footerReference w:type="default" r:id="rId11"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId11" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
    );

    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                bytes: header_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                bytes: footer_xml.as_bytes(),
            },
        ],
    );

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout 2-page doc");
    assert!(
        layout.pages.len() >= 2,
        "expected at least 2 pages, got {}",
        layout.pages.len()
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export per-page markdown");

    assert!(!out.markdown.contains("Confidential Header Banner"));
    assert!(!out.markdown.contains("Footer Page"));
    assert!(out.markdown.contains(&long_text));

    assert_eq!(out.pages.len(), layout.pages.len());
    assert_eq!(out.pages[0].page_number, 1);
    assert_eq!(out.pages[1].page_number, 2);
    assert_eq!(
        out.pages[0].header_markdown.as_deref(),
        Some("Confidential Header Banner")
    );
    assert_eq!(
        out.pages[0].footer_markdown.as_deref(),
        Some("Footer Page 1")
    );
    assert_eq!(
        out.pages[1].footer_markdown.as_deref(),
        Some("Footer Page 2")
    );
    assert!(out.pages[0].markdown.contains("word001"));
    assert!(!out.pages[0].markdown.contains("word350"));
    assert!(!out.pages[1].markdown.contains("word001"));
    let last_page = out.pages.last().expect("last page");
    assert!(last_page.markdown.contains("word350"));
    assert!(!last_page.markdown.contains("word001"));
    for i in 1..=350 {
        let token = format!("word{i:03}");
        assert!(
            out.pages.iter().any(|p| p.markdown.contains(&token)),
            "missing token {token} across split pages"
        );
    }

    let no_hf_out = export_document_to_markdown(
        &ctx,
        &ExportOptions {
            markdown: MarkdownExportOptions {
                include_headers_footers: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        },
    )
    .expect("export without headers/footers");
    assert!(no_hf_out.pages[0].header_markdown.is_none());
    assert!(no_hf_out.pages[0].footer_markdown.is_none());

    let no_pages_out = export_document_to_markdown(
        &ctx,
        &ExportOptions {
            markdown: MarkdownExportOptions {
                include_pages: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        },
    )
    .expect("export without pages");
    assert!(no_pages_out.pages.is_empty());
}

#[test]
fn nested_table_linearizes_cleanly_with_loss_warning() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Outer A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Outer B</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc>
                      <w:p><w:r><w:t>Before</w:t></w:r></w:p>
                      <w:tbl>
                        <w:tr>
                          <w:tc><w:p><w:r><w:t>Inner 1</w:t></w:r></w:p></w:tc>
                          <w:tc><w:p><w:r><w:t>Inner 2</w:t></w:r></w:p></w:tc>
                        </w:tr>
                      </w:tbl>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>Right Cell</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out =
        export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export nested table");

    assert!(out.markdown.contains("| Outer A | Outer B |"));
    assert!(out.markdown.contains("Before"));
    assert!(out.markdown.contains("Inner 1"));
    assert!(out.markdown.contains("Inner 2"));
    assert!(out.markdown.contains("Right Cell"));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("nested table")),
        "expected Loss warning for nested table, got {:?}",
        out.warnings
    );
}

#[test]
fn roundtrips_markdown_importer_output_and_registers_builtin_exporter() {
    let png_b64 = BASE64_STANDARD.encode(TINY_PNG_BYTES);
    let md = format!(
        "# Title\n\n\
             Hello **bold** and *italic* and `code` and [link](https://example.com)[^1].\n\n\
             - [x] Done\n\
             - [ ] Todo\n\n\
             > Quoted text\n\n\
             ```\nfn main() {{}}\n```\n\n\
             ![Logo](data:image/png;base64,{png_b64})\n\n\
             [^1]: Note text.\n"
    );
    let imported = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("import markdown");
    let registry = FormatRegistry::with_builtin_codecs();
    assert_eq!(
        registry.capabilities(&FormatId::Markdown),
        CodecCapabilities {
            can_import: true,
            can_export: true,
            lossy_import: true,
            lossy_export: true,
        }
    );

    let ctx = ExportContext {
        package: &imported.package,
        layout: None,
        fonts: None,
    };
    let artifact = registry
        .export_bytes(&FormatId::Markdown, &ctx, &ExportOptions::default())
        .expect("registry export markdown");
    let exported = String::from_utf8(artifact.bytes).expect("utf-8 markdown");
    assert!(exported.contains("# Title"));
    assert!(exported.contains("**bold**"));
    assert!(exported.contains("*italic*"));
    assert!(exported.contains("`code`"));
    assert!(exported.contains("[link](https://example.com)"));
    assert!(exported.contains("- [x] Done"));
    assert!(exported.contains("- [ ] Todo"));
    assert!(exported.contains("> Quoted text"));
    assert!(exported.contains("```\nfn main() {}\n```"));
    assert!(exported.contains(&format!("![Logo](data:image/png;base64,{png_b64})")));
    assert!(exported.contains("[^1]"));
    assert!(exported.contains("[^1]: Note text."));
    assert!(
        artifact.sidecar_media.is_empty(),
        "default export embeds media inline so the file is self-contained"
    );
}

#[test]
fn deduplicates_media_sanitizes_prefix_handles_svg_endnotes_and_cancellation() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let endnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:endnotes xmlns:w="{WML_NS}">
              <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
              <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> Endnote text.</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
    );
    let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="1" name="a.png" descr="First"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="2" name="a.png" descr="Again"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="3" name="v.svg" descr="Vector"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId11"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r><w:endnoteReference w:id="1"/></w:r>
                </w:p>
                <w:p><w:r><w:t>*literal* and `ticks`</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId11" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/><Relationship Id="rId12" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
    );

    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/media/image1.png",
                content_type: "",
                bytes: TINY_PNG_BYTES,
            },
            ExtraPart {
                path: "word/media/vec.svg",
                content_type: "",
                bytes: svg_bytes,
            },
            ExtraPart {
                path: "word/endnotes.xml",
                content_type: CONTENT_TYPE_ENDNOTES,
                bytes: endnotes_xml.as_bytes(),
            },
        ],
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let opts = ExportOptions {
        markdown: MarkdownExportOptions {
            media_dir_prefix: "../assets\\imgs/".to_owned(),
            embed_media_as_data_uri: false,
            ..MarkdownExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let out = export_document_to_markdown(&ctx, &opts).expect("export dedup + svg + endnotes");
    assert_eq!(out.media.len(), 2);
    assert_eq!(out.media[0].path, "assets/imgs/img-001.png");
    assert_eq!(out.media[1].path, "assets/imgs/img-002.svg");
    assert_eq!(out.media[1].mime_type, "image/svg+xml");
    assert!(out.markdown.contains("![First](assets/imgs/img-001.png)"));
    assert!(out.markdown.contains("![Again](assets/imgs/img-001.png)"));
    assert!(out.markdown.contains("![Vector](assets/imgs/img-002.svg)"));
    assert!(out.markdown.contains("[^endnote-1]"));
    assert!(out.markdown.contains("[^endnote-1]: Endnote text."));
    assert!(out.markdown.contains(r"\*literal\* and \`ticks\`"));

    let unescaped = export_document_to_markdown(
        &ctx,
        &ExportOptions {
            markdown: MarkdownExportOptions {
                escape_markdown: false,
                extract_media: false,
                include_footnotes: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        },
    )
    .expect("export unescaped without media/footnotes");
    assert!(unescaped.media.is_empty());
    assert!(!unescaped.markdown.contains("[^endnote-1]"));
    assert!(unescaped.markdown.contains("*literal* and `ticks`"));

    let token = CancellationToken::new();
    token.cancel();
    let err = DocumentExporter::export(
        &MarkdownExporter,
        &ctx,
        &ExportOptions {
            cancel: token,
            ..ExportOptions::default()
        },
    )
    .expect_err("cancelled export must abort");
    assert_eq!(err, IoError::Cancelled);
}

#[test]
fn embeds_media_as_data_uris_by_default_and_reimport_preserves_images() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    let drawing = |id: u32, descr: &str, rid: &str| {
        format!(
            r#"<w:r><w:drawing><wp:inline><wp:docPr id="{id}" name="img" descr="{descr}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        )
    };
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body><w:p>{}{}</w:p><w:p>{}</w:p></w:body></w:document>"#,
        drawing(1, "First", "rId10"),
        drawing(2, "Again", "rId10"),
        drawing(3, "Vector", "rId11"),
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId11" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[
            ExtraPart {
                path: "word/media/image1.png",
                content_type: "",
                bytes: TINY_PNG_BYTES,
            },
            ExtraPart {
                path: "word/media/vec.svg",
                content_type: "",
                bytes: svg_bytes,
            },
        ],
    );
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };

    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export with embedded media");
    let png_uri = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(TINY_PNG_BYTES)
    );
    let svg_uri = format!(
        "data:image/svg+xml;base64,{}",
        BASE64_STANDARD.encode(svg_bytes)
    );
    assert!(
        out.media.is_empty(),
        "embedded mode must not emit sidecar files"
    );
    assert!(out.markdown.contains(&format!("![First]({png_uri})")));
    assert!(out.markdown.contains(&format!("![Again]({png_uri})")));
    assert!(out.markdown.contains(&format!("![Vector]({svg_uri})")));

    // A byte-only reload must recover the raster image, and re-saving must be stable.
    let reimported = import_markdown_to_package(out.markdown.as_bytes(), &ImportOptions::default())
        .expect("reimport embedded markdown");
    let reimported_ctx = ExportContext {
        package: &reimported.package,
        layout: None,
        fonts: None,
    };
    let resaved = export_document_to_markdown(&reimported_ctx, &ExportOptions::default())
        .expect("re-export reimported markdown");
    assert_eq!(resaved.markdown.matches(png_uri.as_str()).count(), 2);
}

#[test]
fn build_data_uri_encodes_mime_and_base64_payload() {
    assert_eq!(
        super::build_data_uri("image/gif", b"GIF89a"),
        "data:image/gif;base64,R0lGODlh"
    );
    assert_eq!(
        super::build_data_uri("image/png", b""),
        "data:image/png;base64,"
    );
}

#[test]
fn markdown_exporter_supports_sidecar_opt_in_and_default_data_uri() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body><w:p><w:r><w:drawing><wp:inline><wp:docPr id="1" name="img" descr="Tiny"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    let doc_rels_extra =
        format!(r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/>"#);
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/media/image1.png",
            content_type: "",
            bytes: TINY_PNG_BYTES,
        }],
    );
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };

    let embedded = DocumentExporter::export(&MarkdownExporter, &ctx, &ExportOptions::default())
        .expect("default embedded artifact");
    assert!(embedded.sidecar_media.is_empty());
    let embedded_md = String::from_utf8(embedded.bytes).expect("utf8");
    assert!(embedded_md.contains("data:image/png;base64,"));

    let sidecar_opts = ExportOptions {
        markdown: MarkdownExportOptions {
            embed_media_as_data_uri: false,
            media_dir_prefix: "assets".to_owned(),
            ..MarkdownExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let sidecar =
        DocumentExporter::export(&MarkdownExporter, &ctx, &sidecar_opts).expect("sidecar artifact");
    assert_eq!(sidecar.sidecar_media.len(), 1);
    assert_eq!(sidecar.sidecar_media[0].path, "assets/img-001.png");
    assert_eq!(sidecar.sidecar_media[0].bytes.as_ref(), TINY_PNG_BYTES);
    let sidecar_md = String::from_utf8(sidecar.bytes).expect("utf8");
    assert!(sidecar_md.contains("![Tiny](assets/img-001.png)"));
}

#[test]
fn omml_in_split_paragraph_survives_page_boundaries_without_duplication() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let head_words: String = (1..=160)
        .map(|i| format!("head{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let tail_words: String = (1..=160)
        .map(|i| format!("tail{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <m:oMath><m:r><m:t>alpha+beta</m:t></m:r></m:oMath>
                  <w:r><w:t xml:space="preserve"> {head_words} </w:t></w:r>
                  <m:oMath><m:r><m:t>gamma+delta</m:t></m:r></m:oMath>
                  <w:r><w:t xml:space="preserve"> {tail_words}</w:t></w:r>
                </w:p>
                <w:sectPr>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout split math doc");
    assert!(layout.pages.len() >= 2);

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export split math doc");
    let alpha_pages: usize = out
        .pages
        .iter()
        .filter(|p| p.markdown.contains("`alpha+beta`"))
        .count();
    let gamma_pages: usize = out
        .pages
        .iter()
        .filter(|p| p.markdown.contains("`gamma+delta`"))
        .count();
    assert_eq!(
        alpha_pages, 1,
        "expected alpha+beta on page 1 only: {:?}",
        out.pages
    );
    assert!(out.pages[0].markdown.contains("`alpha+beta`"));
    assert_eq!(
        gamma_pages, 1,
        "expected gamma+delta on one page only: {:?}",
        out.pages
    );

    let dummy_el = &pkg.main_part().root;
    let math_at_5 = InlineAtom::Math {
        elem: dummy_el,
        utf16_start: 5,
        hyperlink: None,
    };
    let math_at_10 = InlineAtom::Math {
        elem: dummy_el,
        utf16_start: 10,
        hyperlink: None,
    };
    assert_eq!(
        slice_atoms_by_utf16(vec![math_at_5.clone(), math_at_10], 5, 10, None).len(),
        1
    );
    assert_eq!(
        slice_atoms_by_utf16(
            vec![
                math_at_5,
                InlineAtom::Math {
                    elem: dummy_el,
                    utf16_start: 6,
                    hyperlink: None,
                }
            ],
            5,
            5,
            None
        )
        .len(),
        1
    );
}

#[test]
fn per_page_export_does_not_duplicate_body_warnings_or_exhaust_cap() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let header_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:hdr xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
              <w:p>
                <w:r><w:drawing><wp:inline><wp:docPr id="9" name="HeaderShape"/><a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>HdrBanner</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
              </w:p>
            </w:hdr>"#
    );
    let filler: String = (1..=350)
        .map(|i| format!("tok{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <w:hyperlink r:id="rId10"><w:r><w:t>BadLink</w:t></w:r></w:hyperlink>
                  <w:r><w:t xml:space="preserve"> {filler} </w:t></w:r>
                  <m:oMath><m:r><m:t>x+1</m:t></m:r></m:oMath>
                </w:p>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rId11"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/><Relationship Id="rId11" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/header1.xml",
            content_type: CONTENT_TYPE_HEADER,
            bytes: header_xml.as_bytes(),
        }],
    );
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout 3-page warning doc");
    assert!(layout.pages.len() >= 3);

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let opts = ExportOptions {
        limits: ResourceLimits {
            max_warnings: 3,
            ..ResourceLimits::DEFAULT
        },
        ..ExportOptions::default()
    };
    let out = export_document_to_markdown(&ctx, &opts).expect("export warning cap doc");
    let link_warns = out
        .warnings
        .iter()
        .filter(|w| w.message.contains("hyperlink"))
        .count();
    let omml_warns = out
        .warnings
        .iter()
        .filter(|w| w.message.contains("OMML"))
        .count();
    let hdr_warns = out
        .warnings
        .iter()
        .filter(|w| w.part.as_deref() == Some("word/header1.xml"))
        .count();
    assert_eq!(link_warns, 1, "warnings: {:?}", out.warnings);
    assert_eq!(omml_warns, 1, "warnings: {:?}", out.warnings);
    assert_eq!(hdr_warns, 1, "warnings: {:?}", out.warnings);
    assert!(
        !out.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Truncated),
        "warnings must not truncate: {:?}",
        out.warnings
    );
}

#[test]
fn run_level_alternate_content_preserves_fallback_and_depth() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let mut deeply_nested = String::from("<w:t>TooDeep</w:t>");
    for _ in 0..=MAX_INLINE_DEPTH {
        deeply_nested = format!(
            "<mc:AlternateContent><mc:Fallback>{deeply_nested}</mc:Fallback></mc:AlternateContent>"
        );
    }
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:v="{VML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:rPr><w:b/></w:rPr>
                    <mc:AlternateContent>
                      <mc:Fallback>
                        <mc:AlternateContent>
                          <mc:Fallback>
                            <w:t xml:space="preserve">fb </w:t>
                            <w:sym w:font="Symbol" w:char="00B1"/>
                            <w:noBreakHyphen/>
                            <w:t xml:space="preserve">end</w:t>
                          </mc:Fallback>
                        </mc:AlternateContent>
                        <w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>PictBox</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>
                      </mc:Fallback>
                    </mc:AlternateContent>
                  </w:r>
                </w:p>
                <w:p>
                  <w:r>{deeply_nested}</w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export alternate content");
    assert!(
        out.markdown.contains("**fb ±\u{2011}end**"),
        "got:\n{}",
        out.markdown
    );
    assert!(
        out.markdown.contains("PictBox"),
        "missing PictBox fallback in:\n{}",
        out.markdown
    );
    assert!(
        !out.markdown.contains("TooDeep"),
        "depth cap must drop overly deep nested AlternateContent:\n{}",
        out.markdown
    );
}

#[test]
fn markdown_export_evaluates_choice_requires_and_process_content() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{}" xmlns:ext="urn:example:ext" xmlns:qual="urn:example:qual"
              mc:Ignorable="ext qual" mc:ProcessContent="ext:* qual:keep">
              <w:body>
                <ext:blockWrap>
                  <w:p>
                    <ext:inline><w:r><w:t xml:space="preserve">Wildcard </w:t></w:r></ext:inline>
                    <qual:keep><w:r><w:t xml:space="preserve">Qualified </w:t></w:r></qual:keep>
                    <qual:drop><w:r><w:t>Dropped </w:t></w:r></qual:drop>
                    <mc:AlternateContent>
                      <mc:Choice Requires="ext"><w:r><w:t>UnknownChoice</w:t></w:r></mc:Choice>
                      <mc:Choice Requires="wps"><w:r><w:t>SelectedChoice</w:t></w:r></mc:Choice>
                      <mc:Fallback><w:r><w:t>IgnoredFallback</w:t></w:r></mc:Fallback>
                    </mc:AlternateContent>
                  </w:p>
                </ext:blockWrap>
              </w:body>
            </w:document>"#,
        rocx_store::WPS_NS
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
    assert!(
        out.markdown.contains("Wildcard Qualified SelectedChoice"),
        "{}",
        out.markdown
    );
    assert!(!out.markdown.contains("UnknownChoice"), "{}", out.markdown);
    assert!(
        !out.markdown.contains("IgnoredFallback"),
        "{}",
        out.markdown
    );
    assert!(!out.markdown.contains("Dropped"), "{}", out.markdown);
}

#[test]
fn markdown_export_and_loss_scan_propagate_mce_scope_to_cells_and_wrappers() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:rootext="urn:example:root-ext" xmlns:dropext="urn:example:drop-ext"
              mc:Ignorable="rootext dropext" mc:ProcessContent="rootext:*">
              <w:body xmlns:bext="urn:example:body-ext" mc:Ignorable="bext" mc:ProcessContent="bext:*">
                <w:sdt xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
                  <w:sdtContent>
                    <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
                      <bext:outer xmlns:wrapext="urn:example:wrap-ext" mc:Ignorable="wrapext" mc:ProcessContent="wrapext:*">
                        <w:p>
                          <sdtext:keep><insext:keep><wrapext:keep><w:r><w:t>WrapperChain</w:t></w:r></wrapext:keep></insext:keep></sdtext:keep>
                        </w:p>
                      </bext:outer>
                    </w:ins>
                  </w:sdtContent>
                </w:sdt>
                <w:tbl>
                  <w:tr>
                    <w:tc>
                      <rootext:cellKeep>
                        <w:p>
                          <w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>CellKeep</w:t></w:r>
                          <w:r><w:footnoteReference w:id="1"/></w:r>
                        </w:p>
                      </rootext:cellKeep>
                      <dropext:cellDrop>
                        <w:p><w:r><w:t>CellDrop</w:t></w:r></w:p>
                        <w:drawing/>
                      </dropext:cellDrop>
                    </w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:footnotes xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:fext="urn:example:fn-ext"
              mc:Ignorable="fext" mc:ProcessContent="fext:*">
              <w:footnote w:id="1">
                <w:sdt xmlns:fnsdt="urn:example:fn-sdt" mc:Ignorable="fnsdt" mc:ProcessContent="fnsdt:*">
                  <w:sdtContent>
                    <w:p><fext:a><fnsdt:b><w:r><w:t>NoteScope</w:t></w:r></fnsdt:b></fext:a></w:p>
                  </w:sdtContent>
                </w:sdt>
              </w:footnote>
            </w:footnotes>"#
    );
    let doc_rels_extra =
        format!(r#"<Relationship Id="rId13" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#);
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/footnotes.xml",
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.as_bytes(),
        }],
    );

    // Loss scan inside table cell must unwrap rootext:* (revealing color) and drop dropext:* (omitting drawing).
    let loss = inspect_markdown_save_loss(&pkg);
    assert!(
        loss.categories
            .contains(&MarkdownLossCategory::ColorsAndHighlighting),
        "expected color loss inside rootext:cellKeep in table cell; got {:?}",
        loss.categories
    );
    assert!(
        !loss.categories.contains(&MarkdownLossCategory::RichObjects),
        "ignored dropext:cellDrop inside table cell must not trigger RichObjects; got {:?}",
        loss.categories
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
    assert!(out.markdown.contains("WrapperChain"), "{}", out.markdown);
    assert!(out.markdown.contains("CellKeep"), "{}", out.markdown);
    assert!(out.markdown.contains("NoteScope"), "{}", out.markdown);
    assert!(!out.markdown.contains("CellDrop"), "{}", out.markdown);
}

#[test]
fn escapes_line_starts_after_hard_breaks_setext_runs_and_omml_pipes_in_tables() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:t>Before</w:t>
                    <w:br/><w:t>- item</w:t>
                    <w:br/><w:t># head</w:t>
                    <w:br/><w:t>&gt; quote</w:t>
                    <w:br/><w:t>1. num</w:t>
                    <w:br/><w:t>---</w:t>
                    <w:br/><w:t>===</w:t>
                  </w:r>
                </w:p>
                <w:p><w:r><w:t>---</w:t></w:r></w:p>
                <w:p><w:r><w:t>===</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Expr</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Val</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><m:oMath><m:r><m:t>|x|</m:t></m:r></m:oMath></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>ok</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export escaped lines and omml pipe table");
    for snippet in [
        "Before  \n\\- item  \n\\# head  \n\\> quote  \n1\\. num  \n\\---  \n\\===",
        "\n\n\\---\n\n\\===\n\n",
        r"| `\|x\|` | ok |",
    ] {
        assert!(
            out.markdown.contains(snippet),
            "missing `{snippet}` in:\n{}",
            out.markdown
        );
    }
}

#[test]
fn complex_fields_hyperlink_and_page_numpages_render_and_sanitize() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let footer_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:ftr xmlns:w="{WML_NS}">
              <w:p>
                <w:r><w:t xml:space="preserve">Pg </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>0</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:t xml:space="preserve"> of </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> NUMPAGES </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>0</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
            </w:ftr>"#
    );
    let filler: String = (1..=350)
        .map(|i| format!("cell{i:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> HYPERLINK "https://example.org/docs" </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>ComplexOk</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> HYPERLINK "javascript:alert(1)" </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>ComplexBad</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:del w:id="1" w:author="a"><w:r><w:delInstrText xml:space="preserve"> HYPERLINK "https://deleted.example" </w:delInstrText><w:delText>DeletedField</w:delText></w:r></w:del>
                </w:p>
                <w:p>
                  <w:r><w:t xml:space="preserve">BodyPage </w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>42</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:t xml:space="preserve"> {filler}</w:t></w:r>
                </w:p>
                <w:sectPr>
                  <w:footerReference w:type="default" r:id="rId10"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let doc_rels_extra =
        format!(r#"<Relationship Id="rId10" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#);
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &doc_rels_extra,
        &[ExtraPart {
            path: "word/footer1.xml",
            content_type: CONTENT_TYPE_FOOTER,
            bytes: footer_xml.as_bytes(),
        }],
    );
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout complex fields doc");
    let total = layout.pages.len();
    assert!(total >= 2);

    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default())
        .expect("export complex fields");

    assert!(
        out.markdown
            .contains("[ComplexOk](https://example.org/docs)"),
        "missing safe complex hyperlink in:\n{}",
        out.markdown
    );
    assert!(out.markdown.contains("ComplexBad"));
    assert!(!out.markdown.contains("javascript:"));
    assert!(!out.markdown.contains("DeletedField"));
    assert!(out.markdown.contains("BodyPage 42"));
    assert!(
        out.pages[0]
            .markdown
            .contains("[ComplexOk](https://example.org/docs)")
    );
    assert!(out.pages[0].markdown.contains("BodyPage 1"));
    assert_eq!(
        out.pages[0].footer_markdown.as_deref(),
        Some(format!("Pg 1 of {total}").as_str())
    );
    assert_eq!(
        out.pages[1].footer_markdown.as_deref(),
        Some(format!("Pg 2 of {total}").as_str())
    );
    let field_link_warns = out
        .warnings
        .iter()
        .filter(|w| w.kind == ImportWarningKind::Loss && w.message.contains("HYPERLINK field URL"))
        .count();
    assert_eq!(field_link_warns, 1, "warnings: {:?}", out.warnings);
}

#[test]
fn inspect_markdown_save_loss_has_zero_false_positives_on_blank_normal_and_imported_markdown() {
    let blank_pkg = OoxmlPackage::new_blank();
    let blank_insp = inspect_markdown_save_loss(&blank_pkg);
    assert!(!blank_insp.has_unsupported_formatting(), "{blank_insp:?}");

    let normal_pkg = rocx_store::embedded_default_normal_dotx();
    let normal_insp = inspect_markdown_save_loss(&normal_pkg);
    assert!(!normal_insp.has_unsupported_formatting(), "{normal_insp:?}");

    let md = "\
# H1 Heading

## H2 Heading

### H3 Heading

#### H4 Heading

##### H5 Heading

###### H6 Heading

Paragraph with **bold**, *italic*, ~~strike~~, `inline code`, and [link](https://example.org).

> Blockquote with *emphasis* and [^fn1]

---

```rust
fn main() { println!(\"hello\"); }
```

- Bullet item
  1. Nested ordered
  - [x] Done task
  - [ ] Open task

| Left | Center | Right |
| :--- | :---: | ---: |
| a | b | c |

[^fn1]: Footnote body text
";
    let imported = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("import rich markdown");
    let md_insp = inspect_markdown_save_loss(&imported.package);
    assert!(
        !md_insp.has_unsupported_formatting(),
        "freshly imported Markdown must report zero loss categories, got {md_insp:?}"
    );
}

#[test]
fn inspect_markdown_save_loss_detects_all_nine_categories() {
    let base_styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let custom_styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="FancyPara"><w:name w:val="Fancy Para"/><w:basedOn w:val="Normal"/></w:style><w:style w:type="character" w:styleId="FancyChar"><w:name w:val="Fancy Char"/></w:style><w:style w:type="table" w:styleId="FancyTable"><w:name w:val="Fancy Table"/></w:style></w:styles>"#
    );

    // 1) FontsAndSizes + ColorsAndHighlighting + CharacterFormatting
    let doc_inline = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="28"/><w:color w:val="FF0000"/><w:u w:val="single"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>Styled</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let inline_pkg = build_custom_package(&doc_inline, &base_styles, None, "", &[]);
    let inline_cats = inspect_markdown_save_loss(&inline_pkg).categories;
    assert!(inline_cats.contains(&MarkdownLossCategory::FontsAndSizes));
    assert!(inline_cats.contains(&MarkdownLossCategory::ColorsAndHighlighting));
    assert!(inline_cats.contains(&MarkdownLossCategory::CharacterFormatting));
    assert_eq!(inline_cats.len(), 3, "{inline_cats:?}");

    // 2) ParagraphFormatting
    let doc_para = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:jc w:val="center"/><w:ind w:firstLine="720"/><w:spacing w:before="240"/></w:pPr><w:r><w:t>Centered</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let para_pkg = build_custom_package(&doc_para, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&para_pkg).categories,
        vec![MarkdownLossCategory::ParagraphFormatting]
    );

    // 3) CustomStyles + TableFormatting
    let doc_table = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="FancyPara"/></w:pPr><w:r><w:t>Custom</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr><w:tblStyle w:val="FancyTable"/><w:tblBorders><w:top w:val="double" w:sz="12" w:color="112233"/></w:tblBorders></w:tblPr>
                  <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vAlign w:val="center"/><w:shd w:val="clear" w:fill="DDEBF7"/></w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let tbl_pkg = build_custom_package(&doc_table, &custom_styles, None, "", &[]);
    let tbl_cats = inspect_markdown_save_loss(&tbl_pkg).categories;
    assert_eq!(
        tbl_cats,
        vec![
            MarkdownLossCategory::CustomStyles,
            MarkdownLossCategory::TableFormatting,
        ]
    );

    // 4) PageLayoutAndHeaders (landscape + non-default margin + header)
    let doc_page = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Body</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="720" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let page_pkg = build_custom_package(&doc_page, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&page_pkg).categories,
        vec![MarkdownLossCategory::PageLayoutAndHeaders]
    );

    // 5) ReviewAndAnnotations (tracked change + bookmark)
    let doc_rev = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:bookmarkStart w:id="1" w:name="Sec1"/><w:ins w:id="2" w:author="a"><w:r><w:t>Inserted</w:t></w:r></w:ins><w:bookmarkEnd w:id="1"/></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rev_pkg = build_custom_package(&doc_rev, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&rev_pkg).categories,
        vec![MarkdownLossCategory::ReviewAndAnnotations]
    );

    // 6) RichObjects (OMML equation / drawing)
    let doc_rich = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rich_pkg = build_custom_package(&doc_rich, &base_styles, None, "", &[]);
    assert_eq!(
        inspect_markdown_save_loss(&rich_pkg).categories,
        vec![MarkdownLossCategory::RichObjects]
    );
}

#[test]
fn markdown_loss_category_identifiers_and_notes_headers_scan() {
    let all = [
        MarkdownLossCategory::FontsAndSizes,
        MarkdownLossCategory::ColorsAndHighlighting,
        MarkdownLossCategory::CharacterFormatting,
        MarkdownLossCategory::ParagraphFormatting,
        MarkdownLossCategory::CustomStyles,
        MarkdownLossCategory::TableFormatting,
        MarkdownLossCategory::PageLayoutAndHeaders,
        MarkdownLossCategory::ReviewAndAnnotations,
        MarkdownLossCategory::RichObjects,
    ];
    let mut keys = std::collections::BTreeSet::new();
    for cat in all {
        assert!(!cat.as_str().is_empty());
        assert!(cat.i18n_key().starts_with("markdownSave.loss."));
        assert!(keys.insert(cat.as_str()));
    }

    let blank_insp = inspect_markdown_save_loss(&OoxmlPackage::new_blank());
    assert!(!blank_insp.has_unsupported_formatting());

    let base_styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_multi_sect = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>S1</w:t></w:r></w:p>
                <w:p><w:del w:id="1" w:author="b"><w:r><w:delText>removed</w:delText></w:r></w:del><w:commentRangeStart w:id="2"/><w:r><w:t>c</w:t></w:r><w:commentRangeEnd w:id="2"/></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Text</w:t></w:r></w:p></w:hdr>"#
    );
    let notes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>Red note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
    );
    let pkg = build_custom_package(
        &doc_multi_sect,
        &base_styles,
        None,
        &rels_extra,
        &[
            ExtraPart {
                path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                bytes: hdr_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: notes_xml.as_bytes(),
            },
        ],
    );
    let insp = inspect_markdown_save_loss(&pkg);
    assert!(insp.has_unsupported_formatting());
    assert!(
        insp.categories
            .contains(&MarkdownLossCategory::PageLayoutAndHeaders)
    );
    assert!(
        insp.categories
            .contains(&MarkdownLossCategory::ReviewAndAnnotations)
    );
    assert!(
        insp.categories
            .contains(&MarkdownLossCategory::ColorsAndHighlighting)
    );
}

#[test]
fn export_markdown_covers_blocks_omml_symbols_urls_and_options() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading6"><w:name w:val="heading 6"/></w:style>
              <w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/></w:style>
              <w:style w:type="paragraph" w:styleId="CodeBlock"><w:name w:val="Code Block"/></w:style>
              <w:style w:type="character" w:styleId="InlineCode"><w:name w:val="Inline Code"/></w:style>
            </w:styles>"#
    );
    let numbering_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:numbering xmlns:w="{WML_NS}">
              <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                <w:lvl w:ilvl="8"><w:start w:val="5"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%9."/></w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading6"/></w:pPr><w:r><w:t>Deep Head</w:t></w:r></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="8"/></w:pPr><w:r><w:t>Clamped Head</w:t></w:r></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="9"/></w:pPr><w:r><w:t>Outline9 Body 😀</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CodeBlock"/></w:pPr><w:r><w:t>let x = `a`;</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CodeBlock"/></w:pPr><w:r><w:t>let y = 2;</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t>Quote 1</w:t><w:br/><w:t>Quote 2</w:t></w:r></w:p>
                <w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr></w:pPr></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>☑ Checked</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>☐ Unchecked</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="12"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Clamped List</w:t></w:r></w:p>
                <w:p>
                  <w:r><w:rPr><w:rStyle w:val="InlineCode"/></w:rPr><w:t>`ticks`</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> gap </w:t></w:r>
                  <w:r><w:rPr><w:rFonts w:ascii="Consolas"/></w:rPr><w:t>mono</w:t></w:r>
                  <w:r><w:sym w:font="Symbol" w:char="F0B7"/></w:r>
                  <w:hyperlink r:id="rIdUrl"><w:r><w:t>Link (here)</w:t></w:r></w:hyperlink>
                </w:p>
                <w:p><m:oMath>
                  <m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f>
                  <m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup>
                  <m:sSub><m:e><m:r><m:t>y</m:t></m:r></m:e><m:sub><m:r><m:t>0</m:t></m:r></m:sub></m:sSub>
                  <m:sSubSup><m:e><m:r><m:t>z</m:t></m:r></m:e><m:sub><m:r><m:t>i</m:t></m:r></m:sub><m:sup><m:r><m:t>n</m:t></m:r></m:sup></m:sSubSup>
                  <m:rad><m:e><m:r><m:t>9</m:t></m:r></m:e></m:rad>
                </m:oMath></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdUrl" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/a (b)" TargetMode="External"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        Some(&numbering_xml),
        &rels_extra,
        &[],
    );
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let opts = ExportOptions {
        markdown: MarkdownExportOptions {
            include_pages: false,
            include_headers_footers: false,
            extract_media: false,
            media_dir_prefix: "../bad\\prefix".to_owned(),
            embed_media_as_data_uri: false,
            include_footnotes: false,
            escape_markdown: false,
        },
        ..ExportOptions::default()
    };
    let exporter = MarkdownExporter;
    assert_eq!(exporter.format(), FormatId::Markdown);
    assert!(exporter.is_lossy());
    let artifact = exporter.export(&ctx, &opts).expect("export artifact");
    let md = String::from_utf8(artifact.bytes).expect("utf8");
    assert!(md.contains("###### Deep Head"));
    assert!(md.contains("###### Clamped Head"));
    assert!(md.contains("Outline9 Body 😀"));
    assert!(md.contains("```\nlet x = `a`;\nlet y = 2;\n```"));
    assert!(md.contains("> Quote 1  \n> Quote 2") || md.contains("> Quote 1"));
    assert!(md.contains("---"));
    assert!(md.contains("- [x] Checked"));
    assert!(md.contains("- [ ] Unchecked"));
    assert!(md.contains("5. Clamped List"));
    assert!(md.contains("`` `ticks` ``"));
    assert!(md.contains("[Link (here)](https://example.org/a%20%28b%29)"));
    assert!(md.contains("a/b") && md.contains("x^2") && md.contains("sqrt(9)"));
}

#[test]
fn export_markdown_handles_merged_wide_tables_missing_images_and_cancel() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let mut wide_cells = String::new();
    for c in 0..66 {
        let align = match c {
            0 => r#"<w:pPr><w:jc w:val="left"/></w:pPr>"#,
            1 => r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#,
            2 => r#"<w:pPr><w:jc w:val="right"/></w:pPr>"#,
            _ => "",
        };
        let span = if c == 0 {
            r#"<w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr>"#
        } else {
            ""
        };
        let _ = write!(
            wide_cells,
            "<w:tc>{span}<w:p>{align}<w:r><w:t>C{c}|x</w:t></w:r></w:p></w:tc>"
        );
    }
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wp="{WP_NS}" xmlns:wps="{WPS_NS}">
              <w:body>
                <w:tbl>
                  <w:tr>{wide_cells}</w:tr>
                  <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:r><w:t>DeletedRow</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p>
                  <w:r><w:drawing><wp:inline><wp:docPr id="1" name="BadImg" descr="MissingPic"/><a:graphic><a:graphicData><a:blip r:embed="rIdMissing"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:docPr id="2" name="ExtImg" descr="LinkedPic"/><a:graphic><a:graphicData><a:blip r:link="rIdExternal"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:docPr id="3" name="TxtBox"/><wps:txbx><w:txbxContent><w:p><w:r><w:t>BoxText</w:t></w:r></w:p></w:txbxContent></wps:txbx></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdExternal" Type="{REL_TYPE_IMAGE}" Target="https://example.org/img.png" TargetMode="External"/>"#
    );
    let pkg = build_custom_package(&doc_xml, &styles_xml, None, &rels_extra, &[]);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
    assert!(out.markdown.contains("C0\\|x"));
    assert!(!out.markdown.contains("DeletedRow"));
    assert!(out.markdown.contains("MissingPic"));
    assert!(out.markdown.contains("LinkedPic"));
    assert!(out.markdown.contains("BoxText"));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss)
    );

    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancelled_opts = ExportOptions {
        cancel,
        ..ExportOptions::default()
    };
    assert!(matches!(
        export_document_to_markdown(&ctx, &cancelled_opts),
        Err(IoError::Cancelled)
    ));
}

#[test]
fn exports_layout_pages_with_tables_nested_tables_omml_and_notes_with_headers() {
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:r><w:t>Body text</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Left</w:t></w:r><m:oMath><m:r><m:t>y=2</m:t></m:r></m:oMath></w:p></w:tc>
                    <w:tc>
                      <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>InnerCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    </w:tc>
                  </w:tr>
                </w:tbl>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rIdHdr"/>
                  <w:footerReference w:type="default" r:id="rIdFtr"/>
                  <w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
    );
    let hdr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>PageHdr</w:t></w:r></w:p></w:hdr>"#
    );
    let ftr_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>PageFtr</w:t></w:r></w:p></w:ftr>"#
    );
    let fn_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>FootNote1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let en_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>EndNote1</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let rels_extra = format!(
        r#"<Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
               <Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>
               <Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
               <Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
    );
    let pkg = build_custom_package(
        &doc_xml,
        &styles_xml,
        None,
        &rels_extra,
        &[
            ExtraPart {
                path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                bytes: hdr_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                bytes: ftr_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: fn_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/endnotes.xml",
                content_type: CONTENT_TYPE_ENDNOTES,
                bytes: en_xml.as_bytes(),
            },
        ],
    );
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let ctx = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: Some(&fonts),
    };
    let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("md layout");
    assert!(!out.pages.is_empty());
    assert_eq!(out.pages[0].header_markdown.as_deref(), Some("PageHdr"));
    assert_eq!(out.pages[0].footer_markdown.as_deref(), Some("PageFtr"));
    assert!(out.pages[0].markdown.contains("InnerCell"));
    assert!(out.pages[0].markdown.contains("FootNote1"));
    assert!(out.pages[0].markdown.contains("EndNote1"));
}
