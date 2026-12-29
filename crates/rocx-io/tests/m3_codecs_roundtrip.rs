#![forbid(unsafe_code)]

#[path = "../../rocx-paint-ir/tests/common/m2_corpus.rs"]
mod m2_corpus;

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_io::hwpx::package::{HWPX_MIME, sniff_hwpx_zip_magic};
use rocx_io::odt::package::sniff_odt_zip_magic;
use rocx_io::{
    ExportContext, ExportOptions, FormatId, FormatRegistry, ImportOptions, PdfImporter,
    TemplateOpenMode, export_document_to_epub, export_document_to_html, export_document_to_hwpx,
    export_document_to_markdown, export_document_to_odt, export_document_to_pdf,
    export_document_to_plain_text, export_document_to_rtf, import_epub_to_package,
    import_html_to_package, import_hwpx_to_package, import_odt_to_package,
    import_plain_text_to_package, inspect_format_export_loss,
};
use rocx_layout::{LayoutOptions, PackageMetadata, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    CONTENT_TYPE_THEME, NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode,
    OoxmlPackage, PackageKind, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    REL_TYPE_THEME, W14_NS, W15_NS, WML_NS, diff_semantic_digests, list_comments,
    project_final_paragraph_text, read_drop_cap_spec, read_hyphenation_settings,
    read_section_line_numbering, semantic_digest, serialize_ooxml_part,
    validate_package_invariants, write_zip_deterministic,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

struct ExtraPart<'a> {
    path: &'a str,
    content_type: &'a str,
    bytes: &'a [u8],
}

fn build_package_with_parts(
    doc_xml: &str,
    styles_xml: &str,
    extra_rels: &str,
    extra_parts: &[ExtraPart<'_>],
) -> OoxmlPackage {
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let mut overrides = format!(
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut has_png = false;
    for part in extra_parts {
        if part.path.ends_with(".png") {
            has_png = true;
        }
        if !part.content_type.is_empty() {
            overrides.push_str(&format!(
                r#"<Override PartName="/{}" ContentType="{}"/>"#,
                part.path, part.content_type
            ));
        }
    }
    let png_default = if has_png {
        r#"<Default Extension="png" ContentType="image/png"/>"#
    } else {
        ""
    };
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>{png_default}{overrides}</Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>{extra_rels}</Relationships>"#
    );

    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec());
    parts.insert("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    for part in extra_parts {
        parts.insert(part.path.to_owned(), part.bytes.to_vec());
    }

    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("write deterministic zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open built package")
        .0
}

fn sample_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let rgba = if (x + y) % 2 == 0 {
                [31, 78, 121, 255]
            } else {
                [210, 90, 40, 255]
            };
            img.put_pixel(x, y, image::Rgba(rgba));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode sample png");
    out
}

fn collect_kind<'a>(root: &'a OoxmlElement, kind: NodeKind, out: &mut Vec<&'a OoxmlElement>) {
    if root.kind == kind {
        out.push(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            collect_kind(el, kind, out);
        }
    }
}

fn collect_elements<'a>(root: &'a OoxmlElement, local_name: &str, out: &mut Vec<&'a OoxmlElement>) {
    if root.local_name.as_ref() == local_name {
        out.push(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            collect_elements(el, local_name, out);
        }
    }
}

fn paragraph_style_id(p: &OoxmlElement) -> Option<&str> {
    p.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("pStyle"))
        })
        .and_then(|ps| ps.wml_attr("val"))
}

fn body_direct_paragraph_texts(root: &OoxmlElement) -> Vec<String> {
    let body = root
        .children
        .iter()
        .filter_map(|n| n.as_element().map(Arc::as_ref))
        .find(|e| e.is_wml("body"))
        .unwrap_or(root);
    body.children
        .iter()
        .filter_map(|n| n.as_element().map(Arc::as_ref))
        .filter(|e| e.kind == NodeKind::Paragraph)
        .map(project_final_paragraph_text)
        .collect()
}

fn table_rows(tbl: &OoxmlElement) -> Vec<&OoxmlElement> {
    tbl.children
        .iter()
        .filter_map(|n| n.as_element().map(Arc::as_ref))
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect()
}

fn row_cells(tr: &OoxmlElement) -> Vec<&OoxmlElement> {
    tr.children
        .iter()
        .filter_map(|n| n.as_element().map(Arc::as_ref))
        .filter(|e| e.kind == NodeKind::TableCell)
        .collect()
}

fn cell_text(tc: &OoxmlElement) -> String {
    let mut paras = Vec::new();
    collect_kind(tc, NodeKind::Paragraph, &mut paras);
    paras
        .iter()
        .map(|p| project_final_paragraph_text(p))
        .collect::<Vec<_>>()
        .join(" ")
}

fn build_markdown_roundtrip_source_docx() -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading2">
                <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading3">
                <w:name w:val="heading 3"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="2"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="24"/></w:rPr>
            </w:style>
            <w:style w:type="character" w:styleId="InlineCode">
                <w:name w:val="Inline Code"/>
                <w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New"/></w:rPr>
            </w:style>
        </w:styles>"#
    );
    let numbering_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="◦"/></w:lvl>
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
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Footnote note content.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
          <w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Primary Heading</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Secondary Heading</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t>Tertiary Heading</w:t></w:r></w:p>
            <w:p>
              <w:r><w:t xml:space="preserve">Runs: </w:t></w:r>
              <w:r><w:rPr><w:b/></w:rPr><w:t>BoldText</w:t></w:r>
              <w:r><w:t xml:space="preserve"> </w:t></w:r>
              <w:r><w:rPr><w:i/></w:rPr><w:t>ItalicText</w:t></w:r>
              <w:r><w:t xml:space="preserve"> </w:t></w:r>
              <w:r><w:rPr><w:rStyle w:val="InlineCode"/></w:rPr><w:t>code_token</w:t></w:r>
              <w:r><w:t xml:space="preserve"> </w:t></w:r>
              <w:hyperlink r:id="rIdSafe"><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>SafeDocs</w:t></w:r></w:hyperlink>
              <w:r><w:t xml:space="preserve"> </w:t></w:r>
              <w:hyperlink r:id="rIdUnsafe"><w:r><w:t>UnsafeLabel</w:t></w:r></w:hyperlink>
              <w:r><w:footnoteReference w:id="1"/></w:r>
            </w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>BulletTop</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>BulletNested</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>OrderedTop</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>OrderedNested</w:t></w:r></w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
              <w:tr>
                <w:trPr><w:tblHeader/></w:trPr>
                <w:tc><w:p><w:r><w:t>Key</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>100</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
          </w:body>
        </w:document>"#
    );
    let extra_rels = format!(
        r#"<Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdSafe" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/docs" TargetMode="External"/><Relationship Id="rIdUnsafe" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/>"#
    );
    build_package_with_parts(
        &doc_xml,
        &styles_xml,
        &extra_rels,
        &[
            ExtraPart {
                path: "word/numbering.xml",
                content_type: CONTENT_TYPE_NUMBERING,
                bytes: numbering_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.as_bytes(),
            },
        ],
    )
}

fn build_rich_pdf_roundtrip_docx(png_bytes: &[u8]) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="160" w:after="80"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="36"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading2">
                <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="1"/><w:spacing w:before="140" w:after="60"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading3">
                <w:name w:val="heading 3"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="2"/><w:spacing w:before="120" w:after="40"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="24"/></w:rPr>
            </w:style>
        </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
          <w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Architecture Report</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Styled Typography</w:t></w:r></w:p>
            <w:p>
              <w:r><w:t xml:space="preserve">Standard body text with </w:t></w:r>
              <w:r><w:rPr><w:b/></w:rPr><w:t>bold phrase</w:t></w:r>
              <w:r><w:t xml:space="preserve">, </w:t></w:r>
              <w:r><w:rPr><w:i/></w:rPr><w:t>italic phrase</w:t></w:r>
              <w:r><w:t xml:space="preserve">, and </w:t></w:r>
              <w:r><w:rPr><w:color w:val="B22222"/></w:rPr><w:t>crimson accent</w:t></w:r>
              <w:r><w:t xml:space="preserve"> establishing clear body sizing across multiple lines of prose.</w:t></w:r>
            </w:p>
            <w:p><w:r><w:t>Additional normal body paragraph ensuring median body font size remains eleven points for accurate H1 through H3 heading tier detection.</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t>Ruled Span Table</w:t></w:r></w:p>
            <w:tbl>
              <w:tblPr>
                <w:tblW w:w="8640" w:type="dxa"/>
                <w:tblBorders>
                  <w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                  <w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                  <w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                  <w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                  <w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                  <w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                </w:tblBorders>
              </w:tblPr>
              <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="5760" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>MergedHeader</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>StatusHdr</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>VertMerged</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>CellB1</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>CellC1</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>CellB2</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>CellC2</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
            <w:p><w:r><w:t>Separator prose paragraph between ruled and borderless tables.</w:t></w:r></w:p>
            <w:tbl>
              <w:tblPr>
                <w:tblW w:w="8640" w:type="dxa"/>
                <w:tblBorders>
                  <w:top w:val="nil"/><w:left w:val="nil"/><w:bottom w:val="nil"/>
                  <w:right w:val="nil"/><w:insideH w:val="nil"/><w:insideV w:val="nil"/>
                </w:tblBorders>
              </w:tblPr>
              <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Code</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Amount</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Widget</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>W10</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>$12.00</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Gadget</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>G20</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>$34.00</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
            <w:p>
              <w:r>
                <w:drawing>
                  <wp:inline>
                    <wp:extent cx="914400" cy="457200"/>
                    <wp:docPr id="1" name="Diagram"/>
                    <a:graphic>
                      <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                        <pic:pic>
                          <pic:nvPicPr><pic:cNvPr id="1" name="Diagram"/><pic:cNvPicPr/></pic:nvPicPr>
                          <pic:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                          <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
                        </pic:pic>
                      </a:graphicData>
                    </a:graphic>
                  </wp:inline>
                </w:drawing>
              </w:r>
            </w:p>
            <w:p><w:r><w:t>Closing body paragraph after inline figure.</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
          </w:body>
        </w:document>"#
    );
    let extra_rels = format!(
        r#"<Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/diagram.png"/>"#
    );
    build_package_with_parts(
        &doc_xml,
        &styles_xml,
        &extra_rels,
        &[ExtraPart {
            path: "word/media/diagram.png",
            content_type: "",
            bytes: png_bytes,
        }],
    )
}

#[test]
fn format_registry_auto_detects_all_builtin_formats() {
    let registry = FormatRegistry::with_builtin_codecs();

    // 1. .docx
    let doc = OoxmlPackage::new_blank();
    let doc_bytes = doc.to_bytes().expect("serialize blank docx");
    let imported_docx = registry
        .import_with_auto_detect(&doc_bytes, None, None, &ImportOptions::default())
        .expect("auto-detect docx");
    assert_eq!(imported_docx.format, FormatId::Docx);
    assert!(!imported_docx.lossy_source);
    assert_eq!(imported_docx.package.package_kind(), PackageKind::Document);

    // 2. .dotx
    let tpl = OoxmlPackage::new_blank_template();
    let tpl_bytes = tpl.to_bytes().expect("serialize blank dotx");
    let imported_dotx_new = registry
        .import_with_auto_detect(&tpl_bytes, Some("dotx"), None, &ImportOptions::default())
        .expect("auto-detect dotx open as new");
    assert_eq!(imported_dotx_new.format, FormatId::Dotx);
    assert!(!imported_dotx_new.lossy_source);
    assert_eq!(
        imported_dotx_new.package.package_kind(),
        PackageKind::Document
    );

    let imported_dotx_edit = registry
        .import_with_auto_detect(
            &tpl_bytes,
            None,
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.template"),
            &ImportOptions {
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
        )
        .expect("auto-detect dotx edit template");
    assert_eq!(imported_dotx_edit.format, FormatId::Dotx);
    assert_eq!(
        imported_dotx_edit.package.package_kind(),
        PackageKind::Template
    );

    // 3. Markdown
    let md_bytes = b"# Auto Markdown\n\nParagraph text.\n";
    let imported_md = registry
        .import_with_auto_detect(md_bytes, Some(".MD"), None, &ImportOptions::default())
        .expect("auto-detect markdown");
    assert_eq!(imported_md.format, FormatId::Markdown);
    assert!(imported_md.lossy_source);
    imported_md
        .package
        .validate_invariants()
        .expect("valid markdown package");

    // 4. PDF (magic bytes win even over a misleading `.docx` hint)
    let pdf_artifact = registry
        .export_bytes(
            &FormatId::Pdf,
            &ExportContext {
                package: &imported_md.package,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export pdf");
    let imported_pdf = registry
        .import_with_auto_detect(
            &pdf_artifact.bytes,
            Some("docx"),
            None,
            &ImportOptions::default(),
        )
        .expect("auto-detect pdf");
    assert_eq!(imported_pdf.format, FormatId::Pdf);
    assert!(imported_pdf.lossy_source);
    imported_pdf
        .package
        .validate_invariants()
        .expect("valid pdf package");

    // 5. ODT (zip mimetype entry signature wins even over a misleading `.docx` hint)
    let odt_artifact = registry
        .export_bytes(
            &FormatId::Odt,
            &ExportContext {
                package: &imported_md.package,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export odt");
    let imported_odt = registry
        .import_with_auto_detect(
            &odt_artifact.bytes,
            Some("docx"),
            None,
            &ImportOptions::default(),
        )
        .expect("auto-detect odt");
    assert_eq!(imported_odt.format, FormatId::Odt);
    assert!(imported_odt.lossy_source);
    imported_odt
        .package
        .validate_invariants()
        .expect("valid odt package");
}

fn assert_markdown_roundtrip_structure(package: &OoxmlPackage) {
    let doc_root = &package.main_part().root;
    let mut paragraphs = Vec::new();
    collect_kind(doc_root, NodeKind::Paragraph, &mut paragraphs);
    let styles: Vec<Option<&str>> = paragraphs.iter().map(|p| paragraph_style_id(p)).collect();
    for heading in ["Heading1", "Heading2", "Heading3"] {
        assert!(styles.contains(&Some(heading)), "missing {heading}");
    }

    let mut bolds = Vec::new();
    let mut italics = Vec::new();
    let mut r_fonts = Vec::new();
    let mut r_styles = Vec::new();
    let mut num_prs = Vec::new();
    let mut ilvls = Vec::new();
    let mut links = Vec::new();
    let mut note_refs = Vec::new();
    let mut tables = Vec::new();
    collect_elements(doc_root, "b", &mut bolds);
    collect_elements(doc_root, "i", &mut italics);
    collect_elements(doc_root, "rFonts", &mut r_fonts);
    collect_elements(doc_root, "rStyle", &mut r_styles);
    collect_elements(doc_root, "numPr", &mut num_prs);
    collect_elements(doc_root, "ilvl", &mut ilvls);
    collect_kind(doc_root, NodeKind::Hyperlink, &mut links);
    collect_kind(doc_root, NodeKind::NoteReference, &mut note_refs);
    collect_kind(doc_root, NodeKind::Table, &mut tables);

    assert!(!bolds.is_empty(), "expected bold run");
    assert!(!italics.is_empty(), "expected italic run");
    assert!(
        r_fonts
            .iter()
            .any(|f| f.wml_attr("ascii") == Some("Courier New")),
        "expected monospace code font run"
    );
    assert!(
        r_styles
            .iter()
            .any(|s| s.wml_attr("val") == Some("Hyperlink")),
        "expected Hyperlink style (which applies single underline)"
    );
    assert_eq!(links.len(), 1, "only the safe hyperlink must survive");
    assert!(num_prs.len() >= 4, "expected all 4 list items");
    assert!(
        ilvls.iter().any(|e| e.wml_attr("val") == Some("0"))
            && ilvls.iter().any(|e| e.wml_attr("val") == Some("1")),
        "expected nested list levels 0 and 1"
    );
    assert_eq!(note_refs.len(), 1, "expected preserved footnote reference");
    assert_eq!(tables.len(), 1, "expected preserved table");
    assert!(cell_text(row_cells(table_rows(tables[0])[1])[0]).contains("Alpha"));
}

fn assert_markdown_roundtrip_parts_and_links(package: &OoxmlPackage) {
    let num_part = package
        .part(&PartId::new("word/numbering.xml").unwrap())
        .expect("numbering.xml present");
    let mut num_fmts = Vec::new();
    collect_elements(&num_part.root, "numFmt", &mut num_fmts);
    let fmt_vals: Vec<&str> = num_fmts.iter().filter_map(|e| e.wml_attr("val")).collect();
    assert!(fmt_vals.contains(&"bullet"));
    assert!(fmt_vals.contains(&"decimal"));

    let fn_part = package
        .part(&PartId::new("word/footnotes.xml").unwrap())
        .expect("footnotes.xml present");
    let mut fn_paras = Vec::new();
    collect_kind(&fn_part.root, NodeKind::Paragraph, &mut fn_paras);
    let fn_text: String = fn_paras
        .iter()
        .map(|p| project_final_paragraph_text(p))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(fn_text.contains("Footnote note content."));

    let ext_rels = package
        .relationships()
        .for_owner(Some(package.main_part_id()));
    assert!(
        ext_rels
            .iter()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK && r.raw_target == "https://example.org/docs")
    );
    assert!(
        !ext_rels
            .iter()
            .any(|r| r.raw_target.contains("javascript:"))
    );
}

#[test]
fn docx_to_markdown_to_docx_preserves_structure_and_sanitizes_links() {
    let registry = FormatRegistry::with_builtin_codecs();
    let src_pkg = build_markdown_roundtrip_source_docx();

    let md_artifact = registry
        .export_bytes(
            &FormatId::Markdown,
            &ExportContext {
                package: &src_pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export docx to markdown");
    assert_eq!(md_artifact.format, FormatId::Markdown);
    let md_text = String::from_utf8(md_artifact.bytes.clone()).expect("utf8 markdown");
    assert!(md_text.contains("# Primary Heading"));
    assert!(md_text.contains("## Secondary Heading"));
    assert!(md_text.contains("### Tertiary Heading"));
    assert!(md_text.contains("**BoldText**"));
    assert!(md_text.contains("*ItalicText*"));
    assert!(md_text.contains("`code_token`"));
    assert!(md_text.contains("[SafeDocs](https://example.org/docs)"));
    assert!(md_text.contains("UnsafeLabel"));
    assert!(
        !md_text.contains("javascript:"),
        "unsafe javascript URL must be stripped from exported Markdown: {md_text}"
    );
    assert!(
        md_artifact
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss),
        "expected Loss warning for stripped unsafe link"
    );

    let reimported = registry
        .import_bytes(
            &FormatId::Markdown,
            &md_artifact.bytes,
            &ImportOptions::default(),
        )
        .expect("reimport markdown to docx");
    assert_eq!(reimported.format, FormatId::Markdown);
    assert!(reimported.lossy_source);
    reimported
        .package
        .validate_invariants()
        .expect("roundtripped markdown package invariants");

    assert_markdown_roundtrip_structure(&reimported.package);
    assert_markdown_roundtrip_parts_and_links(&reimported.package);

    let saved = reimported
        .package
        .to_bytes()
        .expect("resave roundtripped docx");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(
        diff_semantic_digests(
            &semantic_digest(&reimported.package),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn docx_to_semantic_pdf_to_docx_preserves_headings_tables_and_images() {
    let png_bytes = sample_png_bytes(16, 12);
    let src_pkg = build_rich_pdf_roundtrip_docx(&png_bytes);
    let (pdf_bytes, export_warnings) = export_document_to_pdf(
        &ExportContext {
            package: &src_pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export rich docx to semantic pdf");
    assert!(
        export_warnings.is_empty(),
        "unexpected PDF export warnings: {export_warnings:?}"
    );
    assert!(
        pdf_bytes.len() < 400 * 1024,
        "subsetted PDF should be < 400 KiB, got {} bytes",
        pdf_bytes.len()
    );

    // Also verify the 5-page M2 determinism corpus stays < 600 KiB with CID subsetting.
    let corpus_bytes = m2_corpus::build_m2_corpus_docx_bytes();
    let corpus_pkg = OoxmlPackage::from_bytes(&corpus_bytes, &ResourceLimits::DEFAULT)
        .expect("open m2 corpus")
        .0;
    let (corpus_pdf, _) = export_document_to_pdf(
        &ExportContext {
            package: &corpus_pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export m2 corpus pdf");
    assert!(
        corpus_pdf.len() < 600 * 1024,
        "5-page M2 corpus semantic PDF must be < 600 KiB, got {} bytes",
        corpus_pdf.len()
    );

    let imported =
        rocx_io::DocumentImporter::import(&PdfImporter, &pdf_bytes, &ImportOptions::default())
            .expect("import semantic pdf back to docx");
    assert_eq!(imported.format, FormatId::Pdf);
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("imported PDF package invariants valid");

    let doc_root = &imported.package.main_part().root;
    let mut paragraphs = Vec::new();
    collect_kind(doc_root, NodeKind::Paragraph, &mut paragraphs);

    for (expected_style, expected_text) in [
        ("Heading1", "Architecture Report"),
        ("Heading2", "Styled Typography"),
        ("Heading3", "Ruled Span Table"),
    ] {
        assert!(
            paragraphs.iter().any(|p| {
                paragraph_style_id(p) == Some(expected_style)
                    && project_final_paragraph_text(p).contains(expected_text)
            }),
            "missing recovered {expected_style} `{expected_text}`"
        );
    }

    let mut bolds = Vec::new();
    let mut italics = Vec::new();
    let mut colors = Vec::new();
    collect_elements(doc_root, "b", &mut bolds);
    collect_elements(doc_root, "i", &mut italics);
    collect_elements(doc_root, "color", &mut colors);
    assert!(!bolds.is_empty(), "expected recovered bold styling");
    assert!(!italics.is_empty(), "expected recovered italic styling");
    assert!(
        colors.iter().any(|c| c.wml_attr("val") == Some("B22222")),
        "expected recovered B22222 color run"
    );

    let mut tables = Vec::new();
    collect_kind(doc_root, NodeKind::Table, &mut tables);
    assert_eq!(
        tables.len(),
        2,
        "expected exactly 2 recovered tables (ruled + borderless), got {}",
        tables.len()
    );

    let ruled_tbl = tables[0];
    let ruled_rows = table_rows(ruled_tbl);
    assert_eq!(ruled_rows.len(), 3, "ruled table must have 3 rows");
    let mut grid_spans = Vec::new();
    let mut v_merges = Vec::new();
    collect_elements(ruled_tbl, "gridSpan", &mut grid_spans);
    collect_elements(ruled_tbl, "vMerge", &mut v_merges);
    assert!(
        grid_spans.iter().any(|e| e.wml_attr("val") == Some("2")),
        "ruled table must preserve gridSpan=2"
    );
    assert!(
        v_merges
            .iter()
            .any(|e| e.wml_attr("val") == Some("restart")),
        "ruled table must preserve vMerge=restart"
    );
    assert!(
        v_merges.iter().any(|e| e.wml_attr("val").is_none()),
        "ruled table must preserve vMerge continuation"
    );

    let borderless_tbl = tables[1];
    let borderless_rows = table_rows(borderless_tbl);
    assert_eq!(
        borderless_rows.len(),
        3,
        "borderless table must have 3 rows"
    );
    assert_eq!(
        row_cells(borderless_rows[0]).len(),
        3,
        "borderless table must have 3 columns"
    );

    // Ensure cell contents from both tables were not duplicated into direct body paragraphs.
    let body_paras = body_direct_paragraph_texts(doc_root);
    for cell_token in [
        "MergedHeader",
        "StatusHdr",
        "VertMerged",
        "CellB1",
        "CellC2",
        "Widget",
        "W10",
        "$12.00",
        "Gadget",
        "$34.00",
    ] {
        assert!(
            body_paras.iter().all(|p| !p.contains(cell_token)),
            "table cell token `{cell_token}` duplicated into body paragraphs: {body_paras:?}"
        );
    }

    assert!(
        body_paras
            .iter()
            .any(|p| p.contains("Closing body paragraph after inline figure.")),
        "expected closing body paragraph in {body_paras:?}"
    );

    let media_part_id = PartId::new("word/media/pdf_img_001.png").unwrap();
    let recovered_png = imported
        .package
        .raw_part(&media_part_id)
        .expect("expected word/media/pdf_img_001.png");
    let decoded = image::load_from_memory(recovered_png).expect("valid recovered PNG");
    assert_eq!(decoded.width(), 16);
    assert_eq!(decoded.height(), 12);

    let saved = imported
        .package
        .to_bytes()
        .expect("resave pdf-imported docx");
    let (reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen resaved docx");
    assert!(reopen_warnings.is_empty());
    assert!(
        diff_semantic_digests(
            &semantic_digest(&imported.package),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn markdown_and_pdf_codecs_are_deterministic_under_bundled_only() {
    let corpus_bytes = m2_corpus::build_m2_corpus_docx_bytes();
    let run_once = || {
        let pkg = OoxmlPackage::from_bytes(&corpus_bytes, &ResourceLimits::DEFAULT)
            .expect("open m2 corpus")
            .0;
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("layout m2 corpus");
        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: Some(&fonts),
        };
        let md_out =
            export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export markdown");
        let (pdf_bytes, pdf_warnings) =
            export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export pdf");
        (md_out, pdf_bytes, pdf_warnings)
    };

    let (md_a, pdf_a, pdf_warn_a) = run_once();
    let (md_b, pdf_b, pdf_warn_b) = run_once();

    assert_eq!(md_a, md_b, "Markdown output must be byte-identical");
    assert_eq!(pdf_a, pdf_b, "PDF output must be byte-identical");
    assert_eq!(pdf_warn_a, pdf_warn_b);
}

fn build_rich_odt_source_package() -> OoxmlPackage {
    let png = sample_png_bytes(16, 12);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="72pt" height="36pt"><rect width="72" height="36" fill="#2b579a"/></svg>"##;

    let theme_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office">
  <a:themeElements>
    <a:clrScheme name="Custom">
      <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
      <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="1F497D"/></a:dk2>
      <a:lt2><a:srgbClr val="EEECE1"/></a:lt2>
      <a:accent1><a:srgbClr val="2E75B6"/></a:accent1>
      <a:accent2><a:srgbClr val="C55A11"/></a:accent2>
      <a:accent3><a:srgbClr val="70AD47"/></a:accent3>
      <a:accent4><a:srgbClr val="7030A0"/></a:accent4>
      <a:accent5><a:srgbClr val="00B0F0"/></a:accent5>
      <a:accent6><a:srgbClr val="FFC000"/></a:accent6>
      <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
      <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
    </a:clrScheme>
    <a:fontScheme name="Fonts">
      <a:majorFont><a:latin typeface="Cambria"/></a:majorFont>
      <a:minorFont><a:latin typeface="Calibri"/></a:minorFont>
    </a:fontScheme>
  </a:themeElements>
</a:theme>"#;

    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/><w:b/><w:sz w:val="32"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/><w:sz w:val="22"/></w:rPr></w:style>
  <w:style w:type="table" w:styleId="StyledGrid">
    <w:name w:val="Styled Grid"/>
    <w:tblPr><w:tblBorders>
      <w:top w:val="single" w:sz="4" w:color="000000"/>
      <w:left w:val="single" w:sz="4" w:color="000000"/>
      <w:bottom w:val="single" w:sz="4" w:color="000000"/>
      <w:right w:val="single" w:sz="4" w:color="000000"/>
      <w:insideH w:val="single" w:sz="4" w:color="000000"/>
      <w:insideV w:val="single" w:sz="4" w:color="000000"/>
    </w:tblBorders></w:tblPr>
    <w:tblStylePr w:type="firstRow">
      <w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
      <w:tcPr><w:shd w:val="clear" w:fill="1F497D"/></w:tcPr>
    </w:tblStylePr>
  </w:style>
</w:styles>"#
    );

    let numbering_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="{WML_NS}">
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
  </w:abstractNum>
  <w:abstractNum w:abstractNumId="2">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
  <w:num w:numId="3"><w:abstractNumId w:val="2"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
</w:numbering>"#
    );

    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:evenAndOddHeaders/><w:trackRevisions/></w:settings>"#
    );
    let footnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="-1" w:type="separator"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Footnote text</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="-1" w:type="separator"><w:p/></w:endnote><w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> Endnote text</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let comments_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:comment w:id="1" w:author="Alice" w:initials="AL" w:date="2026-02-01T10:00:00Z"><w:p w14:paraId="00000010"><w:r><w:t>Root remark</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob" w:initials="BO" w:date="2026-02-01T11:00:00Z"><w:p w14:paraId="00000011"><w:r><w:t>Resolved reply</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let comments_ext_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="00000010" w15:done="0"/><w15:commentEx w15:paraId="00000011" w15:paraIdParent="00000010" w15:done="1"/></w15:commentsEx>"#
    );
    let core_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/"><dc:title>Rich ODT Spec</dc:title><dc:subject>ODF Export</dc:subject><dc:creator>Spec Author</dc:creator><dc:description>Metadata check</dc:description><cp:keywords>rust, odt</cp:keywords></cp:coreProperties>"#;
    let hdr_def =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Sec1DefHdr</w:t></w:r></w:p></w:hdr>"#);
    let hdr_fst =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Sec1FstHdr</w:t></w:r></w:p></w:hdr>"#);
    let hdr_evn =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Sec1EvnHdr</w:t></w:r></w:p></w:hdr>"#);
    let ftr_def = format!(
        r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple><w:r><w:t>/</w:t></w:r><w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>2</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
    );

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:pPrChange w:id="10" w:author="Ed" w:date="2026-02-01T12:00:00Z"><w:pPr/></w:pPrChange></w:pPr><w:r><w:t>Heading One</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Heading Two</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t>Heading Three</w:t></w:r></w:p>
    <w:p>
      <w:bookmarkStart w:id="0" w:name="TargetBm"/>
      <w:commentRangeStart w:id="1"/>
      <w:r><w:rPr><w:b/><w:i/><w:u w:val="single"/><w:color w:themeColor="accent1"/><w:highlight w:val="yellow"/><w:vertAlign w:val="superscript"/><w:rPrChange w:id="11" w:author="Ed" w:date="2026-02-01T12:05:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>FormattedText</w:t></w:r>
      <w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r>
      <w:bookmarkEnd w:id="0"/>
      <w:hyperlink r:id="rHlink"><w:r><w:t>WebLink</w:t></w:r></w:hyperlink>
      <w:r><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r>
      <w:ins w:author="Ed" w:date="2026-02-01T12:10:00Z"><w:r><w:t> InsertedText</w:t></w:r></w:ins>
      <w:del w:author="Ed" w:date="2026-02-01T12:11:00Z"><w:r><w:delText> DeletedText</w:delText></w:r></w:del>
    </w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>BulletItem</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>DecOne</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>DecSub</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>RestartFive</w:t></w:r></w:p>
    <w:p>
      <w:pPr><w:sectPr><w:titlePg/><w:headerReference w:type="default" r:id="rHDef"/><w:headerReference w:type="first" r:id="rHFst"/><w:headerReference w:type="even" r:id="rHEvn"/><w:footerReference w:type="default" r:id="rFDef"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:bottom="1440" w:left="1440" w:right="1440" w:header="720" w:footer="720"/></w:sectPr></w:pPr>
      <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="RasterPic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="RasterPic"/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImgPng"><a:alphaModFix amt="60000"/></a:blip><a:srcRect l="10000" t="10000" r="10000" b="10000"/></pic:blipFill><pic:spPr><a:xfrm rot="5400000"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
      <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="2" name="VectorPic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="VectorPic"/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImgPng"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rImgSvg"/></a:ext></a:extLst></a:blip></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
    </w:p>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="StyledGrid"/><w:tblLook w:firstRow="1"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
      <w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>HeaderSpan</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>VMergeTop</w:t></w:r></w:p></w:tc><w:tc><w:tbl><w:tblGrid><w:gridCol w:w="1440"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>InnerCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>RowBottomRight</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p><w:r><w:t>LandscapeSection</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="1080" w:bottom="1080" w:left="1080" w:right="1080" w:header="540" w:footer="540"/></w:sectPr>
  </w:body>
</w:document>"#
    );

    let extra_rels = format!(
        r#"<Relationship Id="rThm" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
<Relationship Id="rNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
<Relationship Id="rFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
<Relationship Id="rEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>
<Relationship Id="rCmt" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
<Relationship Id="rCmtEx" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
<Relationship Id="rHDef" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
<Relationship Id="rHFst" Type="{REL_TYPE_HEADER}" Target="header2.xml"/>
<Relationship Id="rHEvn" Type="{REL_TYPE_HEADER}" Target="header3.xml"/>
<Relationship Id="rFDef" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>
<Relationship Id="rImgPng" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/>
<Relationship Id="rImgSvg" Type="{REL_TYPE_IMAGE}" Target="media/img2.svg"/>
<Relationship Id="rHlink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/spec" TargetMode="External"/>"#
    );

    let mut overrides = format!(
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/><Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/header2.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/header3.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#
    );
    let _ = &mut overrides;
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/>{overrides}</Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/><Relationship Id="rIdCore" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>{extra_rels}</Relationships>"#
    );

    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    parts.insert(
        "word/theme/theme1.xml".to_owned(),
        theme_xml.as_bytes().to_vec(),
    );
    parts.insert("word/numbering.xml".to_owned(), numbering_xml.into_bytes());
    parts.insert("word/footnotes.xml".to_owned(), footnotes_xml.into_bytes());
    parts.insert("word/endnotes.xml".to_owned(), endnotes_xml.into_bytes());
    parts.insert("word/comments.xml".to_owned(), comments_xml.into_bytes());
    parts.insert(
        "word/commentsExtended.xml".to_owned(),
        comments_ext_xml.into_bytes(),
    );
    parts.insert("word/header1.xml".to_owned(), hdr_def.into_bytes());
    parts.insert("word/header2.xml".to_owned(), hdr_fst.into_bytes());
    parts.insert("word/header3.xml".to_owned(), hdr_evn.into_bytes());
    parts.insert("word/footer1.xml".to_owned(), ftr_def.into_bytes());
    parts.insert("docProps/core.xml".to_owned(), core_xml.as_bytes().to_vec());
    parts.insert("word/media/img1.png".to_owned(), png);
    parts.insert("word/media/img2.svg".to_owned(), svg.to_vec());

    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("write rich zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open rich pkg")
        .0
}

fn assert_odt_zip_packaging(bytes: &[u8]) {
    assert!(sniff_odt_zip_magic(bytes));
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open odt zip");
    let entry0 = archive.by_index(0).expect("entry 0");
    assert_eq!(entry0.name().expect("entry0 name").as_ref(), "mimetype");
    assert_eq!(entry0.compression(), zip::CompressionMethod::Stored);
    assert!(entry0.extra_data().as_deref().is_none_or(<[u8]>::is_empty));
    drop(entry0);

    let mut has_manifest = false;
    let mut has_picture = false;
    for i in 0..archive.len() {
        let name = archive
            .name_for_index(i)
            .and_then(Result::ok)
            .unwrap_or_default();
        if name == "META-INF/manifest.xml" {
            has_manifest = true;
        }
        if name.starts_with("Pictures/") {
            has_picture = true;
        }
    }
    assert!(has_manifest, "expected META-INF/manifest.xml");
    assert!(has_picture, "expected Pictures/* media entries");
}

fn assert_odt_reimported_content(package: &OoxmlPackage) {
    let doc_bytes = serialize_ooxml_part(package.main_part()).expect("serialize doc");
    let doc_xml = String::from_utf8_lossy(&doc_bytes);

    let mut paragraphs = Vec::new();
    collect_kind(
        &package.main_part().root,
        NodeKind::Paragraph,
        &mut paragraphs,
    );
    let styles: Vec<Option<&str>> = paragraphs.iter().map(|p| paragraph_style_id(p)).collect();
    for heading in ["Heading1", "Heading2", "Heading3"] {
        assert!(
            styles.contains(&Some(heading)),
            "expected {heading} in {styles:?}"
        );
    }

    for token in [
        "FormattedText",
        "BulletItem",
        "DecOne",
        "DecSub",
        "RestartFive",
        "WebLink",
        "InsertedText",
        "DeletedText",
        "LandscapeSection",
    ] {
        assert!(
            doc_xml.contains(token),
            "missing token `{token}` in doc XML"
        );
    }

    assert!(doc_xml.contains("2E75B6"), "missing resolved theme color");
    assert!(doc_xml.contains("yellow"), "missing highlight");
    assert!(doc_xml.contains("superscript"), "missing superscript");
    assert!(doc_xml.contains("w:bookmarkStart"), "missing bookmarkStart");
    assert!(
        package
            .external_targets()
            .iter()
            .any(|e| e.raw_target == "https://example.org/spec")
    );
    assert!(doc_xml.contains("<w:ins "), "missing tracked ins");
    assert!(doc_xml.contains("<w:del "), "missing tracked del");
    assert!(doc_xml.contains("<w:rPrChange "), "missing rPrChange");
    assert!(doc_xml.contains("<w:pPrChange "), "missing pPrChange");
}

fn assert_odt_reimported_media_and_tables(package: &OoxmlPackage) {
    let doc_bytes = serialize_ooxml_part(package.main_part()).expect("serialize doc");
    let doc_xml = String::from_utf8_lossy(&doc_bytes);

    let mut has_png = false;
    let mut has_svg = false;
    for part_id in package.raw_parts().keys() {
        if part_id.as_str().ends_with(".png") {
            has_png = true;
        }
        if part_id.as_str().ends_with(".svg") {
            has_svg = true;
        }
    }
    assert!(has_png && has_svg, "expected both PNG and SVG media");
    assert!(
        doc_xml.contains("<a:srcRect "),
        "missing image crop srcRect"
    );
    assert!(
        doc_xml.contains("rot=\"5400000\""),
        "missing image rotation"
    );
    assert!(doc_xml.contains("<a:alphaModFix "), "missing opacity");

    assert!(doc_xml.contains("HeaderSpan"));
    assert!(doc_xml.contains("VMergeTop"));
    assert!(doc_xml.contains("InnerCell"));
    assert!(doc_xml.contains("w:gridSpan w:val=\"2\""));
    assert!(doc_xml.contains("w:vMerge"));
    assert!(doc_xml.contains("tcBorders") || doc_xml.contains("tblBorders"));
}

fn assert_odt_reimported_sections_notes_comments(package: &OoxmlPackage) {
    let doc_bytes = serialize_ooxml_part(package.main_part()).expect("serialize doc");
    let doc_xml = String::from_utf8_lossy(&doc_bytes);

    let mut sections = Vec::new();
    collect_elements(&package.main_part().root, "sectPr", &mut sections);
    assert!(sections.len() >= 2, "expected >= 2 sections");
    assert!(doc_xml.contains("orient=\"landscape\""));

    let hdrs: Vec<_> = package
        .parts()
        .values()
        .filter(|p| p.part_id.as_str().contains("header"))
        .map(|p| String::from_utf8_lossy(&serialize_ooxml_part(p).unwrap()).into_owned())
        .collect();
    let hdr_joined = hdrs.join("\n");
    assert!(hdr_joined.contains("Sec1DefHdr"));
    assert!(hdr_joined.contains("Sec1FstHdr"));
    assert!(hdr_joined.contains("Sec1EvnHdr"));

    let fn_xml = package
        .part(&PartId::new("word/footnotes.xml").unwrap())
        .map(|p| String::from_utf8_lossy(&serialize_ooxml_part(p).unwrap()).into_owned())
        .unwrap_or_default();
    assert!(fn_xml.contains("Footnote text"));
    let en_xml = package
        .part(&PartId::new("word/endnotes.xml").unwrap())
        .map(|p| String::from_utf8_lossy(&serialize_ooxml_part(p).unwrap()).into_owned())
        .unwrap_or_default();
    assert!(en_xml.contains("Endnote text"));

    let ftr_joined: String = package
        .parts()
        .values()
        .filter(|p| p.part_id.as_str().contains("footer"))
        .map(|p| String::from_utf8_lossy(&serialize_ooxml_part(p).unwrap()).into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(ftr_joined.contains("PAGE") && ftr_joined.contains("NUMPAGES"));

    let cmts = list_comments(package);
    assert_eq!(cmts.len(), 2);
    assert!(cmts.iter().any(|c| c.parent_comment_id.is_some()));
    assert!(cmts.iter().any(|c| c.done));

    let meta = PackageMetadata::from_package(package);
    assert_eq!(meta.title.as_deref(), Some("Rich ODT Spec"));
    assert_eq!(meta.author.as_deref(), Some("Spec Author"));
}

#[test]
fn docx_to_odt_roundtrip_preserves_rich_structure_styles_notes_comments_and_revisions() {
    let pkg = build_rich_odt_source_package();
    let registry = FormatRegistry::with_builtin_codecs();

    let artifact = registry
        .export_bytes(
            &FormatId::Odt,
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export rich odt");
    assert_odt_zip_packaging(&artifact.bytes);

    let imported = registry
        .import_bytes(&FormatId::Odt, &artifact.bytes, &ImportOptions::default())
        .expect("reimport rich odt");
    assert_eq!(imported.format, FormatId::Odt);
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("reimported package invariants");

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(
        &imported.package,
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("layout reimported odt package");
    assert!(!layout.pages.is_empty());

    assert_odt_reimported_content(&imported.package);
    assert_odt_reimported_media_and_tables(&imported.package);
    assert_odt_reimported_sections_notes_comments(&imported.package);

    // Tracked move degradation: w:moveFrom / w:moveTo -> w:del / w:ins + Loss warning.
    let move_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:moveFrom w:author="Ed" w:date="2026-02-01T12:00:00Z"><w:r><w:t>MovedFromText</w:t></w:r></w:moveFrom><w:moveTo w:author="Ed" w:date="2026-02-01T12:00:00Z"><w:r><w:t>MovedToText</w:t></w:r></w:moveTo></w:p><w:sectPr/></w:body></w:document>"#
    );
    let move_pkg = build_package_with_parts(
        &move_doc,
        &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
        "",
        &[],
    );
    let move_art = export_document_to_odt(
        &ExportContext {
            package: &move_pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export move pkg");
    assert!(
        move_art
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss)
    );
    let move_re = registry
        .import_bytes(&FormatId::Odt, &move_art.bytes, &ImportOptions::default())
        .expect("reimport move");
    let move_xml =
        String::from_utf8_lossy(&serialize_ooxml_part(move_re.package.main_part()).unwrap())
            .into_owned();
    assert!(move_xml.contains("<w:del ") && move_xml.contains("MovedFromText"));
    assert!(move_xml.contains("<w:ins ") && move_xml.contains("MovedToText"));
}

#[test]
fn odt_export_is_deterministic() {
    let rich = build_rich_odt_source_package();
    let rich_a = export_document_to_odt(
        &ExportContext {
            package: &rich,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export rich A");
    let rich_b = export_document_to_odt(
        &ExportContext {
            package: &rich,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export rich B");
    assert_eq!(rich_a.bytes, rich_b.bytes, "rich ODT ZIP bytes must match");
    assert_eq!(rich_a.warnings, rich_b.warnings);

    let corpus_bytes = m2_corpus::build_m2_corpus_docx_bytes();
    let (corpus, _) =
        OoxmlPackage::from_bytes(&corpus_bytes, &ResourceLimits::DEFAULT).expect("open m2");
    let m2_a = export_document_to_odt(
        &ExportContext {
            package: &corpus,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export m2 A");
    let m2_b = export_document_to_odt(
        &ExportContext {
            package: &corpus,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export m2 B");
    assert_eq!(m2_a.bytes, m2_b.bytes, "corpus ODT ZIP bytes must match");
    assert_eq!(m2_a.warnings, m2_b.warnings);
}

#[test]
fn odt_imported_then_saved_as_docx_contains_zero_odf_parts() {
    let rich = build_rich_odt_source_package();
    let registry = FormatRegistry::with_builtin_codecs();
    let odt = registry
        .export_bytes(
            &FormatId::Odt,
            &ExportContext {
                package: &rich,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export odt");
    let imported = registry
        .import_bytes(&FormatId::Odt, &odt.bytes, &ImportOptions::default())
        .expect("import odt");
    let saved_docx = registry
        .export_bytes(
            &FormatId::Docx,
            &ExportContext {
                package: &imported.package,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export docx");

    let archive = zip::ZipArchive::new(Cursor::new(&saved_docx.bytes)).expect("open saved docx");
    for i in 0..archive.len() {
        let name = archive
            .name_for_index(i)
            .and_then(Result::ok)
            .unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        assert!(
            !matches!(
                lower.as_str(),
                "mimetype"
                    | "content.xml"
                    | "styles.xml"
                    | "meta.xml"
                    | "settings.xml"
                    | "meta-inf/manifest.xml"
            ) && !lower.starts_with("pictures/")
                && !lower.contains(".od")
                && !lower.contains("loext"),
            "unexpected ODF artifact part `{name}` leaked into Keep-Standard .docx"
        );
    }

    let (_reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved_docx.bytes, &ResourceLimits::DEFAULT)
            .expect("reopen saved docx");
    assert!(reopen_warnings.is_empty(), "warnings: {reopen_warnings:?}");
}

#[test]
fn odt_m20_properties_roundtrip_preserves_drop_caps_borders_bg_line_numbers_and_hyphenation() {
    use rocx_contracts::{DropCapMode, DropCapSpec, LineNumberRestart};

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
            <w:background w:color="E8F4FA"/>
            <w:body>
                <w:p>
                    <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:space="144"/></w:pPr>
                    <w:r><w:t>DropCapLead followed by body text.</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:suppressAutoHyphens/></w:pPr>
                    <w:r><w:t>Second paragraph without auto hyphens.</w:t></w:r>
                </w:p>
                <w:sectPr>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                    <w:pgBorders w:offsetFrom="page">
                        <w:top w:val="single" w:sz="12" w:space="24" w:color="1B365D"/>
                        <w:left w:val="single" w:sz="12" w:space="24" w:color="1B365D"/>
                        <w:bottom w:val="single" w:sz="12" w:space="24" w:color="1B365D"/>
                        <w:right w:val="single" w:sz="12" w:space="24" w:color="1B365D"/>
                    </w:pgBorders>
                    <w:lnNumType w:countBy="5" w:start="1" w:restart="newPage" w:distance="360"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
        </w:styles>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
            <w:displayBackgroundShape/>
            <w:autoHyphenation/>
            <w:consecutiveHyphenLimit w:val="3"/>
            <w:hyphenationZone w:val="720"/>
        </w:settings>"#
    );

    let pkg = OoxmlPackage::from_bytes(
        &write_zip_deterministic(&[
            (
                "[Content_Types].xml".to_owned(),
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
                )
                .as_bytes(),
            ),
            (
                "_rels/.rels".to_owned(),
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
                )
                .as_bytes(),
            ),
            (
                "word/_rels/document.xml.rels".to_owned(),
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
                )
                .as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip"),
        &ResourceLimits::DEFAULT,
    )
    .expect("open m20 odt source")
    .0;

    let odt_a = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export M20 ODT A");
    let odt_b = export_document_to_odt(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export M20 ODT B");
    assert_eq!(
        odt_a.bytes, odt_b.bytes,
        "M20 ODT export must be deterministic"
    );

    let reimported =
        import_odt_to_package(&odt_a.bytes, &ImportOptions::default()).expect("reimport M20 ODT");
    validate_package_invariants(&reimported.package).expect("valid reimported invariants");

    let mut paras = Vec::new();
    collect_kind(
        &reimported.package.main_part().root,
        NodeKind::Paragraph,
        &mut paras,
    );
    let drop_spec = paras
        .iter()
        .find_map(|p| read_drop_cap_spec(p))
        .expect("drop cap preserved across ODT round-trip");
    assert_eq!(drop_spec.mode, DropCapMode::Dropped);
    assert_eq!(drop_spec.lines, 3);
    assert!((DropCapSpec::MIN_CHARS..=DropCapSpec::MAX_CHARS).contains(&drop_spec.char_count));

    let line_num = read_section_line_numbering(&reimported.package, None)
        .expect("line numbering preserved across ODT round-trip");
    assert_eq!(line_num.count_by, 5);
    assert_eq!(line_num.restart, LineNumberRestart::NewPage);

    let hyph = read_hyphenation_settings(&reimported.package);
    assert!(
        hyph.auto_hyphenation,
        "auto hyphenation must round-trip via ODT"
    );
    assert_eq!(hyph.consecutive_hyphen_limit, 3);

    let re_doc_xml =
        String::from_utf8_lossy(&serialize_ooxml_part(reimported.package.main_part()).unwrap())
            .into_owned();
    assert!(
        re_doc_xml.contains("<w:pgBorders"),
        "expected <w:pgBorders> in reimported ODT doc: {re_doc_xml}"
    );
    assert!(
        re_doc_xml.contains("<w:background") && re_doc_xml.contains("E8F4FA"),
        "expected <w:background w:color=\"E8F4FA\"> in reimported ODT doc: {re_doc_xml}"
    );
}

#[test]
fn m20_rtf_txt_html_epub_roundtrip_and_auto_detect() {
    let rich_loss_pkg = build_rich_odt_source_package();
    let source = build_markdown_roundtrip_source_docx();
    let registry = FormatRegistry::with_builtin_codecs();

    // Unified loss scanner checks across M20 formats.
    for fmt in [
        FormatId::Rtf,
        FormatId::PlainText,
        FormatId::Html,
        FormatId::Epub,
    ] {
        let loss = inspect_format_export_loss(&rich_loss_pkg, &fmt);
        assert_eq!(loss.format, fmt);
        assert!(
            loss.has_loss(),
            "expected non-empty loss report for rich docx -> {fmt:?}"
        );
        assert_eq!(loss.categories.len(), loss.i18n_keys.len());
    }

    let ctx = ExportContext {
        package: &source,
        layout: None,
        fonts: None,
    };

    // 1. RTF export + deterministic + magic-byte auto-detect + round-trip
    let rtf_a = export_document_to_rtf(&ctx, &ExportOptions::default()).expect("export rtf A");
    let rtf_b = export_document_to_rtf(&ctx, &ExportOptions::default()).expect("export rtf B");
    assert_eq!(rtf_a.bytes, rtf_b.bytes, "RTF export must be deterministic");
    assert!(rtf_a.bytes.starts_with(b"{\\rtf"));
    let rtf_re = registry
        .import_with_auto_detect(&rtf_a.bytes, Some("docx"), None, &ImportOptions::default())
        .expect("auto-detect RTF despite .docx hint");
    assert_eq!(rtf_re.format, FormatId::Rtf);
    assert!(rtf_re.lossy_source);
    validate_package_invariants(&rtf_re.package).expect("valid RTF reimport invariants");
    let rtf_texts = body_direct_paragraph_texts(&rtf_re.package.main_part().root);
    assert!(
        rtf_texts.iter().any(|t| t.contains("Primary Heading")),
        "missing heading text in RTF reimport: {rtf_texts:?}"
    );

    // 2. Plain Text export + UTF-8 & UTF-16 LE/BE BOM import round-trip
    let txt_art =
        export_document_to_plain_text(&ctx, &ExportOptions::default()).expect("export txt");
    let txt_re = import_plain_text_to_package(&txt_art.bytes, &ImportOptions::default())
        .expect("import UTF-8 txt");
    validate_package_invariants(&txt_re.package).expect("valid TXT invariants");
    let txt_paras = body_direct_paragraph_texts(&txt_re.package.main_part().root);
    assert!(txt_paras.iter().any(|t| t.contains("Primary Heading")));

    let sample_text = "Alpha BOM line\nBeta café €";
    let mut utf16_le = vec![0xFFu8, 0xFEu8];
    for unit in sample_text.encode_utf16() {
        utf16_le.extend_from_slice(&unit.to_le_bytes());
    }
    let le_re = import_plain_text_to_package(&utf16_le, &ImportOptions::default())
        .expect("import UTF-16LE BOM txt");
    assert_eq!(
        body_direct_paragraph_texts(&le_re.package.main_part().root),
        vec!["Alpha BOM line", "Beta café €"]
    );

    let mut utf16_be = vec![0xFEu8, 0xFFu8];
    for unit in sample_text.encode_utf16() {
        utf16_be.extend_from_slice(&unit.to_be_bytes());
    }
    let be_re = import_plain_text_to_package(&utf16_be, &ImportOptions::default())
        .expect("import UTF-16BE BOM txt");
    assert_eq!(
        body_direct_paragraph_texts(&be_re.package.main_part().root),
        vec!["Alpha BOM line", "Beta café €"]
    );

    // 3. HTML / HTM export + deterministic + .htm auto-detect + round-trip
    let html_a = export_document_to_html(&ctx, &ExportOptions::default()).expect("export html A");
    let html_b = export_document_to_html(&ctx, &ExportOptions::default()).expect("export html B");
    assert_eq!(
        html_a.bytes, html_b.bytes,
        "HTML export must be deterministic"
    );
    let html_re = registry
        .import_with_auto_detect(&html_a.bytes, Some("htm"), None, &ImportOptions::default())
        .expect("auto-detect .htm");
    assert_eq!(html_re.format, FormatId::Html);
    validate_package_invariants(&html_re.package).expect("valid HTML invariants");
    let html_direct = import_html_to_package(&html_a.bytes, &ImportOptions::default())
        .expect("direct html import");
    let html_texts = body_direct_paragraph_texts(&html_direct.package.main_part().root);
    assert!(html_texts.iter().any(|t| t.contains("Primary Heading")));

    // 4. EPUB 3 export + ZIP mimetype/container.xml + OCF magic auto-detect + round-trip
    let epub_a = export_document_to_epub(&ctx, &ExportOptions::default()).expect("export epub A");
    let epub_b = export_document_to_epub(&ctx, &ExportOptions::default()).expect("export epub B");
    assert_eq!(
        epub_a.bytes, epub_b.bytes,
        "EPUB export must be deterministic"
    );
    {
        let mut zip = zip::ZipArchive::new(Cursor::new(&epub_a.bytes)).expect("open epub zip");
        let mut mime = String::new();
        use std::io::Read as _;
        zip.by_name("mimetype")
            .expect("mimetype entry")
            .read_to_string(&mut mime)
            .expect("read mimetype");
        assert_eq!(mime, "application/epub+zip");
        assert!(zip.by_name("META-INF/container.xml").is_ok());
    }
    let epub_re = registry
        .import_with_auto_detect(&epub_a.bytes, Some("docx"), None, &ImportOptions::default())
        .expect("auto-detect EPUB despite .docx hint");
    assert_eq!(epub_re.format, FormatId::Epub);
    validate_package_invariants(&epub_re.package).expect("valid EPUB invariants");
    let epub_direct = import_epub_to_package(&epub_a.bytes, &ImportOptions::default())
        .expect("direct epub import");
    let epub_texts = body_direct_paragraph_texts(&epub_direct.package.main_part().root);
    assert!(epub_texts.iter().any(|t| t.contains("Primary Heading")));

    // Verify RTF/HTML/EPUB re-imported packages serialize cleanly back to Keep-Standard .docx.
    for re_pkg in [&rtf_re.package, &html_re.package, &epub_re.package] {
        let docx_out = registry
            .export_bytes(
                &FormatId::Docx,
                &ExportContext {
                    package: re_pkg,
                    layout: None,
                    fonts: None,
                },
                &ExportOptions::default(),
            )
            .expect("re-export to docx");
        let (reopened, _) = OoxmlPackage::from_bytes(&docx_out.bytes, &ResourceLimits::DEFAULT)
            .expect("reopen docx");
        validate_package_invariants(&reopened).expect("reopened docx invariants");
    }
}

#[test]
fn fodt_roundtrip_and_import_only_doc_wpd_export_rejection() {
    let registry = FormatRegistry::with_builtin_codecs();
    let pkg = build_rich_odt_source_package();
    assert_eq!(
        inspect_format_export_loss(&pkg, &FormatId::Fodt).categories,
        inspect_format_export_loss(&pkg, &FormatId::Odt).categories
    );
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };

    let fodt_a = registry
        .export_bytes(&FormatId::Fodt, &ctx, &ExportOptions::default())
        .expect("export fodt A");
    let fodt_b = registry
        .export_bytes(&FormatId::Fodt, &ctx, &ExportOptions::default())
        .expect("export fodt B");
    assert_eq!(
        fodt_a.bytes, fodt_b.bytes,
        "FODT export must be deterministic"
    );
    assert_eq!(
        registry.detect_format(&fodt_a.bytes, None, None),
        Some(FormatId::Fodt),
        "FODT magic sniffs without hints"
    );
    let fodt_re = registry
        .import_with_auto_detect(&fodt_a.bytes, Some("fodt"), None, &ImportOptions::default())
        .expect("re-import fodt");
    assert_eq!(fodt_re.format, FormatId::Fodt);
    validate_package_invariants(&fodt_re.package).expect("valid FODT invariants");

    assert_eq!(
        registry
            .export_bytes(&FormatId::Doc, &ctx, &ExportOptions::default())
            .unwrap_err(),
        rocx_io::IoError::UnsupportedFormat("doc".to_owned())
    );
    assert_eq!(
        registry
            .export_bytes(&FormatId::Wpd, &ctx, &ExportOptions::default())
            .unwrap_err(),
        rocx_io::IoError::UnsupportedFormat("wpd".to_owned())
    );
}

#[test]
fn jxl_image_exports_cleanly_to_pdf_html_epub_markdown_and_odt() {
    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::ImageCompressionFormat;
    use rocx_paint_ir::{ImageCompressionOptions, compress_raster_image};

    let mut img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(64, 64);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = Rgba([(x * 4) as u8, (y * 4) as u8, ((x ^ y) * 3) as u8, 255]);
    }
    let mut png_cur = Cursor::new(Vec::new());
    img.write_to(&mut png_cur, ImageFormat::Png)
        .expect("encode png");
    let jxl = compress_raster_image(
        png_cur.get_ref(),
        &ImageCompressionOptions {
            target_ppi: None,
            format: ImageCompressionFormat::Jxl,
            jxl_quality: Some(85),
            ..ImageCompressionOptions::default()
        },
    )
    .expect("compress png to jxl");
    assert_eq!(jxl.content_type, "image/jxl");

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}"><w:body><w:p><w:r><w:t>Before JXL</w:t></w:r><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="JxlPic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="JxlPic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="jxl" ContentType="image/jxl"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/image1.jxl"/></Relationships>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/media/image1.jxl".to_owned(), jxl.bytes.as_slice()),
    ])
    .expect("build docx with jxl");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("open docx");
    validate_package_invariants(&pkg).expect("valid jxl docx");

    let registry = FormatRegistry::with_builtin_codecs();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };

    // 1. PDF export renders the JXL raster image cleanly.
    let pdf = registry
        .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
        .expect("export pdf with jxl");
    assert!(pdf.bytes.starts_with(b"%PDF-"));

    // 2. HTML & EPUB export transcode JXL to PNG cleanly and re-import without errors.
    let html = export_document_to_html(&ctx, &ExportOptions::default()).expect("export html");
    let html_str = String::from_utf8(html.bytes.clone()).expect("utf8 html");
    assert!(html_str.contains("data:image/png;base64,"));
    let html_re =
        import_html_to_package(&html.bytes, &ImportOptions::default()).expect("re-import html");
    validate_package_invariants(&html_re.package).expect("valid html re-import");

    let epub = export_document_to_epub(&ctx, &ExportOptions::default()).expect("export epub");
    let epub_re =
        import_epub_to_package(&epub.bytes, &ImportOptions::default()).expect("re-import epub");
    validate_package_invariants(&epub_re.package).expect("valid epub re-import");

    // 3. Markdown export/import preserves image/jxl.
    let md = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export md");
    assert!(md.markdown.contains("data:image/jxl;base64,"));
    let md_re = registry
        .import_with_auto_detect(
            md.markdown.as_bytes(),
            Some("md"),
            None,
            &ImportOptions::default(),
        )
        .expect("re-import md with jxl");
    assert!(
        md_re
            .package
            .raw_parts()
            .keys()
            .any(|id| id.as_str().ends_with(".jxl"))
    );

    // 4. ODT export/import preserves image/jxl.
    let odt = export_document_to_odt(&ctx, &ExportOptions::default()).expect("export odt");
    let odt_re =
        import_odt_to_package(&odt.bytes, &ImportOptions::default()).expect("re-import odt");
    assert!(
        odt_re
            .package
            .raw_parts()
            .keys()
            .any(|id| id.as_str().ends_with(".jxl"))
    );
}

#[test]
#[ignore = "requires local ../rocx-data/test-corpus fixtures"]
fn smoke_real_corpus_doc_fodt_wpd_fixtures() {
    let corpus = std::env::var_os("ROCX_CORPUS_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../rocx-data/test-corpus")
        });
    assert!(
        corpus.is_dir(),
        "missing fixture directory {}",
        corpus.display()
    );
    let registry = FormatRegistry::with_builtin_codecs();
    let mut checked = 0usize;
    let mut doc_count = 0usize;
    let mut fodt_count = 0usize;
    let mut wpd_count = 0usize;

    for entry in std::fs::read_dir(corpus).expect("read corpus") {
        let path = entry.expect("dir entry").path();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let take = match ext.as_str() {
            "doc" if doc_count < 15 => {
                doc_count += 1;
                true
            }
            "fodt" if fodt_count < 15 => {
                fodt_count += 1;
                true
            }
            "wpd" | "wp" if wpd_count < 10 => {
                wpd_count += 1;
                true
            }
            _ => false,
        };
        if !take {
            continue;
        }
        let bytes = std::fs::read(&path).expect("read fixture");
        let detected = registry.detect_format(&bytes, Some(&ext), None);
        assert!(
            detected.is_some(),
            "failed to detect format for {}",
            path.display()
        );
        match registry.import_with_auto_detect(&bytes, Some(&ext), None, &ImportOptions::default())
        {
            Ok(res) => {
                validate_package_invariants(&res.package).expect("valid package");
                checked += 1;
            }
            Err(err) if err.is_encrypted_document() => {
                checked += 1;
            }
            Err(err) => panic!("failed importing {}: {err}", path.display()),
        }
    }
    eprintln!("checked doc={doc_count} fodt={fodt_count} wpd={wpd_count}");
    assert!(checked > 0, "expected at least one corpus file");
}

fn digest_nonempty_paragraph_texts(package: &OoxmlPackage) -> Vec<String> {
    semantic_digest(package)
        .stories
        .into_iter()
        .flat_map(|story| story.paragraphs)
        .map(|p| p.text)
        .filter(|t| !t.trim().is_empty())
        .collect()
}

#[test]
#[ignore = "requires local ../rocx-data/korean fixtures"]
fn smoke_real_corpus_korean_hwpx_fixtures() {
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../rocx-data/korean");
    assert!(
        corpus.is_dir(),
        "missing fixture directory {}",
        corpus.display()
    );

    let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(corpus)
        .expect("read ../rocx-data/korean")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("hwpx"))
        })
        .collect();
    paths.sort();

    let registry = FormatRegistry::with_builtin_codecs();
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut valid_hwpx_count = 0usize;
    let mut hwp5_count = 0usize;
    let mut other_rejected_count = 0usize;

    for path in &paths {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let bytes = std::fs::read(path).expect("read fixture");

        if sniff_hwpx_zip_magic(&bytes) {
            assert_eq!(
                registry.detect_format(&bytes, Some("hwpx"), None),
                Some(FormatId::Hwpx),
                "expected HWPX detection for {name}"
            );
            let imported = registry
                .import_with_auto_detect(&bytes, Some("hwpx"), None, &ImportOptions::default())
                .unwrap_or_else(|err| panic!("failed importing HWPX `{name}`: {err}"));
            validate_package_invariants(&imported.package)
                .unwrap_or_else(|err| panic!("invalid OOXML invariants for `{name}`: {err}"));

            let imported_paras = digest_nonempty_paragraph_texts(&imported.package);
            assert!(
                !imported_paras.is_empty(),
                "expected non-empty extracted text for `{name}`"
            );

            if name.contains("1657108256218_205056") {
                assert!(
                    imported.warnings.iter().any(|w| {
                        w.kind == ImportWarningKind::Loss && w.message.contains("headerScripts.js")
                    }),
                    "expected Loss warning for skipped script spine item in `{name}`: {:?}",
                    imported.warnings
                );
            }
            if name.contains("중급현장지휘관") {
                let joined = imported_paras.join("\n");
                assert!(
                    joined.contains("평가개요") && joined.contains("주의사항"),
                    "expected shape drawText headings preserved for `{name}`"
                );
            }

            let exported = registry
                .export_bytes(
                    &FormatId::Hwpx,
                    &ExportContext {
                        package: &imported.package,
                        layout: None,
                        fonts: Some(&fonts),
                    },
                    &ExportOptions::default(),
                )
                .unwrap_or_else(|err| panic!("failed exporting HWPX `{name}`: {err}"));
            let reloaded = registry
                .import_bytes(&FormatId::Hwpx, &exported.bytes, &ImportOptions::default())
                .unwrap_or_else(|err| panic!("failed reloading exported HWPX `{name}`: {err}"));
            validate_package_invariants(&reloaded.package)
                .unwrap_or_else(|err| panic!("invalid reloaded invariants for `{name}`: {err}"));

            let reloaded_paras = digest_nonempty_paragraph_texts(&reloaded.package);
            assert_eq!(
                reloaded_paras, imported_paras,
                "round-trip text mismatch for `{name}`"
            );
            valid_hwpx_count += 1;
        } else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
            let err = registry
                .import_with_auto_detect(&bytes, Some("hwpx"), None, &ImportOptions::default())
                .expect_err("misnamed HWP v5 OLE2 must fail cleanly");
            assert!(
                matches!(err, rocx_io::IoError::UnsupportedFormat(ref msg) if msg.contains("HWP v5")),
                "expected UnsupportedFormat mentioning HWP v5 for `{name}`, got: {err}"
            );
            hwp5_count += 1;
        } else {
            let err = registry
                .import_with_auto_detect(&bytes, Some("hwpx"), None, &ImportOptions::default())
                .expect_err("misnamed non-HWPX file must fail cleanly");
            let _ = err;
            other_rejected_count += 1;
        }
    }

    eprintln!("valid hwpx={valid_hwpx_count} hwp5={hwp5_count} rejected={other_rejected_count}");
    assert_eq!(valid_hwpx_count, 6, "expected 6 valid HWPX files");
    assert_eq!(hwp5_count, 2, "expected 2 misnamed HWP v5 files");
    assert_eq!(other_rejected_count, 2, "expected 2 misnamed HTML files");
}

fn build_hwpx_roundtrip_source_docx(png_bytes: &[u8]) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Malgun Gothic"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="200" w:after="100"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
            </w:style>
        </w:styles>"#
    );
    let numbering_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
            </w:abstractNum>
            <w:abstractNum w:abstractNumId="2">
                <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
        </w:numbering>"#
    );
    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HWPX Header</w:t></w:r></w:p></w:hdr>"#
    );
    let footer_xml = format!(
        r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HWPX Footer</w:t></w:r></w:p></w:ftr>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t>각주 내용 Footnote</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
          <w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>한글 문서 Hangul Heading</w:t></w:r></w:p>
            <w:p>
              <w:pPr><w:jc w:val="center"/><w:ind w:left="360" w:firstLine="240"/><w:spacing w:before="120" w:after="160"/></w:pPr>
              <w:r><w:rPr><w:b/><w:i/><w:u w:val="single"/><w:color w:val="1F4E79"/></w:rPr><w:t>서식 텍스트 StyledRun</w:t></w:r>
              <w:r><w:t xml:space="preserve"> </w:t></w:r>
              <w:hyperlink r:id="rIdLink"><w:r><w:t>HancomDocs</w:t></w:r></w:hyperlink>
              <w:r><w:footnoteReference w:id="1"/></w:r>
              <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="685800"/><wp:docPr id="1" name="PngPic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="PngPic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="685800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
            </w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet Alpha</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Number One</w:t></w:r></w:p>
            <w:tbl>
              <w:tblPr>
                <w:tblW w:w="7200" w:type="dxa"/>
                <w:tblBorders>
                  <w:top w:val="single" w:sz="4" w:space="0" w:color="222222"/>
                  <w:left w:val="single" w:sz="4" w:space="0" w:color="222222"/>
                  <w:bottom w:val="single" w:sz="4" w:space="0" w:color="222222"/>
                  <w:right w:val="single" w:sz="4" w:space="0" w:color="222222"/>
                  <w:insideH w:val="single" w:sz="4" w:space="0" w:color="222222"/>
                  <w:insideV w:val="single" w:sz="4" w:space="0" w:color="222222"/>
                </w:tblBorders>
              </w:tblPr>
              <w:tblGrid><w:gridCol w:w="3600"/><w:gridCol w:w="3600"/></w:tblGrid>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="7200" w:type="dxa"/><w:gridSpan w:val="2"/><w:shd w:val="clear" w:fill="E8EEF5"/></w:tcPr><w:p><w:r><w:t>MergedHdr</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="3600" w:type="dxa"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>SpanRow</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="3600" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>CellR1C2</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:tcPr><w:tcW w:w="3600" w:type="dxa"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="3600" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>CellR2C2</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
            <w:sectPr>
              <w:headerReference w:type="default" r:id="rIdHdr"/>
              <w:footerReference w:type="default" r:id="rIdFtr"/>
              <w:pgSz w:w="11906" w:h="16838"/>
              <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
          </w:body>
        </w:document>"#
    );
    let extra_rels = format!(
        r#"<Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/pic1.png"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/hwpx" TargetMode="External"/>"#
    );
    build_package_with_parts(
        &doc_xml,
        &styles_xml,
        &extra_rels,
        &[
            ExtraPart {
                path: "word/numbering.xml",
                content_type: CONTENT_TYPE_NUMBERING,
                bytes: numbering_xml.as_bytes(),
            },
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
            ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.as_bytes(),
            },
            ExtraPart {
                path: "word/media/pic1.png",
                content_type: "",
                bytes: png_bytes,
            },
        ],
    )
}

fn assert_hwpx_roundtrip_contents(pkg: &OoxmlPackage, png_bytes: &[u8]) {
    let texts = body_direct_paragraph_texts(&pkg.main_part().root);
    assert!(texts.iter().any(|t| t.contains("한글 문서 Hangul Heading")));
    assert!(texts.iter().any(|t| t.contains("서식 텍스트 StyledRun")));
    assert!(texts.iter().any(|t| t.contains("Bullet Alpha")));
    assert!(texts.iter().any(|t| t.contains("Number One")));

    let mut tables = Vec::new();
    collect_kind(&pkg.main_part().root, NodeKind::Table, &mut tables);
    assert_eq!(tables.len(), 1);
    let rows = table_rows(tables[0]);
    assert_eq!(rows.len(), 3);
    assert_eq!(cell_text(row_cells(rows[0])[0]), "MergedHdr");
    assert_eq!(cell_text(row_cells(rows[1])[0]), "SpanRow");
    assert_eq!(cell_text(row_cells(rows[2])[1]), "CellR2C2");

    let mut num_prs = Vec::new();
    collect_elements(&pkg.main_part().root, "numPr", &mut num_prs);
    assert!(num_prs.len() >= 2, "expected list numbering preserved");

    let mut links = Vec::new();
    collect_kind(&pkg.main_part().root, NodeKind::Hyperlink, &mut links);
    assert_eq!(links.len(), 1);
    assert!(
        pkg.relationships()
            .external_targets()
            .iter()
            .any(|t| t.raw_target == "https://example.org/hwpx")
    );
    assert!(
        pkg.raw_parts()
            .iter()
            .any(|(id, bytes)| id.as_str().starts_with("word/media/") && bytes == png_bytes),
        "expected PNG image bytes preserved across HWPX round-trip"
    );

    let has_hdr = pkg.parts().iter().any(|(id, p)| {
        id.as_str().starts_with("word/header")
            && String::from_utf8(serialize_ooxml_part(p).unwrap_or_default())
                .unwrap_or_default()
                .contains("HWPX Header")
    });
    let has_ftr = pkg.parts().iter().any(|(id, p)| {
        id.as_str().starts_with("word/footer")
            && String::from_utf8(serialize_ooxml_part(p).unwrap_or_default())
                .unwrap_or_default()
                .contains("HWPX Footer")
    });
    let fn_part = pkg
        .part(&PartId::new("word/footnotes.xml").unwrap())
        .expect("footnotes preserved");
    let fn_xml = String::from_utf8(serialize_ooxml_part(fn_part).unwrap()).unwrap();
    assert!(has_hdr, "expected header preserved");
    assert!(has_ftr, "expected footer preserved");
    assert!(fn_xml.contains("각주 내용 Footnote"));
}

#[test]
fn hwpx_rich_docx_roundtrip_determinism_and_auto_detect() {
    let png_bytes = sample_png_bytes(8, 6);
    let pkg = build_hwpx_roundtrip_source_docx(&png_bytes);

    let loss = inspect_format_export_loss(&pkg, &FormatId::Hwpx);
    assert!(
        !loss.has_loss(),
        "clean rich document must report no HWPX loss, got {:?}",
        loss.categories
    );

    let registry = FormatRegistry::with_builtin_codecs();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let hwpx_a = export_document_to_hwpx(&ctx, &ExportOptions::default()).expect("export hwpx A");
    let hwpx_b = export_document_to_hwpx(&ctx, &ExportOptions::default()).expect("export hwpx B");
    assert_eq!(
        hwpx_a.bytes, hwpx_b.bytes,
        "HWPX export must be deterministic"
    );
    assert!(sniff_hwpx_zip_magic(&hwpx_a.bytes));

    {
        let mut zip = zip::ZipArchive::new(Cursor::new(&hwpx_a.bytes)).expect("open hwpx zip");
        let mut mime = String::new();
        use std::io::Read as _;
        zip.by_name("mimetype")
            .expect("mimetype entry")
            .read_to_string(&mut mime)
            .expect("read mimetype");
        assert_eq!(mime, HWPX_MIME);
        assert!(zip.by_name("Contents/header.xml").is_ok());
        assert!(zip.by_name("Contents/section0.xml").is_ok());
        assert!(zip.by_name("Contents/content.hpf").is_ok());
    }

    assert_eq!(
        registry.detect_format(&hwpx_a.bytes, Some("docx"), None),
        Some(FormatId::Hwpx),
        "HWPX entry-0 mimetype must override wrong .docx extension hint"
    );

    let re = registry
        .import_with_auto_detect(&hwpx_a.bytes, Some("docx"), None, &ImportOptions::default())
        .expect("auto-detect and re-import HWPX");
    assert_eq!(re.format, FormatId::Hwpx);
    validate_package_invariants(&re.package).expect("valid HWPX re-import invariants");

    let direct =
        import_hwpx_to_package(&hwpx_a.bytes, &ImportOptions::default()).expect("direct import");
    assert_hwpx_roundtrip_contents(&direct.package, &png_bytes);

    let docx_out = registry
        .export_bytes(
            &FormatId::Docx,
            &ExportContext {
                package: &re.package,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("re-export HWPX package to docx");
    let (reopened, _) =
        OoxmlPackage::from_bytes(&docx_out.bytes, &ResourceLimits::DEFAULT).expect("reopen docx");
    validate_package_invariants(&reopened).expect("reopened docx invariants");
}
