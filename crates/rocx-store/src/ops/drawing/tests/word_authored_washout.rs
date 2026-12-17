use super::*;

#[test]
fn word_authored_washout_lum_parses_as_washout_and_compress_rejects_media_card() {
    use rocx_contracts::{ImageColorMode, ImageEffectsSpec};

    use crate::namespaces::{DRAWINGML_NS, PIC_NS, WML_NS, WP_NS, XmlNamespace};
    use crate::ops::drawing::{CompressedImageTarget, read_drawing_effects};
    use crate::ops::{EmbeddedMediaSpec, TreeDocOp};

    let r_ns = XmlNamespace::Rels.as_str();
    let word_washout_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{r_ns}"><w:body><w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Wash"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Wash"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"><a:lum bright="70000" contrast="-70000"/></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let word_store = TreeDocumentStore::new(pkg_from_doc_xml(&word_washout_xml));
    let drawing_id = word_store.index().drawings()[0];
    let d_elem = find_element_in_part(word_store.package().main_part(), drawing_id).unwrap();
    assert_eq!(
        read_drawing_effects(d_elem),
        ImageEffectsSpec {
            color_mode: ImageColorMode::Washout,
            brightness: 0,
            contrast: 0,
            ..ImageEffectsSpec::default()
        }
    );

    // Grayscale + 70/-70 must stay Grayscale rather than collapsing into Washout.
    let gray_lum_xml = word_washout_xml.replace(
        r#"<a:lum bright="70000" contrast="-70000"/>"#,
        r#"<a:grayscl/><a:lum bright="70000" contrast="-70000"/>"#,
    );
    let gray_store = TreeDocumentStore::new(pkg_from_doc_xml(&gray_lum_xml));
    let gd_elem = find_element_in_part(
        gray_store.package().main_part(),
        gray_store.index().drawings()[0],
    )
    .unwrap();
    assert_eq!(
        read_drawing_effects(gd_elem),
        ImageEffectsSpec {
            color_mode: ImageColorMode::Grayscale,
            brightness: 70,
            contrast: -70,
            ..ImageEffectsSpec::default()
        }
    );

    // Rocx-authored Normal with explicit 70/-70 keeps Normal on round-trip.
    let mut norm_store = TreeDocumentStore::new(pkg_from_doc_xml(&format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    )));
    let pid = norm_store.index().paragraphs()[0];
    let ins = norm_store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: pid,
            offset: 0,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: PNG_BYTES.to_vec(),
            name: "Norm".to_owned(),
            alt_text: None,
            anchor: None,
        }])
        .expect("insert drawing");
    let norm_did = *ins.created_nodes.last().unwrap();
    let norm_fx = ImageEffectsSpec {
        color_mode: ImageColorMode::Normal,
        brightness: 70,
        contrast: -70,
        ..ImageEffectsSpec::default()
    };
    norm_store
        .transact([TreeDocOp::SetDrawingEffects {
            drawing_id: norm_did,
            effects: norm_fx,
        }])
        .expect("set Normal 70/-70");
    let norm_elem = find_element_in_part(norm_store.package().main_part(), norm_did).unwrap();
    assert_eq!(read_drawing_effects(norm_elem), norm_fx);

    // CompressDrawingImages must reject embedded media cards directly.
    let mut media_store = TreeDocumentStore::new(pkg_from_doc_xml(&format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>M</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    )));
    let m_pid = media_store.index().paragraphs()[0];
    let m_ins = media_store
        .transact([TreeDocOp::InsertEmbeddedMedia {
            paragraph_id: m_pid,
            offset: 0,
            spec: EmbeddedMediaSpec::LocalMedia {
                filename: "clip.mp4".to_owned(),
                bytes: b"\x00\x00\x00\x18ftypmp42".to_vec(),
                label: Some("Clip".to_owned()),
                width_emu: None,
                height_emu: None,
                poster_image: Some(crate::ops::MediaPosterImage {
                    content_type: "image/png".to_owned(),
                    bytes: PNG_BYTES.to_vec(),
                }),
                anchor: None,
            },
        }])
        .expect("insert local media");
    let media_did = m_ins.created_nodes[0];
    assert!(matches!(
        media_store.transact([TreeDocOp::CompressDrawingImages {
            targets: vec![CompressedImageTarget {
                part_id: None,
                drawing_id: media_did,
                content_type: "image/jpeg".to_owned(),
                bytes: JPEG_BYTES.to_vec(),
                reset_crop: false,
            }],
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
}

#[test]
fn compress_drawing_images_handles_in_place_shared_and_cross_part_media() {
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS, XmlNamespace};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
        REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES,
        write_zip_deterministic,
    };
    use crate::ops::drawing::CompressedImageTarget;
    use crate::package_edit::validate_package_invariants;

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

    // Distinct valid-prefix PNG payload for compressed replacement.
    let mut alt_png = PNG_BYTES.to_vec();
    alt_png.extend_from_slice(b"ALT_BYTES");

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdHdr1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/></Relationships>"#
    );
    let hdr_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHImg" Type="{REL_TYPE_IMAGE}" Target="media/hdr.png"/></Relationships>"#
    );
    let drawing_xml = |id: u32, rid: &str| {
        format!(
            r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Pic{id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Pic{id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
        )
    };
    let r_ns = XmlNamespace::Rels.as_str();
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body><w:p><w:r>{}</w:r><w:r>{}</w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr1"/></w:sectPr></w:body></w:document>"#,
        drawing_xml(1, "rIdImg1"),
        drawing_xml(2, "rIdImg1"),
    );
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:p><w:r>{}</w:r></w:p></w:hdr>"#,
        drawing_xml(3, "rIdHImg"),
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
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
        ("word/media/image1.png".to_owned(), PNG_BYTES),
        ("word/media/hdr.png".to_owned(), PNG_BYTES),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut store = TreeDocumentStore::new(pkg);

    let body_drawings = collect_drawings(&store.package().main_part().root);
    assert_eq!(body_drawings.len(), 2);
    let d1 = body_drawings[0];
    let d2 = body_drawings[1];

    let hdr_part_id = PartId::new("word/header1.xml").unwrap();
    let hdr_part = store.package().part(&hdr_part_id).unwrap();
    let d_hdr = collect_drawings(&hdr_part.root)[0];

    let shared_media = PartId::new("word/media/image1.png").unwrap();
    let hdr_media = PartId::new("word/media/hdr.png").unwrap();

    // 1. Partial shared-media update (only d1) MUST NOT overwrite shared_media in place.
    store
        .transact([TreeDocOp::CompressDrawingImages {
            targets: vec![CompressedImageTarget {
                part_id: None,
                drawing_id: d1,
                content_type: "image/png".to_owned(),
                bytes: alt_png.clone(),
                reset_crop: false,
            }],
        }])
        .expect("partial shared-media compress allocates separate media");
    assert_eq!(store.package().raw_part(&shared_media), Some(PNG_BYTES));
    let d1_blip = find_descendant_kind(
        find_element_in_part(store.package().main_part(), d1).unwrap(),
        NodeKind::PictureBlip,
    )
    .unwrap();
    let d2_blip = find_descendant_kind(
        find_element_in_part(store.package().main_part(), d2).unwrap(),
        NodeKind::PictureBlip,
    )
    .unwrap();
    assert_ne!(
        d1_blip.attr(&crate::namespaces::XmlNamespace::Rels, "embed"),
        d2_blip.attr(&crate::namespaces::XmlNamespace::Rels, "embed")
    );
    validate_package_invariants(store.package()).expect("valid after partial shared compress");
    assert!(store.undo().is_some());
    assert_eq!(store.package().raw_part(&shared_media), Some(PNG_BYTES));

    // 2. Collective same-MIME update (both d1 & d2 + header1.xml) updates shared_media and hdr_media in place!
    let part_count_before = store.package().raw_parts().len();
    store
        .transact([TreeDocOp::CompressDrawingImages {
            targets: vec![
                CompressedImageTarget {
                    part_id: None,
                    drawing_id: d1,
                    content_type: "image/png".to_owned(),
                    bytes: alt_png.clone(),
                    reset_crop: false,
                },
                CompressedImageTarget {
                    part_id: None,
                    drawing_id: d2,
                    content_type: "image/png".to_owned(),
                    bytes: alt_png.clone(),
                    reset_crop: false,
                },
                CompressedImageTarget {
                    part_id: Some(hdr_part_id.clone()),
                    drawing_id: d_hdr,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_BYTES.to_vec(),
                    reset_crop: false,
                },
            ],
        }])
        .expect("in-place shared + cross-part header compress");
    assert_eq!(
        store.package().raw_part(&shared_media),
        Some(alt_png.as_slice())
    );
    assert_eq!(store.package().raw_parts().len(), part_count_before);
    // Header converted PNG -> JPEG, so old hdr.png GC'd and header1.xml rewritten.
    assert!(store.package().raw_part(&hdr_media).is_none());
    validate_package_invariants(store.package()).expect("valid after in-place + header compress");
    assert_d9_parity(store.package());

    assert!(store.undo().is_some());
    assert_eq!(store.package().raw_part(&shared_media), Some(PNG_BYTES));
    assert_eq!(store.package().raw_part(&hdr_media), Some(PNG_BYTES));
    validate_package_invariants(store.package()).expect("valid after undo");
}

#[test]
fn insert_and_compress_drawing_accept_image_jxl() {
    use crate::ops::drawing::CompressedImageTarget;
    use crate::package_edit::validate_package_invariants;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
    let para_id = store.index().paragraphs()[0];
    let jxl_bytes = vec![0xFF, 0x0A, 0x10, 0x20, 0x30];

    let summary = store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: para_id,
            offset: 0,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/jxl".to_owned(),
            bytes: jxl_bytes.clone(),
            name: "JxlPic".to_owned(),
            alt_text: None,
            anchor: None,
        }])
        .expect("insert jxl drawing");
    let drawing_id = *summary.created_nodes.last().unwrap();
    let jxl_part = store
        .package()
        .raw_parts()
        .keys()
        .find(|id| id.as_str().ends_with(".jxl"))
        .cloned()
        .expect("jxl media part created");
    assert_eq!(
        store.package().content_types().resolve(jxl_part.as_str()),
        Some("image/jxl")
    );
    assert_eq!(
        store.package().raw_part(&jxl_part),
        Some(jxl_bytes.as_slice())
    );

    let mut png_store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
    let png_para_id = png_store.index().paragraphs()[0];
    let png_sum = png_store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: png_para_id,
            offset: 0,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: PNG_BYTES.to_vec(),
            name: "PngPic".to_owned(),
            alt_text: None,
            anchor: None,
        }])
        .expect("insert png");
    let png_drawing = *png_sum.created_nodes.last().unwrap();
    let compressed_jxl = vec![
        0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A, 0x01,
    ];
    png_store
        .transact([TreeDocOp::CompressDrawingImages {
            targets: vec![CompressedImageTarget {
                part_id: None,
                drawing_id: png_drawing,
                content_type: "image/jxl".to_owned(),
                bytes: compressed_jxl.clone(),
                reset_crop: false,
            }],
        }])
        .expect("compress png to jxl");
    let out_jxl = png_store
        .package()
        .raw_parts()
        .keys()
        .find(|id| id.as_str().ends_with(".jxl"))
        .cloned()
        .expect("compressed jxl media part");
    assert_eq!(
        png_store
            .package()
            .content_types()
            .resolve(out_jxl.as_str()),
        Some("image/jxl")
    );
    assert_eq!(
        png_store.package().raw_part(&out_jxl),
        Some(compressed_jxl.as_slice())
    );
    assert_ne!(drawing_id, rocx_contracts::NodeId(0));
    validate_package_invariants(png_store.package()).expect("valid jxl package");
}

#[test]
fn shape_insert_style_and_linked_textbox_chain_round_trip_and_reject_cycles() {
    use super::super::read_shape_summary;
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Anchor</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = pkg_from_doc_xml(&doc);
    let main_part = pkg.main_part_id().clone();
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];

    test_verify_shape_insert_and_update(&mut store, &main_part, p0);

    let box1 = test_insert_textbox(&mut store, p0, "Box1", "Para 1");
    let box2 = test_insert_textbox(&mut store, p0, "Box2", "Para 2");
    let box3 = test_insert_textbox(&mut store, p0, "Box3", "Para 3");

    store
        .transact([TreeDocOp::LinkTextBoxes {
            source_drawing_id: box1,
            target_drawing_id: box2,
        }])
        .expect("link box1 -> box2");
    let s1 = read_shape_summary(store.package(), &main_part, box1).unwrap();
    let s2 = read_shape_summary(store.package(), &main_part, box2).unwrap();
    assert!(s1.linked_txbx_id.is_some());
    assert_eq!(s1.linked_txbx_seq, Some(0));
    assert_eq!(s1.body_text, "Para 1\nPara 2");
    assert_eq!(s2.linked_txbx_id, s1.linked_txbx_id);
    assert_eq!(s2.linked_txbx_seq, Some(1));
    validate_package_invariants(store.package()).expect("valid after link");

    test_assert_cycle_and_bound_rejections(&mut store, p0, box1, box2, box3);

    let snap_linked = store.snapshot();
    store
        .transact([TreeDocOp::UnlinkTextBox { drawing_id: box2 }])
        .expect("unlink box2");
    let s2_unlinked = read_shape_summary(store.package(), &main_part, box2).unwrap();
    assert_eq!(s2_unlinked.linked_txbx_id, None);
    assert_eq!(s2_unlinked.linked_txbx_seq, None);
    validate_package_invariants(store.package()).expect("valid after unlink");

    assert!(store.undo().is_some());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(snap_linked.main_part())
    );
    assert!(store.redo().is_some());
    assert_d9_parity(store.package());
}

#[test]
fn shape_unlink_head_middle_follower_sdt_lock_and_style_routing() {
    verify_3box_middle_and_head_unlink_and_routing();
    verify_locked_sibling_unlink_rejection();
}

#[test]
fn read_shape_summary_on_linked_follower_resolves_chain_head_body_text() {
    use super::super::read_shape_summary;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = pkg_from_doc_xml(&doc);
    let main_part = pkg.main_part_id().clone();
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];

    let head = test_insert_textbox(&mut store, p0, "Head", "Alpha Head Line");
    let follower = test_insert_textbox(&mut store, p0, "Follower", "Beta Follower Line");
    store
        .transact([TreeDocOp::LinkTextBoxes {
            source_drawing_id: head,
            target_drawing_id: follower,
        }])
        .expect("link head -> follower");

    let sum_f = read_shape_summary(store.package(), &main_part, follower).expect("follower");
    assert_eq!(sum_f.linked_txbx_seq, Some(1));
    assert_eq!(sum_f.body_text, "Alpha Head Line\nBeta Follower Line");
}

#[test]
fn smartart_ooxml_parts_round_trip_gc_and_reject_cycles() {
    use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};

    use crate::smartart::{
        MAX_SMARTART_DEPTH, MAX_SMARTART_LABEL_CHARS, MAX_SMARTART_NODES, SmartArtNode,
        SmartArtNodeRole, SmartArtSpec, find_diagram_drawing_part, read_smartart_spec,
    };

    assert_eq!(MAX_SMARTART_NODES, 64);
    assert_eq!(MAX_SMARTART_DEPTH, 6);
    assert_eq!(MAX_SMARTART_LABEL_CHARS, 256);

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>SmartArt host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let main_id = store.package().main_part_id().clone();

    let spec = SmartArtSpec {
        layout: SmartArtLayoutKind::Hierarchy,
        palette: SmartArtColorPalette::Colorful,
        width_emu: 4_572_000,
        height_emu: 2_743_200,
        nodes: vec![SmartArtNode {
            id: "n1".to_owned(),
            label: "CEO".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: vec![
                SmartArtNode {
                    id: "n2".to_owned(),
                    label: "Engineering".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "n3".to_owned(),
                    label: "Design".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        }],
    };

    let chg = store
        .transact([TreeDocOp::InsertSmartArt {
            paragraph_id: p0,
            offset: 0,
            spec: spec.clone(),
            anchor: None,
        }])
        .expect("InsertSmartArt");
    let drawing_id = chg.created_nodes[0];

    verify_smartart_parts_present(store.package(), &main_id);
    let initial_drawing_xml = crate::serialize_ooxml_part(
        find_diagram_drawing_part(store.package(), &main_id, drawing_id)
            .expect("generated drawing1.xml"),
    )
    .expect("serialize drawing1.xml");
    let initial_drawing_str = String::from_utf8(initial_drawing_xml).expect("utf8");
    assert!(initial_drawing_str.contains("CEO"));
    assert!(initial_drawing_str.contains("Engineering"));
    store
        .package()
        .validate_invariants()
        .expect("package invariants");
    assert_d9_parity(store.package());
    assert_eq!(
        read_smartart_spec(store.package(), &main_id, drawing_id),
        Some(spec)
    );

    let updated_spec = SmartArtSpec {
        layout: SmartArtLayoutKind::BasicCycle,
        palette: SmartArtColorPalette::HighContrast,
        width_emu: 3_657_600,
        height_emu: 3_657_600,
        nodes: vec![
            SmartArtNode {
                id: "c1".to_owned(),
                label: "Plan".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            },
            SmartArtNode {
                id: "c2".to_owned(),
                label: "Build".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            },
            SmartArtNode {
                id: "c3".to_owned(),
                label: "Verify".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            },
        ],
    };
    store
        .transact([TreeDocOp::UpdateSmartArt {
            drawing_id,
            spec: updated_spec.clone(),
        }])
        .expect("UpdateSmartArt");
    assert_eq!(
        read_smartart_spec(store.package(), &main_id, drawing_id),
        Some(updated_spec.clone())
    );
    let updated_drawing_xml = crate::serialize_ooxml_part(
        find_diagram_drawing_part(store.package(), &main_id, drawing_id)
            .expect("updated drawing1.xml"),
    )
    .expect("serialize updated drawing1.xml");
    let updated_drawing_str = String::from_utf8(updated_drawing_xml).expect("utf8");
    assert!(updated_drawing_str.contains("Plan"));
    assert!(!updated_drawing_str.contains("CEO"));
    assert_d9_parity(store.package());

    let data_id = PartId::new("word/diagrams/data1.xml").unwrap();
    store
        .transact([TreeDocOp::DeleteDrawing { drawing_id }])
        .expect("DeleteDrawing");
    for path in [
        "word/diagrams/data1.xml",
        "word/diagrams/layout1.xml",
        "word/diagrams/colors1.xml",
        "word/diagrams/quickStyle1.xml",
        "word/diagrams/drawing1.xml",
    ] {
        assert!(store.package().part(&PartId::new(path).unwrap()).is_none());
    }
    store
        .package()
        .validate_invariants()
        .expect("post-gc invariants");

    store.undo().expect("undo DeleteDrawing");
    assert!(store.package().part(&data_id).is_some());
    assert_eq!(
        read_smartart_spec(store.package(), &main_id, drawing_id),
        Some(updated_spec)
    );
    store.redo().expect("redo DeleteDrawing");
    assert!(store.package().part(&data_id).is_none());

    verify_smartart_cycle_rejection();
}

#[test]
fn smartart_org_chart_assistants_update_and_undo_redo_restore_drawing_xml() {
    use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};

    use crate::smartart::{
        SmartArtNode, SmartArtNodeRole, SmartArtSpec, find_diagram_drawing_part, read_smartart_spec,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>OrgChart host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let main_id = store.package().main_part_id().clone();

    let org_spec = SmartArtSpec {
        layout: SmartArtLayoutKind::OrgChart,
        palette: SmartArtColorPalette::Accent2,
        width_emu: 4_572_000,
        height_emu: 2_743_200,
        nodes: vec![SmartArtNode {
            id: "ceo".to_owned(),
            label: "CEO".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: vec![
                SmartArtNode {
                    id: "ea".to_owned(),
                    label: "Chief of Staff".to_owned(),
                    role: SmartArtNodeRole::Assistant,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "vp".to_owned(),
                    label: "VP Product".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        }],
    };

    let chg = store
        .transact([TreeDocOp::InsertSmartArt {
            paragraph_id: p0,
            offset: 0,
            spec: org_spec.clone(),
            anchor: None,
        }])
        .expect("insert orgChart");
    let did = chg.created_nodes[0];
    assert_eq!(
        read_smartart_spec(store.package(), &main_id, did),
        Some(org_spec.clone())
    );

    let initial_drawing = String::from_utf8(
        crate::serialize_ooxml_part(
            find_diagram_drawing_part(store.package(), &main_id, did).expect("drawing1"),
        )
        .expect("serialize"),
    )
    .expect("utf8");
    assert!(initial_drawing.contains("Chief of Staff"));
    assert!(initial_drawing.contains("VP Product"));

    let timeline_spec = SmartArtSpec {
        layout: SmartArtLayoutKind::VerticalTimeline,
        palette: SmartArtColorPalette::Colorful,
        width_emu: 4_572_000,
        height_emu: 2_743_200,
        nodes: vec![
            SmartArtNode {
                id: "m1".to_owned(),
                label: "Q1 Launch".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            },
            SmartArtNode {
                id: "m2".to_owned(),
                label: "Q2 Scale".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            },
        ],
    };
    let upd = store
        .transact([TreeDocOp::UpdateSmartArt {
            drawing_id: did,
            spec: timeline_spec.clone(),
        }])
        .expect("update smartart");
    assert!(
        upd.touched_parts
            .iter()
            .any(|p| p.as_str() == "word/diagrams/drawing1.xml")
    );
    let updated_drawing = String::from_utf8(
        crate::serialize_ooxml_part(
            find_diagram_drawing_part(store.package(), &main_id, did).expect("drawing1"),
        )
        .expect("serialize"),
    )
    .expect("utf8");
    assert!(updated_drawing.contains("Q1 Launch"));
    assert!(!updated_drawing.contains("Chief of Staff"));

    store.undo().expect("undo UpdateSmartArt");
    assert_eq!(
        read_smartart_spec(store.package(), &main_id, did),
        Some(org_spec)
    );
    let undone_drawing = String::from_utf8(
        crate::serialize_ooxml_part(
            find_diagram_drawing_part(store.package(), &main_id, did).expect("drawing1"),
        )
        .expect("serialize"),
    )
    .expect("utf8");
    assert!(undone_drawing.contains("Chief of Staff"));
    assert!(!undone_drawing.contains("Q1 Launch"));

    store.redo().expect("redo UpdateSmartArt");
    assert_eq!(
        read_smartart_spec(store.package(), &main_id, did),
        Some(timeline_spec)
    );
}

#[test]
fn barcode_qr_code128_ean13_code39_emit_valid_vectors_and_reject_bad_payloads() {
    verify_qr_v1_hello();
    verify_1d_barcode_validation_and_vectors();
    verify_barcode_store_ops_round_trip();
}
