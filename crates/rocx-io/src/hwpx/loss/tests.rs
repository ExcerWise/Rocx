use rocx_contracts::{PartId, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_XML, DRAWINGML_NS, OMML_NS,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS, REL_TYPE_COMMENTS, REL_TYPE_FOOTNOTES,
    REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, VML_NS, WML_NS, WP_NS, WPS_NS, ensure_raw_part, write_zip_deterministic,
};

use super::{HwpxLossCategory, inspect_hwpx_save_loss};

fn package_with_parts(
    doc_xml: &str,
    extra_rels: &str,
    extra_parts: &[(&str, &str, &[u8])],
) -> OoxmlPackage {
    let mut ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    for (path, content_type, _) in extra_parts {
        if !content_type.is_empty() {
            ct.push_str(&format!(
                r#"<Override PartName="/{path}" ContentType="{content_type}"/>"#
            ));
        }
    }
    ct.push_str("</Types>");

    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>{extra_rels}</Relationships>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let mut entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ];
    for (path, _, bytes) in extra_parts {
        entries.push(((*path).to_owned(), bytes));
    }
    let zip = write_zip_deterministic(&entries).expect("write test zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0
}

#[test]
fn clean_document_with_formatting_tables_images_notes_headers_and_links_has_no_loss() {
    let blank = OoxmlPackage::new_blank();
    let blank_insp = inspect_hwpx_save_loss(&blank);
    assert!(!blank_insp.has_unsupported_formatting());
    assert!(blank_insp.categories.is_empty());

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{OPC_RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:jc w:val="center"/></w:pPr>
                        <w:bookmarkStart w:id="1" w:name="bm1"/>
                        <w:r><w:rPr><w:b/><w:color w:val="1F4E79"/></w:rPr><w:t>Hello</w:t></w:r>
                        <w:bookmarkEnd w:id="1"/>
                        <w:hyperlink r:id="rIdLink"><w:r><w:t>Site</w:t></w:r></w:hyperlink>
                        <w:r><w:footnoteReference w:id="1"/></w:r>
                        <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let rels = format!(
        r#"<Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org" TargetMode="External"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
    );
    let pkg = package_with_parts(
        &doc_xml,
        &rels,
        &[
            (
                "word/header1.xml",
                CONTENT_TYPE_HEADER,
                header_xml.as_bytes(),
            ),
            (
                "word/footnotes.xml",
                CONTENT_TYPE_FOOTNOTES,
                footnotes_xml.as_bytes(),
            ),
            ("word/media/img1.png", "", &[0x89, b'P', b'N', b'G']),
        ],
    );
    let insp = inspect_hwpx_save_loss(&pkg);
    assert!(
        !insp.has_unsupported_formatting(),
        "unexpected HWPX loss categories: {:?}",
        insp.categories
    );
}

#[test]
fn detects_all_hwpx_loss_categories_and_uses_valid_export_loss_i18n_keys() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}" xmlns:wps="{WPS_NS}" xmlns:v="{VML_NS}" xmlns:a="{DRAWINGML_NS}">
                <w:body>
                    <w:p>
                        <m:oMathPara><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></m:oMathPara>
                        <w:ins w:id="1" w:author="A"><w:r><w:t>Added</w:t></w:r></w:ins>
                        <w:del w:id="2" w:author="A"><w:r><w:delText>Removed</w:delText></w:r></w:del>
                        <w:r><w:drawing><wps:wsp/></w:drawing></w:r>
                        <w:r><w:pict><v:shape id="s1"/></w:pict></w:r>
                        <w:r><w:drawing><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></w:drawing></w:r>
                        <w:fldSimple w:instr=" TOC "><w:r><w:t>1</w:t></w:r></w:fldSimple>
                        <w:r><w:fldChar w:fldCharType="begin"/><w:instrText> FORMTEXT </w:instrText><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>Ctrl</w:t></w:r></w:p></w:sdtContent></w:sdt>
                </w:body>
            </w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="A"><w:p><w:r><w:t>Hi</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let rels =
        format!(r#"<Relationship Id="rIdC" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>"#);
    let mut pkg = package_with_parts(
        &doc_xml,
        &rels,
        &[(
            "word/comments.xml",
            CONTENT_TYPE_COMMENTS,
            comments_xml.as_bytes(),
        )],
    );
    ensure_raw_part(
        &mut pkg,
        PartId::new("word/vbaProject.bin").expect("vba part"),
        "application/octet-stream",
        vec![1, 2, 3],
    )
    .expect("attach vba");

    let insp = inspect_hwpx_save_loss(&pkg);
    assert!(insp.has_unsupported_formatting());
    assert_eq!(
        insp.categories,
        vec![
            HwpxLossCategory::ContentControlsAndForms,
            HwpxLossCategory::MathEquations,
            HwpxLossCategory::DrawingsAndShapes,
            HwpxLossCategory::EmbeddedObjectsAndMacros,
            HwpxLossCategory::CommentsAndRevisions,
            HwpxLossCategory::AdvancedSectionAndFieldFeatures,
        ]
    );
    for cat in &insp.categories {
        assert!(
            cat.i18n_key().starts_with("exportLoss.loss."),
            "unexpected i18n key {}",
            cat.i18n_key()
        );
        assert!(!cat.as_str().is_empty());
    }
}

#[test]
fn non_raster_media_parts_flag_drawings_and_shapes_while_raster_media_does_not() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Media test</w:t></w:r></w:p></w:body></w:document>"#
    );
    for (path, mime) in [
        ("word/media/diagram.svg", "image/svg+xml"),
        ("word/media/vector.emf", "image/x-emf"),
        ("word/media/meta.wmf", "image/x-wmf"),
        ("word/media/scan.tiff", "image/tiff"),
    ] {
        let mut pkg = package_with_parts(&doc_xml, "", &[]);
        ensure_raw_part(
            &mut pkg,
            PartId::new(path).expect("media part"),
            mime,
            b"dummy".to_vec(),
        )
        .expect("attach non-raster media");
        let insp = inspect_hwpx_save_loss(&pkg);
        assert_eq!(
            insp.categories,
            vec![HwpxLossCategory::DrawingsAndShapes],
            "expected DrawingsAndShapes for {path}"
        );
    }

    let mut raster_pkg = package_with_parts(&doc_xml, "", &[]);
    ensure_raw_part(
        &mut raster_pkg,
        PartId::new("word/media/photo.png").expect("png part"),
        "image/png",
        vec![0x89, b'P', b'N', b'G'],
    )
    .expect("attach png");
    let raster_insp = inspect_hwpx_save_loss(&raster_pkg);
    assert!(raster_insp.categories.is_empty());
}
