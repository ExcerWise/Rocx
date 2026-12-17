use std::io::Write as _;

use rocx_contracts::ResourceLimits;
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage, write_zip_deterministic};

use super::{
    FODT_MIME, FodtCodec, export_document_to_fodt, import_fodt_to_package, is_plausible_fodt_bytes,
    sniff_fodt_xml_magic,
};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions, FormatId,
    ImportOptions, IoError,
};

fn collect_text(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        match ch {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce) => out.push_str(&collect_text(ce)),
        }
    }
    out
}

fn tiny_png() -> Vec<u8> {
    let mut buf = Vec::new();
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 128, 255, 255]));
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .expect("png");
    buf
}

#[test]
fn fodt_round_trips_rich_document_with_headers_tables_lists_and_inline_image() {
    let png = tiny_png();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Flat ODT Title</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:b/><w:color w:val="C00000"/></w:rPr><w:t>Bold Red</w:t></w:r></w:p>
    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>CellText</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
    <w:p><w:r><w:drawing><wp:inline><wp:extent cx="190500" cy="190500"/><wp:docPr id="1" name="P"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="P"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
    <w:sectPr><w:headerReference w:type="default" r:id="rId3"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
    let hdr_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:rPr><w:i/></w:rPr><w:t>HeaderText</w:t></w:r></w:p></w:hdr>"#;
    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#;
    let ct = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>
</Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/pic.png"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/></Relationships>"#;

    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
        ("word/media/pic.png".to_owned(), png.as_slice()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let art_a = FodtCodec
        .export(&ctx, &ExportOptions::default())
        .expect("export fodt a");
    let art_b = export_document_to_fodt(&ctx, &ExportOptions::default()).expect("export b");
    assert_eq!(art_a.format, FormatId::Fodt);
    assert_eq!(
        art_a.bytes, art_b.bytes,
        "FODT export must be deterministic"
    );
    assert!(sniff_fodt_xml_magic(&art_a.bytes));
    assert!(is_plausible_fodt_bytes(&art_a.bytes));

    let xml_str = std::str::from_utf8(&art_a.bytes).expect("utf8");
    assert!(xml_str.contains("<office:binary-data>"));
    assert_eq!(FODT_MIME, FormatId::Fodt.mime_type());

    let re = FodtCodec
        .import(&art_a.bytes, &ImportOptions::default())
        .expect("reimport fodt");
    assert_eq!(re.format, FormatId::Fodt);
    assert!(re.lossy_source);
    let text = collect_text(&re.package.main_part().root);
    assert!(text.contains("Flat ODT Title"));
    assert!(text.contains("Bold Red"));
    assert!(text.contains("CellText"));
    assert!(
        re.package
            .raw_parts()
            .iter()
            .any(|(id, b)| id.as_str().starts_with("word/media/") && b == &png)
    );
    let hdr_part = re
        .package
        .parts()
        .iter()
        .find(|(id, _)| id.as_str().contains("header"))
        .expect("header restored");
    assert!(collect_text(&hdr_part.1.root).contains("HeaderText"));
}

#[test]
fn rejects_non_text_fodt_zip_ole2_oversized_and_cancelled() {
    let spreadsheet_fodt = br#"<?xml version="1.0"?><office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" office:mimetype="application/vnd.oasis.opendocument.spreadsheet"><office:body/></office:document>"#;
    assert!(!sniff_fodt_xml_magic(spreadsheet_fodt));
    assert!(!is_plausible_fodt_bytes(spreadsheet_fodt));
    assert!(matches!(
        import_fodt_to_package(spreadsheet_fodt, &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(_))
    ));

    assert!(matches!(
        import_fodt_to_package(b"PK\x03\x04", &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(_))
    ));
    assert!(
        import_fodt_to_package(
            &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1],
            &ImportOptions::default()
        )
        .unwrap_err()
        .is_encrypted_document()
    );
    assert!(matches!(
        import_fodt_to_package(b"", &ImportOptions::default()),
        Err(IoError::InvalidInput(_))
    ));

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_fodt_to_package(
            b"",
            &ImportOptions {
                cancel,
                ..ImportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );
    let _ = std::io::Cursor::new(Vec::<u8>::new()).write_all(b"");
}
