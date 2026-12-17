use rocx_contracts::ResourceLimits;

use super::TreeDocumentStore;
use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::TreeDocOp;
use crate::package::OoxmlPackage;

#[test]
fn governing_section_form_prot_disables_forms_lock_for_paragraphs_in_that_section() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    // Section 1 has NO formProt=0 (protected); Section 2 has trailing <w:formProt w:val="0"/> on body sectPr (unprotected).
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec1ParaA</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec1Mark</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec2Para</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut store = TreeDocumentStore::new(pkg);
    let sec1_p = store.index().paragraphs()[0];
    let sec2_p = store.index().paragraphs()[2];

    assert_eq!(
        store.transact([TreeDocOp::InsertText {
            paragraph_id: sec1_p,
            offset: 0,
            text: "X".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: sec2_p,
            offset: 0,
            text: "Open ".to_owned(),
        }])
        .expect("section governed by <w:formProt w:val=\"0\"/> permits edits");
}

#[test]
fn multi_section_forms_protection_governs_textbox_paragraphs_by_anchor_section() {
    use crate::namespaces::{DRAWINGML_NS, WP_NS, WPS_NS};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let txbx_drawing = |id: u32, text: &str| {
        format!(
            r#"<w:drawing><wp:anchor><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Box{id}"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing>"#
        )
    };
    // Case 1: Sec 1 protected (no formProt=0) holds a textbox; Sec 2 unprotected (<w:formProt w:val="0"/>).
    let doc_sec1_locked = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r><w:t>Sec2</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#,
        txbx_drawing(1, "LockedBoxText")
    );
    let bytes1 = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_sec1_locked.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg1, _) = OoxmlPackage::from_bytes(&bytes1, &ResourceLimits::DEFAULT).unwrap();
    let mut store1 = TreeDocumentStore::new(pkg1);
    let box_p1 = store1.index().paragraphs()[1];
    assert!(super::is_paragraph_forms_protected(
        store1.package(),
        store1.package().main_part_id(),
        store1.index(),
        box_p1
    ));
    assert_eq!(
        store1.transact([TreeDocOp::InsertText {
            paragraph_id: box_p1,
            offset: 0,
            text: "Bypass".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    // Case 2: Sec 1 unprotected (<w:formProt w:val="0"/>) holds a textbox; Sec 2 protected.
    let doc_sec1_open = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec2Locked</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#,
        txbx_drawing(2, "OpenBoxText")
    );
    let bytes2 = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_sec1_open.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg2, _) = OoxmlPackage::from_bytes(&bytes2, &ResourceLimits::DEFAULT).unwrap();
    let mut store2 = TreeDocumentStore::new(pkg2);
    let box_p2 = store2.index().paragraphs()[1];
    assert!(!super::is_paragraph_forms_protected(
        store2.package(),
        store2.package().main_part_id(),
        store2.index(),
        box_p2
    ));
    store2
        .transact([TreeDocOp::InsertText {
            paragraph_id: box_p2,
            offset: 0,
            text: "Ok ".to_owned(),
        }])
        .expect("open section textbox paragraph must remain editable");
}

#[test]
fn compress_drawing_images_enforces_forms_protection_on_all_targets_and_headers() {
    use rocx_contracts::PartId;

    use super::is_drawing_editable;
    use crate::namespaces::{WML_NS, XmlNamespace};
    use crate::opc::{CONTENT_TYPE_HEADER, REL_TYPE_HEADER, REL_TYPE_IMAGE};
    use crate::ops::CompressedImageTarget;
    use crate::tree::{NodeKind, OoxmlElement, PartIndex};

    fn collect_drawings(root: &OoxmlElement) -> Vec<rocx_contracts::NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(el) = stack.pop() {
            if el.kind == NodeKind::Drawing {
                out.push(el.id);
            }
            for child in el.children.iter().rev() {
                if let Some(ch_el) = child.as_element() {
                    stack.push(ch_el);
                }
            }
        }
        out
    }

    const PNG_1X1: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    const JPEG_ALT: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0xFF, 0xD9,
    ];

    let drawing_xml = |id: u32, rid: &str| {
        format!(
            r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Pic{id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Pic{id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
        )
    };
    let r_ns = XmlNamespace::Rels.as_str();
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdImg2" Type="{REL_TYPE_IMAGE}" Target="media/img2.png"/></Relationships>"#
    );
    let hdr_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHImg" Type="{REL_TYPE_IMAGE}" Target="media/hdr.png"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/><w:headerReference w:type="default" r:id="rIdHdr"/></w:sectPr>
            </w:body></w:document>"#,
        drawing_xml(1, "rIdImg1"),
        drawing_xml(2, "rIdImg2"),
    );
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:p><w:r>{}</w:r></w:p></w:hdr>"#,
        drawing_xml(3, "rIdHImg"),
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/header1.xml.rels".to_owned(),
            hdr_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/media/img1.png".to_owned(), PNG_1X1),
        ("word/media/img2.png".to_owned(), PNG_1X1),
        ("word/media/hdr.png".to_owned(), PNG_1X1),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut store = TreeDocumentStore::new(pkg);

    let main_id = store.package().main_part_id().clone();
    let body_drawings = collect_drawings(&store.package().main_part().root);
    let d_prot = body_drawings[0];
    let d_open = body_drawings[1];

    let hdr_id = PartId::new("word/header1.xml").unwrap();
    let hdr_part = store.package().part(&hdr_id).unwrap();
    let hdr_idx = PartIndex::build(hdr_part);
    let d_hdr = collect_drawings(&hdr_part.root)[0];

    assert!(!is_drawing_editable(
        store.package(),
        &main_id,
        store.index(),
        d_prot
    ));
    assert!(is_drawing_editable(
        store.package(),
        &main_id,
        store.index(),
        d_open
    ));
    assert!(!is_drawing_editable(
        store.package(),
        &hdr_id,
        &hdr_idx,
        d_hdr
    ));

    // Mixed batch [open, protected] or [open, header] MUST reject cleanly.
    assert_eq!(
        store.transact([TreeDocOp::CompressDrawingImages {
            targets: vec![
                CompressedImageTarget {
                    part_id: None,
                    drawing_id: d_open,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_ALT.to_vec(),
                    reset_crop: false,
                },
                CompressedImageTarget {
                    part_id: None,
                    drawing_id: d_prot,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_ALT.to_vec(),
                    reset_crop: false,
                },
            ],
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.transact([TreeDocOp::CompressDrawingImages {
            targets: vec![
                CompressedImageTarget {
                    part_id: None,
                    drawing_id: d_open,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_ALT.to_vec(),
                    reset_crop: false,
                },
                CompressedImageTarget {
                    part_id: Some(hdr_id),
                    drawing_id: d_hdr,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_ALT.to_vec(),
                    reset_crop: false,
                },
            ],
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.transact([TreeDocOp::CompressDrawingImages {
            targets: Vec::new()
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    // Open-section-only target succeeds cleanly.
    store
        .transact([TreeDocOp::CompressDrawingImages {
            targets: vec![CompressedImageTarget {
                part_id: None,
                drawing_id: d_open,
                content_type: "image/jpeg".to_owned(),
                bytes: JPEG_ALT.to_vec(),
                reset_crop: false,
            }],
        }])
        .expect("open-section-only drawing batch succeeds under forms lock");
}

#[test]
fn forms_protected_linked_textbox_chain_enforces_section_protection_across_siblings() {
    use rocx_contracts::{NodeId, ShapePresetKind, ShapeStrokeDash};

    use crate::namespaces::{DRAWINGML_NS as A_NS, WP_NS, WPS_NS};
    use crate::ops::{ShapeInsertSpec, ShapeUpdateSpec, ShapeVerticalAnchor, read_shape_summary};
    use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    // Sec 1 (protected): holds head(id=9) and open-candidate drawing? Sec 2 (formProt=0): holds open boxes.
    let inline_tx = |id: u32, inner: &str| {
        format!(
            r#"<w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="{id}" name="B{id}"/><a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>{inner}<wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        )
    };
    // Chain 9 spans Sec1 (protected head H9) -> Sec2 (unprotected follower F9).
    // Chain 8 spans Sec2 (unprotected head H8) -> Sec1 (protected follower F8).
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p>{}</w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr>{}</w:p>
                <w:p>{}</w:p>
                <w:p>{}</w:p>
                <w:p/>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#,
        inline_tx(
            1,
            r#"<wps:txbx id="9"><w:txbxContent><w:p><w:r><w:t>ProtHead9</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
        ),
        inline_tx(2, r#"<wps:linkedTxbx id="8" seq="1"/>"#),
        inline_tx(3, r#"<wps:linkedTxbx id="9" seq="1"/>"#),
        inline_tx(
            4,
            r#"<wps:txbx id="8"><w:txbxContent><w:p><w:r><w:t>OpenHead8</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
        ),
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let main_part = pkg.main_part_id().clone();
    let mut store = TreeDocumentStore::new(pkg);
    let mut drawings = Vec::<NodeId>::new();
    fn gather(e: &OoxmlElement, out: &mut Vec<NodeId>) {
        if e.kind == NodeKind::Drawing {
            out.push(e.id);
        }
        for ch in &e.children {
            if let OoxmlNode::Element(ce) = ch {
                gather(ce, out);
            }
        }
    }
    gather(&store.package().main_part().root, &mut drawings);
    assert_eq!(drawings.len(), 4);
    let (prot_head_9, _prot_f_8, open_f_9, open_head_8) =
        (drawings[0], drawings[1], drawings[2], drawings[3]);

    // Unprotected follower F9 updating body_text routes to protected H9 -> DocumentProtected!
    assert_eq!(
        store.transact([TreeDocOp::UpdateShapeStyle {
            drawing_id: open_f_9,
            update: ShapeUpdateSpec {
                body_text: Some("Bypass Attempt".to_owned()),
                ..ShapeUpdateSpec::default()
            },
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    // Unlinking open follower F9 would strip id from protected head H9 -> DocumentProtected!
    assert_eq!(
        store.transact([TreeDocOp::UnlinkTextBox {
            drawing_id: open_f_9,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    // Unlinking open head H8 would mutate protected follower F8 -> DocumentProtected!
    assert_eq!(
        store.transact([TreeDocOp::UnlinkTextBox {
            drawing_id: open_head_8,
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    // Create an open box in Sec2 and verify linking it FROM open follower F9 (whose head H9 is protected) rejects!
    let sec2_p = store.index().paragraphs().last().copied().unwrap();
    let open_extra = store
        .transact([TreeDocOp::InsertShape {
            paragraph_id: sec2_p,
            offset: 0,
            spec: ShapeInsertSpec {
                preset: ShapePresetKind::Rect,
                width_emu: 914_400,
                height_emu: 457_200,
                name: "Extra".to_owned(),
                alt_text: None,
                fill_hex: None,
                stroke_hex: None,
                stroke_width_emu: 0,
                stroke_dash: ShapeStrokeDash::Solid,
                is_textbox: true,
                body_text: None,
                vertical_anchor: ShapeVerticalAnchor::Top,
                text_insets: None,
                head_end: None,
                tail_end: None,
            },
            anchor: None,
        }])
        .unwrap()
        .created_nodes
        .into_iter()
        .find(|&id| {
            crate::ops::find_element_in_part(store.package().main_part(), id)
                .is_some_and(|e| e.kind == NodeKind::Drawing)
        })
        .unwrap();
    assert_eq!(
        store.transact([TreeDocOp::LinkTextBoxes {
            source_drawing_id: open_f_9,
            target_drawing_id: open_extra,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        read_shape_summary(store.package(), &main_part, prot_head_9)
            .unwrap()
            .body_text,
        "ProtHead9"
    );
}

#[test]
fn barcode_ops_enforce_forms_protection_per_section() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec1Locked</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Break</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec2Open</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut store = TreeDocumentStore::new(pkg);
    let sec1_p = store.index().paragraphs()[0];
    let sec2_p = store.index().paragraphs()[2];

    let spec = crate::barcode::BarcodeSpec::default();
    assert_eq!(
        store.transact([TreeDocOp::InsertBarcode {
            paragraph_id: sec1_p,
            offset: 0,
            spec: spec.clone(),
            anchor: None,
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    let chg = store
        .transact([TreeDocOp::InsertBarcode {
            paragraph_id: sec2_p,
            offset: 0,
            spec: spec.clone(),
            anchor: None,
        }])
        .expect("InsertBarcode allowed in unprotected section");
    let did = chg.created_nodes[0];
    assert!(crate::is_drawing_editable(
        store.package(),
        store.target_part_id(),
        store.index(),
        did
    ));

    let upd = crate::barcode::BarcodeSpec {
        payload: "OPEN-EDIT".to_owned(),
        ..spec
    };
    store
        .transact([TreeDocOp::UpdateBarcode {
            drawing_id: did,
            spec: upd,
        }])
        .expect("UpdateBarcode allowed in unprotected section");
}
