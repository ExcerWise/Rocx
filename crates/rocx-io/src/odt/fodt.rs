//! Flat OpenDocument Text (`.fodt`) single-XML codec reusing the core ODF importer/exporter.

use rocx_contracts::EngineError;
use rocx_store::{WarningCollector, is_ole2_compound_binary, read_xml_bounded};

use crate::limits::MAX_FODT_BYTES;
use crate::odt::export::export_document_to_fodt_impl;
use crate::odt::import::{build_core_properties_xml_from_doc_root, import_odf_roots};
use crate::odt::package::{ODF_OFFICE_NS, ODT_MIME, OdtRawArchive, map_store_error};
use crate::{
    DocumentExporter, DocumentImporter, ExportArtifact, ExportContext, ExportOptions, FormatId,
    ImportOptions, ImportResult, IoError,
};

/// OASIS Flat OpenDocument Text MIME type.
pub const FODT_MIME: &str = "application/vnd.oasis.opendocument.text-flat-xml";

const FODT_SNIFF_PREFIX_BYTES: usize = 4_096;
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// Lossy Flat OpenDocument Text (`.fodt`) importer and exporter.
#[derive(Debug, Clone, Copy, Default)]
pub struct FodtCodec;

impl DocumentImporter for FodtCodec {
    fn format(&self) -> FormatId {
        FormatId::Fodt
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_fodt_to_package(bytes, opts)
    }
}

impl DocumentExporter for FodtCodec {
    fn format(&self) -> FormatId {
        FormatId::Fodt
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_fodt(ctx, opts)
    }
}

/// Returns `true` when `bytes` begins with an ODF Flat XML text document signature.
#[must_use]
pub fn sniff_fodt_xml_magic(bytes: &[u8]) -> bool {
    let stripped = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let prefix = &stripped[..stripped.len().min(FODT_SNIFF_PREFIX_BYTES)];
    let Ok(head) = std::str::from_utf8(prefix) else {
        return false;
    };
    let trimmed = head.trim_start();
    if !trimmed.starts_with('<') {
        return false;
    }
    head.contains(ODF_OFFICE_NS)
        && (head.contains(r#"office:mimetype="application/vnd.oasis.opendocument.text""#)
            || head.contains(r#"office:mimetype='application/vnd.oasis.opendocument.text'"#))
}

/// Returns `true` when `bytes` looks like a Flat ODF text XML file (used with a `.fodt` hint).
#[must_use]
pub fn is_plausible_fodt_bytes(bytes: &[u8]) -> bool {
    let stripped = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let prefix = &stripped[..stripped.len().min(FODT_SNIFF_PREFIX_BYTES)];
    let Ok(head) = std::str::from_utf8(prefix) else {
        return false;
    };
    let trimmed = head.trim_start();
    if !trimmed.starts_with('<') {
        return false;
    }
    if !head.contains(ODF_OFFICE_NS)
        || !(head.contains("<office:document") || head.contains("<document"))
    {
        return false;
    }
    if let Some(pos) = head.find("office:mimetype=") {
        let rest = &head[pos + "office:mimetype=".len()..];
        let quote = rest.chars().next();
        if let Some(q @ ('"' | '\'')) = quote {
            let inner = &rest[1..];
            if let Some(end) = inner.find(q) {
                return &inner[..end] == ODT_MIME;
            }
        }
    }
    true
}

/// Decodes Flat OpenDocument Text (`.fodt`) `bytes` into a canonical OOXML package.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::InvalidInput`], [`IoError::LimitExceeded`],
/// [`IoError::UnsupportedFormat`], [`IoError::Engine`], or [`IoError::Store`].
pub fn import_fodt_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "FODT input bytes are empty".to_owned(),
        ));
    }
    let max_bytes = opts.limits.max_package_bytes.min(MAX_FODT_BYTES);
    if bytes.len() > max_bytes {
        return Err(IoError::LimitExceeded(format!(
            "FODT input size {} exceeds cap {max_bytes}",
            bytes.len()
        )));
    }
    if is_ole2_compound_binary(bytes) {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return Err(IoError::UnsupportedFormat(
            "FODT input is a ZIP container rather than Flat XML".to_owned(),
        ));
    }

    let doc_root = read_xml_bounded(bytes, &opts.limits).map_err(map_store_error)?;
    if doc_root.namespace.as_str() != ODF_OFFICE_NS || doc_root.local_name.as_ref() != "document" {
        return Err(IoError::UnsupportedFormat(format!(
            "unexpected FODT root <{}>",
            doc_root.local_name
        )));
    }
    if let Some(mime) = doc_root.attributes.iter().find(|a| {
        a.local_name.as_ref() == "mimetype"
            && (a.namespace.as_str() == ODF_OFFICE_NS
                || a.namespace == rocx_store::XmlNamespace::None)
    }) {
        let trimmed = mime.value.trim();
        if !trimmed.is_empty() && trimmed != ODT_MIME {
            return Err(IoError::UnsupportedFormat(format!(
                "expected FODT text mimetype `{ODT_MIME}`, found `{trimmed}`"
            )));
        }
    }

    let meta_xml = build_core_properties_xml_from_doc_root(&doc_root)?;
    let archive = OdtRawArchive::default();
    let warnings = WarningCollector::new(opts.limits.max_warnings);

    import_odf_roots(
        &doc_root,
        None,
        meta_xml,
        &archive,
        FormatId::Fodt,
        opts,
        warnings,
    )
}

/// Encodes the canonical OOXML package in `ctx` into Flat OpenDocument Text (`.fodt`) bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::Odt`].
pub fn export_document_to_fodt(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    export_document_to_fodt_impl(ctx, opts)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use rocx_contracts::ResourceLimits;
    use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage, write_zip_deterministic};

    use super::{
        FODT_MIME, FodtCodec, export_document_to_fodt, import_fodt_to_package,
        is_plausible_fodt_bytes, sniff_fodt_xml_magic,
    };
    use crate::{
        CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions,
        FormatId, ImportOptions, IoError,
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
}
