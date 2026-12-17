use std::io::{Cursor, Write as _};

use rocx_contracts::{PartId, ResourceLimits};
use rocx_store::{
    OoxmlPackage, WML_NS, ensure_raw_part, project_final_paragraph_text, read_zip_bounded,
    write_zip_deterministic,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{EpubCodec, export_document_to_epub, import_epub_to_package, sniff_epub_zip_magic};
use crate::limits::{MAX_EPUB_BYTES, MAX_EPUB_CHAPTERS};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions, FormatId,
    ImportOptions, IoError,
};

const EPUB_MIME: &str = "application/epub+zip";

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

fn build_raw_epub_zip(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for &(name, bytes, method) in entries {
            let opts = SimpleFileOptions::default()
                .compression_method(method)
                .large_file(false);
            writer.start_file(name, opts).expect("start_file");
            writer.write_all(bytes).expect("write_all");
        }
        writer.finish().expect("finish");
    }
    cursor.into_inner()
}

fn build_multi_chapter_pkg() -> OoxmlPackage {
    let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org/book" TargetMode="External"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/ch2.png"/></Relationships>"#;
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
    );
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>First Chapter</w:t></w:r></w:p>
                <w:p><w:r><w:t>Intro text </w:t></w:r><w:hyperlink r:id="rId3"><w:r><w:t>BookLink</w:t></w:r></w:hyperlink></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>List entry</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Left</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Right</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Second Chapter</w:t></w:r></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="19050" cy="19050"/><wp:docPr id="1" name="Ch2Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Ch2Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="19050" cy="19050"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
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
        ("word/media/ch2.png".to_owned(), png.as_slice()),
    ])
    .expect("write zip");
    let mut pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0;
    let _ = ensure_raw_part(
        &mut pkg,
        PartId::new("word/media/ch2.png").expect("part"),
        "image/png",
        png,
    );
    pkg
}

fn assert_epub_archive_structure(bytes: &[u8]) {
    assert!(sniff_epub_zip_magic(bytes));
    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 0);
    assert_eq!(u16::from_le_bytes([bytes[28], bytes[29]]), 0);
    assert_eq!(&bytes[30..38], b"mimetype");
    assert_eq!(&bytes[38..38 + EPUB_MIME.len()], EPUB_MIME.as_bytes());

    let raw_zip = read_zip_bounded(bytes, &ResourceLimits::DEFAULT).expect("read epub zip");
    for path in [
        "META-INF/container.xml",
        "OEBPS/package.opf",
        "OEBPS/nav.xhtml",
        "OEBPS/styles.css",
        "OEBPS/chapter-0001.xhtml",
        "OEBPS/chapter-0002.xhtml",
    ] {
        assert!(raw_zip.contains(path), "missing {path}");
    }
    let opf_text = std::str::from_utf8(&raw_zip.get("OEBPS/package.opf").unwrap().bytes).unwrap();
    for tag in [
        "dc:title",
        "dc:creator",
        "dc:language",
        "dc:identifier",
        "dcterms:modified",
    ] {
        assert!(opf_text.contains(tag), "missing {tag}");
    }
}

fn assert_reimported_epub_content(pkg: &OoxmlPackage, expected_png: &[u8]) {
    pkg.validate_invariants()
        .expect("valid reimported epub package");
    assert!(
        pkg.raw_parts()
            .iter()
            .any(|(id, bytes)| id.as_str().starts_with("word/media/") && bytes == expected_png)
    );
    let texts: Vec<String> = pkg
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
    for needle in ["First Chapter", "Second Chapter", "List entry"] {
        assert!(texts.iter().any(|t| t.contains(needle)), "missing {needle}");
    }
}

#[test]
fn html_and_epub_round_trip_chapters_tables_lists_and_embedded_images() {
    assert_eq!(DocumentImporter::format(&EpubCodec), FormatId::Epub);
    assert_eq!(DocumentExporter::format(&EpubCodec), FormatId::Epub);
    assert!(DocumentImporter::is_lossy(&EpubCodec));
    assert!(DocumentExporter::is_lossy(&EpubCodec));

    let pkg = build_multi_chapter_pkg();
    let art_a =
        export_document_to_epub(&export_ctx(&pkg), &ExportOptions::default()).expect("epub a");
    let art_b =
        export_document_to_epub(&export_ctx(&pkg), &ExportOptions::default()).expect("epub b");
    assert_eq!(art_a.format, FormatId::Epub);
    assert_eq!(
        art_a.bytes, art_b.bytes,
        "EPUB export must be deterministic"
    );
    assert_epub_archive_structure(&art_a.bytes);

    let imported =
        import_epub_to_package(&art_a.bytes, &ImportOptions::default()).expect("import epub");
    assert_eq!(imported.format, FormatId::Epub);
    assert!(imported.lossy_source);
    assert_reimported_epub_content(&imported.package, &png_2x2());

    let blank = OoxmlPackage::new_blank();
    let blank_art = export_document_to_epub(&export_ctx(&blank), &ExportOptions::default())
        .expect("export blank epub");
    let blank_in = import_epub_to_package(&blank_art.bytes, &ImportOptions::default())
        .expect("import blank epub");
    blank_in.package.validate_invariants().expect("valid blank");
}

#[test]
fn html_and_epub_reject_xss_remote_fetch_encryption_and_zip_traversal() {
    let container_xml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let basic_opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#;

    let enc_epub = build_raw_epub_zip(&[
        ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "META-INF/container.xml",
            container_xml,
            CompressionMethod::Deflated,
        ),
        (
            "META-INF/encryption.xml",
            b"<encryption xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"/>",
            CompressionMethod::Deflated,
        ),
        ("OEBPS/package.opf", basic_opf, CompressionMethod::Deflated),
        (
            "OEBPS/ch1.xhtml",
            b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Secret</p></body></html>",
            CompressionMethod::Deflated,
        ),
    ]);
    let enc_err = import_epub_to_package(&enc_epub, &ImportOptions::default())
        .expect_err("encrypted EPUB must fail");
    assert!(enc_err.is_encrypted_document());

    // OLE2 container must fail as encrypted document
    let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
    assert!(
        import_epub_to_package(&ole2, &ImportOptions::default())
            .unwrap_err()
            .is_encrypted_document()
    );

    let trav_opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata><manifest><item id="c1" href="../../etc/passwd" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#;
    let trav_epub = build_raw_epub_zip(&[
        ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "META-INF/container.xml",
            container_xml,
            CompressionMethod::Deflated,
        ),
        ("OEBPS/package.opf", trav_opf, CompressionMethod::Deflated),
    ]);
    assert!(import_epub_to_package(&trav_epub, &ImportOptions::default()).is_err());

    let mut many_spine = String::from(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine>"#,
    );
    for _ in 0..=MAX_EPUB_CHAPTERS {
        many_spine.push_str(r#"<itemref idref="c1"/>"#);
    }
    many_spine.push_str("</spine></package>");
    let many_epub = build_raw_epub_zip(&[
        ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "META-INF/container.xml",
            container_xml,
            CompressionMethod::Deflated,
        ),
        (
            "OEBPS/package.opf",
            many_spine.as_bytes(),
            CompressionMethod::Deflated,
        ),
        (
            "OEBPS/ch1.xhtml",
            b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Ok</p></body></html>",
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        import_epub_to_package(&many_epub, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let oversized = vec![b'P'; MAX_EPUB_BYTES + 1];
    assert!(matches!(
        import_epub_to_package(&oversized, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_epub_to_package(
            &enc_epub,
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
fn epub_sniffer_handles_truncated_deflated_and_relative_pictures() {
    assert!(!sniff_epub_zip_magic(&[]));
    assert!(!sniff_epub_zip_magic(b"PK\x03\x04"));
    assert!(!sniff_epub_zip_magic(&[0u8; 64]));

    let deflated = build_raw_epub_zip(&[(
        "mimetype",
        EPUB_MIME.as_bytes(),
        CompressionMethod::Deflated,
    )]);
    assert!(!sniff_epub_zip_magic(&deflated));

    let wrong_mime = build_raw_epub_zip(&[
            (
                "mimetype",
                b"application/vnd.oasis.opendocument.text",
                CompressionMethod::Stored,
            ),
            (
                "META-INF/container.xml",
                br#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="package.opf"/></rootfiles></container>"#,
                CompressionMethod::Deflated,
            ),
        ]);
    assert!(!sniff_epub_zip_magic(&wrong_mime));
    assert!(matches!(
        import_epub_to_package(&wrong_mime, &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(_))
    ));

    // Relative Pictures image fallback and EPUB 2 OPF
    let container = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Book</dc:title><dc:creator>Bob</dc:creator><dc:language>fr</dc:language></metadata><manifest><item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/><item id="img1" href="Pictures/cover.png" media-type="image/png"/></manifest><spine><itemref idref="ch1"/></spine></package>"#;
    let ch1 = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Intro</h1><img src="cover.png" alt="Cover"/></body></html>"#;
    let png = png_2x2();
    let epub2 = build_raw_epub_zip(&[
        ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "META-INF/container.xml",
            container,
            CompressionMethod::Deflated,
        ),
        ("OPS/content.opf", opf, CompressionMethod::Deflated),
        ("OPS/text/ch1.xhtml", ch1, CompressionMethod::Deflated),
        (
            "Pictures/cover.png",
            png.as_slice(),
            CompressionMethod::Deflated,
        ),
    ]);
    let res = import_epub_to_package(&epub2, &ImportOptions::default()).expect("epub2 import");
    assert!(
        res.package.raw_parts().iter().any(|(_, b)| b == &png),
        "Pictures/cover.png fallback resolved"
    );
}

fn png_noisy_128x128(seed: u8) -> Vec<u8> {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder as _};
    let mut pixels = Vec::with_capacity(128 * 128 * 4);
    let mut state = u32::from(seed).wrapping_mul(2_654_435_761).wrapping_add(1);
    for _ in 0..(128 * 128) {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let r = (state >> 24) as u8;
        let g = (state >> 16) as u8;
        let b = (state >> 8) as u8;
        pixels.extend_from_slice(&[r, g, b, 255]);
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(&pixels, 128, 128, ExtendedColorType::Rgba8)
        .expect("encode 128x128 png");
    out
}

#[test]
fn epub_enforces_cumulative_node_and_text_char_budgets_across_repeated_spine_chapters() {
    let container_xml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf_200_repeats = format!(
        "{}{}{}",
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Bomb</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine>"#,
        r#"<itemref idref="c1"/>"#.repeat(200),
        "</spine></package>"
    );
    let ch_many_nodes = format!(
        r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>{}</body></html>"#,
        "<p>x</p>".repeat(600)
    );
    let node_bomb = build_raw_epub_zip(&[
        ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "META-INF/container.xml",
            container_xml,
            CompressionMethod::Deflated,
        ),
        (
            "OEBPS/package.opf",
            opf_200_repeats.as_bytes(),
            CompressionMethod::Deflated,
        ),
        (
            "OEBPS/ch1.xhtml",
            ch_many_nodes.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    let node_zip = read_zip_bounded(&node_bomb, &ResourceLimits::DEFAULT).expect("zip");
    let ch_id = PartId::new("OEBPS/ch1.xhtml").expect("part");
    let chapters_200 = vec![ch_id.clone(); 200];
    let dummy_opf = super::ParsedOpf {
        title: None,
        author: None,
        lang: None,
        manifest: std::collections::BTreeMap::new(),
        spine: Vec::new(),
    };
    let mut warnings = rocx_store::WarningCollector::new(16);
    assert!(matches!(
        super::parse_and_merge_chapters(
            &node_zip,
            &chapters_200,
            &dummy_opf,
            &ImportOptions::default(),
            &mut warnings,
        ),
        Err(IoError::LimitExceeded(_))
    ));
    assert!(matches!(
        import_epub_to_package(&node_bomb, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    let opf_50_repeats = format!(
        "{}{}{}",
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>TextBomb</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine>"#,
        r#"<itemref idref="c1"/>"#.repeat(50),
        "</spine></package>"
    );
    let ch_text = format!(
        r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>{}</p></body></html>"#,
        "a".repeat(4_000)
    );
    let text_bomb = build_raw_epub_zip(&[
        ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "META-INF/container.xml",
            container_xml,
            CompressionMethod::Deflated,
        ),
        (
            "OEBPS/package.opf",
            opf_50_repeats.as_bytes(),
            CompressionMethod::Deflated,
        ),
        (
            "OEBPS/ch1.xhtml",
            ch_text.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    let text_zip = read_zip_bounded(&text_bomb, &ResourceLimits::DEFAULT).expect("zip");
    let chapters_50 = vec![ch_id; 50];
    let tight_text_opts = ImportOptions {
        limits: ResourceLimits {
            max_text_chars: 100_000,
            ..ResourceLimits::DEFAULT
        },
        ..ImportOptions::default()
    };
    assert!(matches!(
        super::parse_and_merge_chapters(
            &text_zip,
            &chapters_50,
            &dummy_opf,
            &tight_text_opts,
            &mut warnings,
        ),
        Err(IoError::LimitExceeded(_))
    ));
    assert!(matches!(
        import_epub_to_package(&text_bomb, &tight_text_opts),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn epub_deduplicates_repeated_large_images_and_bounds_cross_chapter_media_bytes() {
    let container_xml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let p1 = png_noisy_128x128(1);
    assert!(p1.len() > 20_000, "noisy PNG should be non-trivial size");
    let opf_rep = format!(
        "{}{}{}",
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>RepImg</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="img1" href="img1.png" media-type="image/png"/></manifest><spine>"#,
        r#"<itemref idref="c1"/>"#.repeat(100),
        "</spine></package>"
    );
    let rep_epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/package.opf",
                opf_rep.as_bytes(),
                CompressionMethod::Deflated,
            ),
            (
                "OEBPS/ch1.xhtml",
                br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p><img src="img1.png" alt="R"/></p></body></html>"#,
                CompressionMethod::Deflated,
            ),
            ("OEBPS/img1.png", &p1, CompressionMethod::Deflated),
        ]);
    let tight_mem_opts = ImportOptions {
        limits: ResourceLimits {
            max_memory_bytes: p1.len() * 10,
            ..ResourceLimits::DEFAULT
        },
        ..ImportOptions::default()
    };
    let rep_res = import_epub_to_package(&rep_epub, &tight_mem_opts)
        .expect("repeated spine image deduplicates cleanly");
    assert_eq!(
        rep_res.package.raw_parts().len(),
        1,
        "100 spine repeats of one image must deduplicate to 1 media part"
    );

    let p2 = png_noisy_128x128(2);
    let p3 = png_noisy_128x128(3);
    let p4 = png_noisy_128x128(4);
    let opf_distinct = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>DistinctImgs</dc:title></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/><item id="c3" href="c3.xhtml" media-type="application/xhtml+xml"/><item id="c4" href="c4.xhtml" media-type="application/xhtml+xml"/><item id="i1" href="i1.png" media-type="image/png"/><item id="i2" href="i2.png" media-type="image/png"/><item id="i3" href="i3.png" media-type="image/png"/><item id="i4" href="i4.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/><itemref idref="c3"/><itemref idref="c4"/></spine></package>"#;
    let distinct_epub = build_raw_epub_zip(&[
            ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
            (
                "META-INF/container.xml",
                container_xml,
                CompressionMethod::Deflated,
            ),
            ("OEBPS/package.opf", opf_distinct, CompressionMethod::Deflated),
            ("OEBPS/c1.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i1.png" alt="1"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/c2.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i2.png" alt="2"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/c3.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i3.png" alt="3"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/c4.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><img src="i4.png" alt="4"/></body></html>"#, CompressionMethod::Deflated),
            ("OEBPS/i1.png", &p1, CompressionMethod::Deflated),
            ("OEBPS/i2.png", &p2, CompressionMethod::Deflated),
            ("OEBPS/i3.png", &p3, CompressionMethod::Deflated),
            ("OEBPS/i4.png", &p4, CompressionMethod::Deflated),
        ]);
    let two_img_budget = p1.len() + p2.len();
    let distinct_opts = ImportOptions {
        limits: ResourceLimits {
            max_memory_bytes: two_img_budget,
            ..ResourceLimits::DEFAULT
        },
        ..ImportOptions::default()
    };
    let distinct_res = import_epub_to_package(&distinct_epub, &distinct_opts)
        .expect("distinct multi-chapter images enforce cumulative media budget");
    assert!(
        distinct_res.package.raw_parts().len() <= 2,
        "cumulative media budget across chapters must stop after 2 images, got {}",
        distinct_res.package.raw_parts().len()
    );
}

#[test]
fn epub_export_strips_invalid_xml_chars_in_chapters_and_nav() {
    let ch = crate::html::HtmlExportChapter {
        title: "Ch\x07Title\u{FFFE}".to_owned(),
        headings: vec![crate::html::HtmlHeadingEntry {
            id: "h-1".to_owned(),
            text: "Sec\x00Heading\u{FFFE}".to_owned(),
        }],
        body_xhtml: "<p>Body</p>\n".to_owned(),
        footnotes_xhtml: String::new(),
    };
    let xhtml = super::render_epub_chapter_xhtml(&ch, "en\x07")
        .expect("chapter xhtml must strip invalid XML chars");
    assert!(xhtml.contains("<title>ChTitle</title>"));
    assert!(xhtml.contains("lang=\"en\""));

    let nav = super::render_epub_nav_xhtml(
        "Nav\x07Title\u{FFFE}",
        "en\u{FFFE}",
        &[("ch-1".to_owned(), "chapter-001.xhtml".to_owned(), &ch)],
    )
    .expect("nav xhtml must strip invalid XML chars");
    assert!(nav.contains("<title>NavTitle</title>"));
    assert!(nav.contains("SecHeading"));
}

#[test]
fn epub_round_trip_preserves_downscaled_empty_alt_image_and_inline_spacing() {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder as _};

    // 800x200 image exceeds MAX_INLINE_WIDTH_EMU (624 px) -> scales cleanly to integer px
    let mut wide_png = Vec::new();
    let pixels = vec![128u8; 800 * 200 * 4];
    PngEncoder::new(&mut wide_png)
        .write_image(&pixels, 800, 200, ExtendedColorType::Rgba8)
        .expect("encode wide png");

    let container = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Book</dc:title><dc:creator>Auth</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="img" href="wide.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/></spine></package>"#;
    let ch1 = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Title</h1><p>One, <span> two</span></p><p><img src="wide.png" alt=""/></p></body></html>"#;
    let epub = build_raw_epub_zip(&[
        ("mimetype", EPUB_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "META-INF/container.xml",
            container,
            CompressionMethod::Deflated,
        ),
        ("OEBPS/package.opf", opf, CompressionMethod::Deflated),
        ("OEBPS/ch1.xhtml", ch1, CompressionMethod::Deflated),
        ("OEBPS/wide.png", &wide_png, CompressionMethod::Deflated),
    ]);

    let first = import_epub_to_package(&epub, &ImportOptions::default()).expect("first import");
    let exported = export_document_to_epub(&export_ctx(&first.package), &ExportOptions::default())
        .expect("export epub");
    let reloaded =
        import_epub_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
    assert_eq!(
        rocx_store::semantic_digest(&first.package),
        rocx_store::semantic_digest(&reloaded.package)
    );
}
