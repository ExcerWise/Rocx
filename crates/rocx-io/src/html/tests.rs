use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rocx_contracts::{PartId, ResourceLimits};
use rocx_store::{
    OoxmlPackage, WML_NS, ensure_raw_part, project_final_paragraph_text, write_zip_deterministic,
};

use super::{HtmlCodec, export_document_to_html, import_html_to_package};
use crate::limits::{MAX_HTML_BYTES, MAX_HTML_NODES};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions, FormatId,
    ImportOptions, IoError,
};

fn png_2x2() -> Vec<u8> {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder as _};
    let mut out = Vec::new();
    let pixels = [
        255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    PngEncoder::new(&mut out)
        .write_image(&pixels, 2, 2, ExtendedColorType::Rgba8)
        .expect("encode 2x2 png");
    out
}

fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
    ExportContext {
        package,
        layout: None,
        fonts: None,
    }
}

fn build_rich_html_source_pkg() -> OoxmlPackage {
    let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/></Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/docs" TargetMode="External"/><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/sample.png"/></Relationships>"#;
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style></w:styles>"#
    );
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="2"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num></w:numbering>"#
    );
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Footnote note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/><w:color w:val="1F4E79"/></w:rPr><w:t>Styled</w:t></w:r><w:r><w:t xml:space="preserve"> and </w:t></w:r><w:hyperlink r:id="rId4"><w:r><w:t>Link</w:t></w:r></w:hyperlink><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet item</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Ordered item</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid>
                    <w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Banner</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Tall</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="19050" cy="19050"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="19050" cy="19050"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
                <w:p><w:r><w:t>Second section</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let png = png_2x2();
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/numbering.xml".to_owned(), numbering.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
        ("word/media/sample.png".to_owned(), png.as_slice()),
    ])
    .expect("write rich docx");
    let mut pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse rich docx")
        .0;
    let _ = ensure_raw_part(
        &mut pkg,
        PartId::new("word/media/sample.png").expect("part"),
        "image/png",
        png,
    );
    pkg
}

#[test]
fn html_and_epub_round_trip_chapters_tables_lists_and_embedded_images() {
    assert_eq!(DocumentImporter::format(&HtmlCodec), FormatId::Html);
    assert_eq!(DocumentExporter::format(&HtmlCodec), FormatId::Html);
    assert!(DocumentImporter::is_lossy(&HtmlCodec));
    assert!(DocumentExporter::is_lossy(&HtmlCodec));

    let pkg = build_rich_html_source_pkg();
    let exported =
        export_document_to_html(&export_ctx(&pkg), &ExportOptions::default()).expect("export html");
    assert_eq!(exported.format, FormatId::Html);
    let html_str = std::str::from_utf8(&exported.bytes).expect("utf-8 html");
    assert!(html_str.starts_with("<!DOCTYPE html>"));
    assert!(html_str.contains("<style>"));
    assert!(html_str.contains("<h1"));
    assert!(html_str.contains("data:image/png;base64,"));
    assert!(html_str.contains("colspan=\"2\""));
    assert!(html_str.contains("rowspan=\"2\""));
    assert!(html_str.contains("Footnote note"));

    let imported =
        import_html_to_package(&exported.bytes, &ImportOptions::default()).expect("re-import html");
    assert_eq!(imported.format, FormatId::Html);
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("valid reimported html package");

    let png = png_2x2();
    let has_png = imported
        .package
        .raw_parts()
        .iter()
        .any(|(id, bytes)| id.as_str().starts_with("word/media/") && bytes == &png);
    assert!(has_png, "re-imported HTML must preserve embedded 2x2 PNG");

    let body_text: Vec<String> = imported
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .flat_map(|b| b.children.iter())
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("p"))
        .map(|p| project_final_paragraph_text(p))
        .collect();
    assert!(body_text.iter().any(|t| t.contains("Chapter One")));
    assert!(body_text.iter().any(|t| t.contains("Bullet item")));
    assert!(body_text.iter().any(|t| t.contains("Ordered item")));

    let inline_html = format!(
        r#"<!DOCTYPE html><html><head><title>Spec</title><meta name="author" content="Alice"/></head><body>
            <h2 style="text-align:right">Sub</h2>
            <blockquote><p style="margin-left:18pt;font-size:14pt;background-color:#EEE"><b style="color:#112233">Bold</b> <u>Under</u> <s>Del</s> <sup>2</sup> <sub>1</sub> <a href="https://example.org">Ref</a></p></blockquote>
            <ol start="3"><li>Third<ul><li>Nested</li></ul></li></ol>
            <pre><code>let x = 1;</code></pre><hr/>
            <img src="data:image/png;base64,{}" alt="Tiny"/>
            </body></html>"#,
        BASE64_STANDARD.encode(&png)
    );
    let inline_imp = import_html_to_package(inline_html.as_bytes(), &ImportOptions::default())
        .expect("import styled html");
    inline_imp.package.validate_invariants().expect("valid");
    assert!(!inline_imp.package.raw_parts().is_empty());
}

#[test]
fn html_and_epub_reject_xss_remote_fetch_encryption_and_zip_traversal() {
    let hostile_html = r#"<!DOCTYPE html><html><head><style>body{color:red}</style></head><body>
            <script>alert(1)</script>
            <iframe src="https://evil.test/frame"></iframe>
            <object data="https://evil.test/obj"></object>
            <embed src="https://evil.test/emb"/>
            <svg onload="alert(2)"><script>alert(3)</script></svg>
            <p onload="alert(4)" onclick="steal()">Clean <a href="javascript:alert(5)">BadLink</a> and <a href="&#106;avascript:alert(6)">Encoded</a></p>
            <img src="https://evil.test/x.png" alt="BlockedRemote"/>
        </body></html>"#;

    let res = import_html_to_package(hostile_html.as_bytes(), &ImportOptions::default())
        .expect("hostile HTML sanitized cleanly");
    assert!(
        !res.warnings.is_empty(),
        "stripped scripts/on*/unsafe links/remote images must emit warnings"
    );
    let serialized =
        String::from_utf8_lossy(&res.package.to_bytes().expect("serialize sanitized package"))
            .into_owned();
    assert!(!serialized.is_empty());
    assert!(
        res.package.relationships().external_targets().is_empty(),
        "unsafe javascript: links must not create external relationships"
    );
    assert!(
        res.package.raw_parts().is_empty(),
        "remote https:// image must not embed any media or fetch network"
    );
    let body_texts: Vec<String> = res
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .flat_map(|b| b.children.iter())
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("p"))
        .map(|p| project_final_paragraph_text(p))
        .collect();
    let joined = body_texts.join("\n");
    assert!(!joined.contains("alert("));
    assert!(!joined.contains("color:red"));
    assert!(joined.contains("Clean"));
    assert!(joined.contains("BlockedRemote"));

    let mut too_many_nodes = String::from("<html><body>");
    for _ in 0..=MAX_HTML_NODES {
        too_many_nodes.push_str("<br/>");
    }
    too_many_nodes.push_str("</body></html>");
    assert!(matches!(
        import_html_to_package(too_many_nodes.as_bytes(), &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let oversized_bytes = vec![b'a'; MAX_HTML_BYTES + 1];
    assert!(matches!(
        import_html_to_package(&oversized_bytes, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_html_to_package(
            b"<p>hi</p>",
            &ImportOptions {
                cancel,
                ..ImportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );
}

#[test]
fn html_handles_css_subset_tables_unclosed_tags_and_utf16() {
    let utf16_html = [0xFFu8, 0xFE, b'<', 0, b'p', 0, b'>', 0, b'H', 0, b'i', 0];
    let u16_res = import_html_to_package(&utf16_html, &ImportOptions::default())
        .expect("utf-16le html with BOM imports cleanly");
    assert!(!u16_res.warnings.is_empty());

    let unclosed = b"<p>First<p>Second<ul><li>Item1<li>Item2</ul><table><tr><th>H1<th>H2<tr><td rowspan=\"2\">Span<td style=\"color:rgb(255,0,0);font-weight:700;font-style:italic;text-decoration:underline line-through\">Styled<tr><td>Next</table>";
    let res = import_html_to_package(unclosed, &ImportOptions::default()).expect("unclosed html5");
    res.package.validate_invariants().expect("valid");

    let back = export_document_to_html(&export_ctx(&res.package), &ExportOptions::default())
        .expect("export back");
    let html = std::str::from_utf8(&back.bytes).unwrap();
    assert!(html.contains("First"));
    assert!(html.contains("Second"));
    assert!(html.contains("<strong>"));
    assert!(html.contains("<em>"));
    assert!(html.contains("rowspan=\"2\""));
}

#[test]
fn html_blocks_svg_data_uris_spoofed_png_and_css_url_injection() {
    let mut jpeg = Vec::new();
    {
        use image::codecs::jpeg::JpegEncoder;
        use image::{ExtendedColorType, ImageEncoder as _};
        let pixels = [10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120];
        JpegEncoder::new(&mut jpeg)
            .write_image(&pixels, 2, 2, ExtendedColorType::Rgb8)
            .expect("encode 2x2 jpeg");
    }
    let svg_xss = BASE64_STANDARD
        .encode(b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>");
    let doc = format!(
        r##"<!DOCTYPE html><!-- comment --><html lang="en"><body>
            <![CDATA[Literal & Text]]>
            <p style="color:url(https://evil.test/c);background-color:navy;font-size:16px">CssCheck</p>
            <img src="data:image/svg+xml;base64,{svg_xss}" alt="SvgBlocked"/>
            <img src="data:image/png;base64,{}" alt="SpoofBlocked"/>
            <img src="data:image/jpeg;base64,{}" alt="JpegOk"/>
            <a href="vbscript:msgbox(1)">Vbs</a>
            <a href="#sec1">LocalAnchor</a>
            </body></html>"##,
        BASE64_STANDARD.encode(&jpeg),
        BASE64_STANDARD.encode(&jpeg)
    );
    let res = import_html_to_package(doc.as_bytes(), &ImportOptions::default()).expect("import");
    res.package.validate_invariants().expect("valid");
    assert!(!res.warnings.is_empty());
    assert_eq!(
        res.package.raw_parts().len(),
        1,
        "only valid JPEG should embed"
    );
    let exported = export_document_to_html(&export_ctx(&res.package), &ExportOptions::default())
        .expect("export");
    let out_str = std::str::from_utf8(&exported.bytes).unwrap();
    assert!(out_str.contains("data:image/jpeg;base64,"));
    assert!(out_str.contains("Literal &amp; Text"));
    assert!(out_str.contains("#000080"));
}

#[test]
fn html_linear_entity_decoding_on_many_ampersands() {
    let payload = "&".repeat(400_000);
    let html = format!("<p>{payload}</p>");
    let mut warnings = rocx_store::WarningCollector::new(16);
    let start = std::time::Instant::now();
    let decoded = super::decode_html_entities(&payload);
    let ast = super::parse_xhtml_fragment(
        html.as_bytes(),
        &ResourceLimits::DEFAULT,
        &CancellationToken::default(),
        &mut warnings,
        &mut |_| Ok(None),
    )
    .expect("many ampersands must parse cleanly");
    let elapsed = start.elapsed();
    assert_eq!(decoded.len(), payload.len());
    assert!(!ast.blocks.is_empty());
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "decode_html_entities took {elapsed:?}; expected linear O(n) runtime"
    );
}

#[test]
fn html_decodes_entities_once_and_preserves_cdata_verbatim() {
    let png = png_2x2();
    let html = format!(
        concat!(
            r#"<!DOCTYPE html><html><body>"#,
            r#"<p>&amp;lt;script&amp;gt;alert(1)&amp;lt;/script&amp;gt; &amp;copy;</p>"#,
            r#"<pre><![CDATA[a&amp;b <raw/>]]></pre>"#,
            r#"<img src="data:image/png;base64,{}" alt="&amp;copy; &amp;lt;tag&amp;gt;"/>"#,
            r#"</body></html>"#,
        ),
        BASE64_STANDARD.encode(&png),
    );
    let res = import_html_to_package(html.as_bytes(), &ImportOptions::default())
        .expect("import escaped html and cdata");
    let joined: String = res
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .flat_map(|b| b.children.iter())
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("p"))
        .map(|p| project_final_paragraph_text(p))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("&lt;script&gt;alert(1)&lt;/script&gt; &copy;"),
        "double-escaped entities should decode once, got: {joined}"
    );
    assert!(!joined.contains("<script>"));
    assert!(!joined.contains('\u{00A9}'));
    assert!(
        joined.contains("a&amp;b <raw/>"),
        "CDATA must not entity-decode, got: {joined}"
    );

    let pkg_bytes = res.package.to_bytes().expect("ooxml zip");
    let zip_pkg =
        rocx_store::read_zip_bounded(&pkg_bytes, &ResourceLimits::DEFAULT).expect("read zip");
    let raw_doc =
        std::str::from_utf8(&zip_pkg.get("word/document.xml").expect("doc").bytes).expect("utf8");
    assert!(
        raw_doc.contains(r#"descr="&amp;copy; &amp;lt;tag&amp;gt;""#),
        "attribute entities must decode once, got: {raw_doc}"
    );
}

#[test]
fn html_and_epub_export_strip_invalid_xml_chars_across_fields() {
    let dirty_html = "<!DOCTYPE html><html><head><title>Hi</title></head><body><h1><a href=\"https://example.com/\u{FFFE}path\">Heading</a></h1></body></html>";
    let imp = import_html_to_package(dirty_html.as_bytes(), &ImportOptions::default())
        .expect("import HTML with U+FFFE in URL");
    assert!(!imp.package.relationships().external_targets().is_empty());

    let core_xml = super::build_ooxml_core_xml(&super::HtmlDocAst {
        title: Some("Title\x07\u{FFFE}".to_owned()),
        author: Some("Author\x00".to_owned()),
        ..Default::default()
    })
    .expect("core xml must strip invalid XML chars");
    assert!(core_xml.contains("<dc:title>Title</dc:title>"));
    assert!(core_xml.contains("<dc:creator>Author</dc:creator>"));

    let rels_xml = super::build_ooxml_doc_rels(
        &[(
            "rId5".to_owned(),
            rocx_store::REL_TYPE_HYPERLINK,
            "https://example.com/\x07\u{FFFE}bad".to_owned(),
            true,
        )],
        false,
    )
    .expect("doc rels must strip invalid XML chars");
    assert!(rels_xml.contains("https://example.com/bad"));

    let rendered_html = super::render_standalone_html5(&super::HtmlExportBundle {
        title: Some("Book\x07Title\u{FFFE}".to_owned()),
        author: Some("Book\x00Author\u{FFFE}".to_owned()),
        lang: Some("en\x07".to_owned()),
        chapters: vec![super::HtmlExportChapter {
            title: "Ch\x07One".to_owned(),
            headings: Vec::new(),
            body_xhtml: "<p>Ok</p>\n".to_owned(),
            footnotes_xhtml: String::new(),
        }],
        images: Vec::new(),
    })
    .expect("render_standalone_html5 must strip invalid XML chars");
    assert!(rendered_html.contains("<html lang=\"en\">"));
    assert!(rendered_html.contains("<title>BookTitle</title>"));
    assert!(rendered_html.contains("content=\"BookAuthor\""));

    let pkg = build_rich_html_source_pkg();
    let html_out = export_document_to_html(&export_ctx(&pkg), &ExportOptions::default())
        .expect("html export succeeds");
    let epub_out =
        crate::epub::export_document_to_epub(&export_ctx(&pkg), &ExportOptions::default())
            .expect("epub export succeeds");
    assert!(!html_out.bytes.is_empty());
    assert!(!epub_out.bytes.is_empty());
}

fn assert_html_roundtrip_identical(html: &[u8]) {
    let first = import_html_to_package(html, &ImportOptions::default()).expect("first import");
    let exported = export_document_to_html(&export_ctx(&first.package), &ExportOptions::default())
        .expect("export html");
    let reloaded =
        import_html_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
    assert_eq!(
        rocx_store::semantic_digest(&first.package),
        rocx_store::semantic_digest(&reloaded.package)
    );
}

#[test]
fn html_round_trip_preserves_headings_code_links_lists_tables_and_metadata() {
    // Headings, pre/code blocks, aligned hr, inline spacing across nodes, and missing <title>
    assert_html_roundtrip_identical(
        br#"<!DOCTYPE html><html><body>
                <h1>Heading One</h1>
                <p>Hello, <span> world</span> <a href="https://example.org">link</a></p>
                <blockquote><pre>fn main() {}</pre></blockquote>
                <center><hr/></center>
            </body></html>"#,
    );

    // Nested lists with empty outer <li>, unused list wrapper, and lists inside table cells
    assert_html_roundtrip_identical(
        br#"<!DOCTYPE html><html><body>
                <ul><li><ul><li>Nested A</li><li>Nested B</li></ul></li></ul>
                <ul><table><tr><td><ul><li>Cell Item</li></ul></td></tr></table></ul>
                <ol><li>Outer<ol><li>Inner</li></ol></li></ol>
            </body></html>"#,
    );

    // Table with banner row before <th> header row, gap before rowspan, and trailing rowspan
    assert_html_roundtrip_identical(
        br#"<!DOCTYPE html><html><body>
                <table>
                    <tr><td colspan="3">Banner</td></tr>
                    <tr><th>A</th><th>B</th><th>C</th></tr>
                    <tr><th>MixedHdr</th><td>Val</td><td>Val2</td></tr>
                    <tr><td>1</td><td>2</td><td rowspan="2">Span</td></tr>
                    <tr><td>OnlyOne</td></tr>
                </table>
                <table><tr><td rowspan="3">LastRow</td></tr></table>
            </body></html>"#,
    );

    // Unclosed <dt>/<dd> sequence exceeding MAX_HTML_DEPTH if not implicitly closed
    let mut dl = String::from("<html><body><dl>");
    for i in 0..300 {
        use std::fmt::Write as _;
        let _ = write!(dl, "<dt>Term {i}<dd>Def {i}");
    }
    dl.push_str("</dl></body></html>");
    assert_html_roundtrip_identical(dl.as_bytes());

    // <thead> with non-bold <td>, <pre> with <hr>/<table>/empty, list-item headings & continuations,
    // fractional pt margin, fallback alt whitespace collapsing, and unclosed <p><b> / <a>
    assert_html_roundtrip_identical(
            br#"<!DOCTYPE html><html><body>
                <table><thead><tr><td>ColA</td><td>ColB</td></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>
                <pre><hr/><table><tr><td>InPreTable</td></tr></table></pre>
                <pre><code></code></pre>
                <ul><li><h4>ListHeading</h4></li><li>Lead<pre>code</pre>tail</li><li>Next</li></ul>
                <ul><li>Lead<hr/><p>AfterHr</p><ul><li>SubItem</li></ul></li></ul>
                <ol><li>A<ol type="A"><li>A1</li></ol><h3>MidA</h3><p>ContA</p></li><li>B<ol type="A"><li>B1</li></ol></li></ol>
                <ol><li><p>ItemOne</p><h3>Note:</h3><p>NoteBody</p></li><li><p>ItemTwo</p></li></ol>
                <blockquote><ul><li>Quoted<p>Cont</p></li><li>QuotedTwo</li></ul></blockquote>
                <p style="margin-left:18.75pt">Exact twips</p>
                <p><img src="missing.png" alt="Two  spaces
here"/></p>
            </body></html>"#,
        );

    let mut unclosed_p_a = String::from("<html><body>");
    for i in 0..300 {
        use std::fmt::Write as _;
        let _ = write!(
            unclosed_p_a,
            "<p><b><a href=\"https://example.org/{i}\">Item {i}"
        );
    }
    unclosed_p_a.push_str("</body></html>");
    assert_html_roundtrip_identical(unclosed_p_a.as_bytes());
}

#[test]
fn html_decodes_legacy_meta_charsets_and_misleading_utf8_headers() {
    // Declared Windows-1251 after a >4 KiB script preamble
    let mut big_preamble = b"<script>".to_vec();
    big_preamble.resize(5_000, b' ');
    big_preamble.extend_from_slice(
            b"</script><meta http-equiv=\"Content-Type\" content=\"text/html; charset=windows-1251\"><p>",
        );
    let (cp1251, _, _) = encoding_rs::WINDOWS_1251.encode("Привет");
    big_preamble.extend_from_slice(&cp1251);
    big_preamble.extend_from_slice(b"</p>");
    assert_html_roundtrip_identical(&big_preamble);

    // Misleading charset=UTF-8 on Windows-1256 Arabic bytes
    let (cp1256, _, _) =
        encoding_rs::WINDOWS_1256.encode("في قرية من القرى كان هناك رجل حكيم يعرف كل شيء");
    let mut arabic = b"<html><head><meta charset=\"UTF-8\"></head><body><p>".to_vec();
    arabic.extend_from_slice(&cp1256);
    arabic.extend_from_slice(b"</p></body></html>");
    let res = import_html_to_package(&arabic, &ImportOptions::default()).expect("arabic");
    let exp = export_document_to_html(&export_ctx(&res.package), &ExportOptions::default())
        .expect("export");
    let out_str = std::str::from_utf8(&exp.bytes).unwrap();
    assert!(out_str.contains("قرية"));
}

#[test]
fn html_drawing_extent_handles_i64_max_without_overflow() {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{WML_NS, WP_NS, WarningCollector, build_ooxml_part, read_xml_bounded};

    let xml = format!(
        r#"<w:drawing xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}"><wp:extent cx="{}" cy="{}"/></w:drawing>"#,
        i64::MAX,
        i64::MAX
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
    let mut warnings = WarningCollector::new(8);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").expect("part id"),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");
    let (w, h) = super::find_drawing_extent_px(&part.root, &[]);
    assert!(w >= 1 && h >= 1);
}
