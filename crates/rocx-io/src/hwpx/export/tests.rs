use std::io::{Cursor, Read as _};

use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    CONTENT_TYPE_XML, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS,
    REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
    WP_NS, project_final_paragraph_text, write_zip_deterministic,
};

use super::export_document_to_hwpx;
use crate::hwpx::import_hwpx_to_package;
use crate::hwpx::package::{HWPX_MIME, sniff_hwpx_zip_magic};
use crate::{CancellationToken, ExportContext, ExportOptions, FormatId, ImportOptions, IoError};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn sample_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([0x1F, 0x4E, 0x79, 0xFF]));
    let mut cur = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut cur, image::ImageFormat::Png)
        .expect("png");
    cur.into_inner()
}

fn build_rich_docx() -> OoxmlPackage {
    let png = sample_png();
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
            </w:styles>"#
    );
    let numbering_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum>
                <w:abstractNum w:abstractNumId="2"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
            </w:numbering>"#
    );
    let header_xml =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HdrText</w:t></w:r></w:p></w:hdr>"#);
    let footer_xml =
        format!(r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>FtrText</w:t></w:r></w:p></w:ftr>"#);
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>FnBody</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>한글 Title</w:t></w:r></w:p>
                    <w:p>
                        <w:pPr><w:jc w:val="center"/></w:pPr>
                        <w:r><w:rPr><w:b/><w:i/><w:u w:val="single"/><w:color w:val="1F4E79"/></w:rPr><w:t>BoldItalic</w:t></w:r>
                        <w:hyperlink r:id="rIdLink"><w:r><w:t>LinkText</w:t></w:r></w:hyperlink>
                        <w:r><w:footnoteReference w:id="1"/></w:r>
                        <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>BulletItem</w:t></w:r></w:p>
                    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>NumItem</w:t></w:r></w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:shd w:val="clear" w:fill="DDEEFF"/></w:tcPr><w:p><w:r><w:t>SpanHdr</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>VM</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                            <w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:footerReference w:type="default" r:id="rIdFtr"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org" TargetMode="External"/></Relationships>"#
    );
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
        ("word/numbering.xml".to_owned(), numbering_xml.as_bytes()),
        ("word/header1.xml".to_owned(), header_xml.as_bytes()),
        ("word/footer1.xml".to_owned(), footer_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/media/img1.png".to_owned(), png.as_slice()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

#[test]
fn export_hwpx_is_deterministic_valid_owpml_and_roundtrips_cleanly() {
    let pkg = build_rich_docx();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let art_a = export_document_to_hwpx(&ctx, &ExportOptions::default()).expect("export A");
    let art_b = export_document_to_hwpx(&ctx, &ExportOptions::default()).expect("export B");
    assert_eq!(art_a.format, FormatId::Hwpx);
    assert_eq!(
        art_a.bytes, art_b.bytes,
        "HWPX export must be deterministic"
    );
    assert!(sniff_hwpx_zip_magic(&art_a.bytes));

    let mut zip = zip::ZipArchive::new(Cursor::new(&art_a.bytes)).expect("open zip");
    let mut mime = String::new();
    zip.by_name("mimetype")
        .expect("mimetype")
        .read_to_string(&mut mime)
        .expect("read mime");
    assert_eq!(mime, HWPX_MIME);
    for required in [
        "version.xml",
        "META-INF/container.xml",
        "META-INF/manifest.xml",
        "Contents/content.hpf",
        "Contents/header.xml",
        "Contents/section0.xml",
        "BinData/BIN0001.png",
    ] {
        assert!(zip.by_name(required).is_ok(), "missing `{required}`");
    }

    let re = import_hwpx_to_package(&art_a.bytes, &ImportOptions::default()).expect("reimport");
    re.package.validate_invariants().expect("valid package");
    let mut texts = Vec::new();
    for child in &re.package.main_part().root.children {
        if let Some(el) = child.as_element()
            && el.is_wml("body")
        {
            for b in &el.children {
                if let Some(p) = b.as_element()
                    && p.is_wml("p")
                {
                    texts.push(project_final_paragraph_text(p));
                }
            }
        }
    }
    assert!(texts.iter().any(|t| t.contains("한글 Title")));
    assert!(texts.iter().any(|t| t.contains("BoldItalic")));
    assert!(texts.iter().any(|t| t.contains("BulletItem")));
    assert!(texts.iter().any(|t| t.contains("NumItem")));
    assert!(
        !re.package.raw_parts().is_empty(),
        "expected embedded image"
    );
    assert!(
        !re.package.external_targets().is_empty(),
        "expected hyperlink"
    );
}

#[test]
fn export_hwpx_respects_cancellation_and_skips_non_raster_media() {
    let pkg = OoxmlPackage::new_blank();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = export_document_to_hwpx(
        &ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions {
            cancel,
            ..ExportOptions::default()
        },
    )
    .expect_err("cancelled");
    assert_eq!(err, IoError::Cancelled);

    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>EndBody</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
                <w:body>
                    <w:p>
                        <w:bookmarkStart w:id="1" w:name="sec1bm"/>
                        <w:r><w:t>SecOne</w:t><w:tab/><w:br/><w:endnoteReference w:id="1"/></w:r>
                        <w:bookmarkEnd w:id="1"/>
                        <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Vec"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Vec"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdSvg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                    <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr></w:p>
                    <w:p><w:r><w:t>SecTwo</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/endnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdEn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes" Target="endnotes.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/></Relationships>"#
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
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ("word/media/vec.svg".to_owned(), b"<svg/>"),
    ])
    .expect("zip");
    let (multi_pkg, _) =
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("open multi");

    let art = export_document_to_hwpx(
        &ExportContext {
            package: &multi_pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export multi-section with svg");
    assert!(
        art.warnings
            .iter()
            .any(|w| w.kind == rocx_contracts::ImportWarningKind::Loss),
        "expected Loss warning for skipped non-raster SVG"
    );

    let mut zip_out = zip::ZipArchive::new(Cursor::new(&art.bytes)).expect("zip");
    assert!(zip_out.by_name("Contents/section0.xml").is_ok());
    assert!(zip_out.by_name("Contents/section1.xml").is_ok());
    assert!(zip_out.by_name("BinData/BIN0001.svg").is_err());
    let mut hdr_xml = String::new();
    zip_out
        .by_name("Contents/header.xml")
        .expect("header.xml")
        .read_to_string(&mut hdr_xml)
        .expect("read header.xml");
    assert!(
        hdr_xml.contains(r#"secCnt="2""#),
        "expected secCnt=\"2\" in multi-section header.xml: {hdr_xml}"
    );

    let re = import_hwpx_to_package(&art.bytes, &ImportOptions::default()).expect("reimport");
    re.package.validate_invariants().expect("valid invariants");
    assert!(
        re.package
            .part(&rocx_contracts::PartId::new("word/endnotes.xml").unwrap())
            .is_some()
    );
}

fn minimal_docx_from_body(body_inner: &str) -> OoxmlPackage {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    {body_inner}
                    <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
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
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

fn export_section0_xml(pkg: &OoxmlPackage) -> (crate::ExportArtifact, String) {
    let art = export_document_to_hwpx(
        &ExportContext {
            package: pkg,
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export");
    let mut zip_out = zip::ZipArchive::new(Cursor::new(&art.bytes)).expect("zip");
    let mut sec0 = String::new();
    zip_out
        .by_name("Contents/section0.xml")
        .expect("section0.xml")
        .read_to_string(&mut sec0)
        .expect("read section0.xml");
    (art, sec0)
}

#[test]
fn leading_and_nested_tables_wrap_in_paragraph_runs_and_roundtrip() {
    let pkg = minimal_docx_from_body(
        r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="4800"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tbl>
                            <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                            <w:tr><w:tc><w:p><w:r><w:t>NestedCell</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>OuterAfter</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#,
    );
    let (art, sec0) = export_section0_xml(&pkg);

    // Leading table shares the section-prefix paragraph rather than emitting a separate anchor <hp:p>.
    assert!(
        sec0.contains(r#"</hp:ctrl></hp:run><hp:run charPrIDRef="0"><hp:tbl "#),
        "expected leading <hp:tbl> wrapped in <hp:run> inside section-prefix <hp:p>: {sec0}"
    );
    // Every <hp:tbl> (outer and nested inside <hp:subList>) must appear directly inside <hp:run charPrIDRef="0">.
    let tbl_count = sec0.matches("<hp:tbl ").count();
    let wrapped_count = sec0.matches(r#"<hp:run charPrIDRef="0"><hp:tbl "#).count();
    assert_eq!(tbl_count, 2);
    assert_eq!(wrapped_count, 2);
    assert!(sec0.contains("</hp:tbl></hp:run></hp:p>"));

    let re = import_hwpx_to_package(&art.bytes, &ImportOptions::default()).expect("reimport");
    re.package.validate_invariants().expect("valid invariants");
    let re_doc =
        rocx_store::serialize_ooxml_element(&re.package.main_part().root).expect("serialize doc");
    assert!(re_doc.contains("NestedCell"));
    assert!(re_doc.contains("OuterAfter"));
}

#[test]
fn vmerge_emits_cumulative_cell_height_and_handles_asymmetric_and_oversized_continue() {
    let pkg = minimal_docx_from_body(
        r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="600"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Tall</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="900"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>AsymOrigin</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                </w:tr>
            </w:tbl>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>LeftOnly</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>RightNormal</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p><w:r><w:t>OversizedCont</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#,
    );
    let (art, sec0) = export_section0_xml(&pkg);

    // Table 1: 600 twips = 3000 hu, 900 twips = 4500 hu -> merged cellSz height="7500"
    assert!(
        sec0.contains(
            r#"<hp:cellSpan colSpan="1" rowSpan="2"/><hp:cellSz width="12000" height="7500"/>"#
        ),
        "expected merged 2-row cellSz height=7500 in {sec0}"
    );
    // Table 2: asymmetric gridSpan=2 origin + two vMerge Continue cells -> rowSpan="2" (not 3)
    assert!(
        sec0.contains(r#"<hp:cellSpan colSpan="2" rowSpan="2"/>"#),
        "expected asymmetric vMerge origin rowSpan=2 in {sec0}"
    );
    assert!(
        !sec0.contains(r#"rowSpan="3""#),
        "asymmetric vMerge must not double-increment rowSpan: {sec0}"
    );
    // Table 3: oversized Continue cell spanning non-matching col 1 must not be silently dropped as covered
    assert!(
        sec0.contains("OversizedCont"),
        "oversized Continue cell covering non-matching column must remain emitted: {sec0}"
    );

    let re = import_hwpx_to_package(&art.bytes, &ImportOptions::default()).expect("reimport");
    re.package.validate_invariants().expect("valid invariants");
}

#[test]
fn shape_only_drawing_unresolved_embed_and_anchor_hyperlink_emit_loss_warnings() {
    let pkg = minimal_docx_from_body(
        r#"<w:p>
                <w:r>
                    <w:drawing>
                        <wp:inline>
                            <wp:extent cx="914400" cy="457200"/>
                            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic>
                        </wp:inline>
                    </w:drawing>
                </w:r>
                <w:r>
                    <w:drawing>
                        <wp:inline>
                            <wp:extent cx="914400" cy="457200"/>
                            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rIdMissing"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                        </wp:inline>
                    </w:drawing>
                </w:r>
                <w:hyperlink w:anchor="section_bm"><w:r><w:t>InternalJump</w:t></w:r></w:hyperlink>
            </w:p>"#,
    );
    let (art, sec0) = export_section0_xml(&pkg);
    let loss_msgs: Vec<&str> = art
        .warnings
        .iter()
        .filter(|w| w.kind == rocx_contracts::ImportWarningKind::Loss)
        .map(|w| w.message.as_str())
        .collect();
    assert!(
        loss_msgs.iter().any(|m| m.contains("non-raster drawing")),
        "expected Loss warning for shape/chart without blip: {loss_msgs:?}"
    );
    assert!(
        loss_msgs.iter().any(|m| m.contains("unresolved image")),
        "expected Loss warning for unresolved r:embed: {loss_msgs:?}"
    );
    assert!(
        loss_msgs
            .iter()
            .any(|m| m.contains("internal anchor hyperlink")),
        "expected Loss warning for w:anchor hyperlink: {loss_msgs:?}"
    );
    assert!(sec0.contains("InternalJump"));
}

#[test]
fn hwpx_export_evaluates_choice_requires_and_process_content() {
    let pkg = minimal_docx_from_body(&format!(
        r#"<w:p xmlns:mc="{}" xmlns:wps="{}" xmlns:ext="urn:example:ext"
              mc:Ignorable="ext" mc:ProcessContent="ext:*">
              <ext:wrap><w:r><w:t>HwpxUnwrapped</w:t></w:r></ext:wrap>
              <mc:AlternateContent>
                <mc:Choice Requires="ext"><w:r><w:t>HwpxBadChoice</w:t></w:r></mc:Choice>
                <mc:Choice Requires="wps"><w:r><w:t>HwpxGoodChoice</w:t></w:r></mc:Choice>
                <mc:Fallback><w:r><w:t>HwpxUnusedFallback</w:t></w:r></mc:Fallback>
              </mc:AlternateContent>
              <mc:AlternateContent>
                <mc:Choice Requires="ext"><w:r><w:t>HwpxHidden</w:t></w:r></mc:Choice>
                <mc:Fallback><w:r><w:t>HwpxUsedFallback</w:t></w:r></mc:Fallback>
              </mc:AlternateContent>
            </w:p>"#,
        rocx_store::MC_NS,
        rocx_store::WPS_NS
    ));
    let (_art, sec0) = export_section0_xml(&pkg);
    assert!(sec0.contains("HwpxUnwrapped"), "{sec0}");
    assert!(sec0.contains("HwpxGoodChoice"), "{sec0}");
    assert!(sec0.contains("HwpxUsedFallback"), "{sec0}");
    assert!(!sec0.contains("HwpxBadChoice"), "{sec0}");
    assert!(!sec0.contains("HwpxUnusedFallback"), "{sec0}");
    assert!(!sec0.contains("HwpxHidden"), "{sec0}");
}

#[test]
fn hwpx_export_propagates_ancestor_mce_scope_through_wrappers_and_cells() {
    let pkg = minimal_docx_from_body(&format!(
        r#"<w:sdt xmlns:mc="{}" xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
              <w:sdtContent>
                <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
                  <w:p>
                    <sdtext:a><insext:b><w:r><w:t>HwpxWrapperChain</w:t></w:r></insext:b></sdtext:a>
                  </w:p>
                </w:ins>
                <w:tbl>
                  <w:tr>
                    <w:tc>
                      <w:p>
                        <sdtext:cellWrap><w:r><w:t>HwpxCellInherited</w:t></w:r></sdtext:cellWrap>
                      </w:p>
                    </w:tc>
                  </w:tr>
                </w:tbl>
              </w:sdtContent>
            </w:sdt>"#,
        rocx_store::MC_NS
    ));
    let (_art, sec0) = export_section0_xml(&pkg);
    assert!(sec0.contains("HwpxWrapperChain"), "{sec0}");
    assert!(sec0.contains("HwpxCellInherited"), "{sec0}");
}
