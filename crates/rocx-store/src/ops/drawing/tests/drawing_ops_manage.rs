use super::*;

#[test]
fn drawing_ops_manage_media_extent_crop_wrap_transform_and_sanitize_hlinks() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Image host</w:t></w:r></w:p>
                <w:p><w:r><w:t>Svg host</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let p1 = store.index().paragraphs()[1];

    let ins_c = store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: p0,
            offset: 5,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: PNG_BYTES.to_vec(),
            name: "Pic 1".to_owned(),
            alt_text: Some("Logo".to_owned()),
            anchor: None,
        }])
        .expect("insert PNG drawing");
    let drawing_id = ins_c.created_nodes[0];

    let media1 = PartId::new("word/media/image1.png").unwrap();
    assert_eq!(store.package().raw_part(&media1), Some(PNG_BYTES));
    assert_eq!(
        store
            .package()
            .content_types()
            .resolve("word/media/image1.png"),
        Some("image/png")
    );
    let main_id = store.package().main_part_id().clone();
    assert_eq!(
        store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .filter(|r| r.rel_type == REL_TYPE_IMAGE)
            .count(),
        1
    );
    let d_elem = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(find_descendant_kind(d_elem, NodeKind::InlineDrawing).is_some());
    assert!(find_descendant_kind(d_elem, NodeKind::Picture).is_some());

    store
        .transact([
            TreeDocOp::ResizeDrawing {
                drawing_id,
                width_emu: 1_828_800,
                height_emu: 914_400,
            },
            TreeDocOp::CropDrawing {
                drawing_id,
                crop: DrawingCrop {
                    left: 10_000,
                    top: 5_000,
                    right: 10_000,
                    bottom: 5_000,
                },
            },
            TreeDocOp::PositionDrawing {
                drawing_id,
                position: DrawingPositionSpec {
                    relative_from_h: HorizontalRelativeFrom::Margin,
                    horizontal: HorizontalPlacement::Align(HorizontalAlign::Center),
                    relative_from_v: VerticalRelativeFrom::Paragraph,
                    vertical: VerticalPlacement::OffsetEmu(360_000),
                },
            },
            TreeDocOp::SetDrawingWrap {
                drawing_id,
                wrap: DrawingWrap::Tight {
                    wrap_text: DrawingWrapText::BothSides,
                    polygon: Some(vec![(0, 0), (21_600, 0), (21_600, 21_600), (0, 21_600)]),
                },
            },
            TreeDocOp::TransformDrawing {
                drawing_id,
                rotation_60k: Some(5_400_000),
                flip_h: Some(true),
                flip_v: Some(false),
            },
        ])
        .expect("apply geometric drawing ops");
    let after_geom = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(find_descendant_kind(after_geom, NodeKind::AnchoredDrawing).is_some());
    assert!(find_descendant_kind(after_geom, NodeKind::DrawingWrapTight).is_some());
    assert!(find_descendant_kind(after_geom, NodeKind::PictureSrcRect).is_some());

    verify_drawing_rejections(&mut store, drawing_id, p1);

    store
        .transact([TreeDocOp::SetDrawingMetadata {
            drawing_id,
            name: Some("Hero".to_owned()),
            alt_text: Some(Some("Updated alt".to_owned())),
            title: Some(Some("Hero Title".to_owned())),
            hyperlink: Some(Some("https://example.com/hero".to_owned())),
            decorative: None,
        }])
        .expect("SetDrawingMetadata with safe https link");
    assert!(
            store
                .package()
                .relationships()
                .for_owner(Some(&main_id))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK
                    && r.raw_target == "https://example.com/hero")
        );
    assert_d9_parity(store.package());

    store
        .transact([TreeDocOp::ReplaceDrawingResource {
            drawing_id,
            content_type: "image/jpeg".to_owned(),
            bytes: JPEG_BYTES.to_vec(),
        }])
        .expect("ReplaceDrawingResource");
    let media2 = PartId::new("word/media/image2.jpeg").unwrap();
    assert!(store.package().raw_part(&media1).is_none());
    assert_eq!(store.package().raw_part(&media2), Some(JPEG_BYTES));

    let svg_c = store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: p1,
            offset: 0,
            width_emu: 500_000,
            height_emu: 500_000,
            content_type: "image/svg+xml".to_owned(),
            bytes: SVG_BYTES.to_vec(),
            name: "VectorLogo".to_owned(),
            alt_text: None,
            anchor: Some(DrawingAnchorSpec {
                position: DrawingPositionSpec {
                    relative_from_h: HorizontalRelativeFrom::Column,
                    horizontal: HorizontalPlacement::OffsetEmu(0),
                    relative_from_v: VerticalRelativeFrom::Paragraph,
                    vertical: VerticalPlacement::OffsetEmu(0),
                },
                wrap: DrawingWrap::Square {
                    wrap_text: DrawingWrapText::BothSides,
                },
                behind_doc: false,
                allow_overlap: true,
            }),
        }])
        .expect("insert SVG drawing");
    let svg_drawing_id = svg_c.created_nodes[0];
    let svg_part = PartId::new("word/media/image3.svg").unwrap();
    assert_eq!(store.package().raw_part(&svg_part), Some(SVG_BYTES));
    assert!(store.package().part(&svg_part).is_none());
    assert_d9_parity(store.package());

    store
        .transact([TreeDocOp::DeleteDrawing { drawing_id }])
        .expect("DeleteDrawing");
    assert!(find_element_in_part(store.package().main_part(), drawing_id).is_none());
    assert!(find_element_in_part(store.package().main_part(), svg_drawing_id).is_some());
    assert!(store.package().raw_part(&media2).is_none());
    assert!(
        !store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
    );
    assert_d9_parity(store.package());
}

#[test]
fn drawing_media_rels_sync_across_package_store_undo_redo_and_headers() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{OPC_RELS_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3"/></w:sectPr></w:body></w:document>"#
    );
    let hdr = format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr</w:t></w:r></w:p></w:hdr>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip fixture");
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut pstore = TreePackageStore::new(pkg);

    let hdr_part_id = PartId::new("word/header1.xml").unwrap();
    let hdr_p0 = pstore.package().part(&hdr_part_id).unwrap().root.children[0]
        .as_element()
        .unwrap()
        .id;

    let hdr_scope = StoryScope::HeaderFooter {
        rel_id: "rId3".to_owned(),
    };
    let c1 = pstore
        .transact_story(
            hdr_scope.clone(),
            [TreeDocOp::InsertDrawing {
                paragraph_id: hdr_p0,
                offset: 0,
                width_emu: 500_000,
                height_emu: 500_000,
                content_type: "image/png".to_owned(),
                bytes: PNG_BYTES.to_vec(),
                name: "HdrLogo".to_owned(),
                alt_text: None,
                anchor: None,
            }],
            TransactionOptions::default(),
        )
        .expect("insert drawing in header");
    let d_id = c1.created_nodes[0];
    let media1 = PartId::new("word/media/image1.png").unwrap();
    assert_eq!(pstore.package().raw_part(&media1), Some(PNG_BYTES));
    assert_eq!(
        pstore
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .len(),
        1
    );

    pstore
        .transact_story(
            hdr_scope.clone(),
            [TreeDocOp::SetDrawingMetadata {
                drawing_id: d_id,
                name: None,
                alt_text: None,
                title: None,
                hyperlink: Some(Some("https://hdr.example".to_owned())),
                decorative: None,
            }],
            TransactionOptions::default(),
        )
        .expect("add drawing hyperlink");
    assert_eq!(
        pstore
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .len(),
        2
    );

    pstore
        .transact_story(
            hdr_scope,
            [TreeDocOp::DeleteDrawing { drawing_id: d_id }],
            TransactionOptions::default(),
        )
        .expect("delete drawing in header");
    assert!(pstore.package().raw_part(&media1).is_none());
    assert!(
        pstore
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .is_empty()
    );

    // Undo Delete -> restores media + 2 rels.
    assert!(pstore.undo().is_some());
    assert_eq!(pstore.package().raw_part(&media1), Some(PNG_BYTES));
    assert_eq!(
        pstore
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .len(),
        2
    );

    // Undo Metadata -> restores 1 rel.
    assert!(pstore.undo().is_some());
    assert_eq!(
        pstore
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .len(),
        1
    );

    // Undo Insert -> removes media & header drawing.
    assert!(pstore.undo().is_some());
    assert!(pstore.package().raw_part(&media1).is_none());
    assert!(
        pstore
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .is_empty()
    );

    // Redo all three back to clean deletion state.
    assert!(pstore.redo().is_some());
    assert_eq!(pstore.package().raw_part(&media1), Some(PNG_BYTES));
    assert!(pstore.redo().is_some());
    assert_eq!(
        pstore
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .len(),
        2
    );
    assert!(pstore.redo().is_some());
    assert!(pstore.package().raw_part(&media1).is_none());
    assert_d9_parity(pstore.package());
}

#[test]
fn drawing_opacity_and_behind_doc_ops_round_trip_and_validate() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Opacity host</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];

    let ins = store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: p0,
            offset: 0,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: PNG_BYTES.to_vec(),
            name: "Pic 1".to_owned(),
            alt_text: None,
            anchor: None,
        }])
        .expect("insert drawing");
    let drawing_id = ins.created_nodes[0];

    // Out-of-range opacity values must be rejected.
    assert!(matches!(
        store.transact([TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000: -1,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000: 100_001,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // BehindDoc on inline drawing must be rejected cleanly.
    assert!(matches!(
        store.transact([TreeDocOp::SetDrawingBehindDoc {
            drawing_id,
            behind_doc: true,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // Set 45% opacity -> creates <a:alphaModFix amt="45000"/>.
    store
        .transact([TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000: 45_000,
        }])
        .expect("set opacity 45%");
    let d_elem = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let blip = find_descendant_kind(d_elem, NodeKind::PictureBlip).unwrap();
    let alpha = blip
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "alphaModFix")
        .expect("alphaModFix child present");
    assert_eq!(
        alpha.attr(&crate::namespaces::XmlNamespace::None, "amt"),
        Some("45000")
    );
    assert_d9_parity(store.package());

    // Reset to 100% -> omits <a:alphaModFix>.
    store
        .transact([TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000: 100_000,
        }])
        .expect("reset opacity 100%");
    let d_reset = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let blip_reset = find_descendant_kind(d_reset, NodeKind::PictureBlip).unwrap();
    assert!(
        blip_reset
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .all(|e| e.local_name.as_ref() != "alphaModFix")
    );

    // Promote to floating wrapNone and toggle behindDoc with undo/redo.
    store
        .transact([TreeDocOp::SetDrawingWrap {
            drawing_id,
            wrap: DrawingWrap::None,
        }])
        .expect("wrap none");
    store
        .transact([TreeDocOp::SetDrawingBehindDoc {
            drawing_id,
            behind_doc: true,
        }])
        .expect("set behindDoc=1");
    let d_behind = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let anchor_behind = find_descendant_kind(d_behind, NodeKind::AnchoredDrawing).unwrap();
    assert_eq!(
        anchor_behind.attr(&crate::namespaces::XmlNamespace::None, "behindDoc"),
        Some("1")
    );
    assert_d9_parity(store.package());

    assert!(store.undo().is_some());
    let d_front = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let anchor_front = find_descendant_kind(d_front, NodeKind::AnchoredDrawing).unwrap();
    assert_eq!(
        anchor_front.attr(&crate::namespaces::XmlNamespace::None, "behindDoc"),
        Some("0")
    );
    assert!(store.redo().is_some());
    let d_redo = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let anchor_redo = find_descendant_kind(d_redo, NodeKind::AnchoredDrawing).unwrap();
    assert_eq!(
        anchor_redo.attr(&crate::namespaces::XmlNamespace::None, "behindDoc"),
        Some("1")
    );
}

#[test]
fn drawing_effects_and_compression_persist_undo_and_validate() {
    use rocx_contracts::{ImageColorMode, ImageEffectsSpec};

    use crate::namespaces::{ROCX_IMAGE_ADJUST_EXT_URI, XmlNamespace};
    use crate::ops::drawing::{CompressedImageTarget, read_drawing_effects};
    use crate::package_edit::validate_package_invariants;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
    let pid = store.index().paragraphs()[0];
    let insert_ch = store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: pid,
            offset: 3,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: PNG_BYTES.to_vec(),
            name: "Pic1".to_owned(),
            alt_text: None,
            anchor: None,
        }])
        .expect("insert drawing");
    let drawing_id = *insert_ch.created_nodes.last().unwrap();

    // Apply full effects covering <a:lum>, <a:biLevel>, <a:hsl>, and <a:extLst> gamma/RGB.
    let fx = ImageEffectsSpec {
        color_mode: ImageColorMode::BlackWhite,
        brightness: 25,
        contrast: -15,
        saturation: 40,
        gamma: 1.8,
        red_offset: 12,
        green_offset: -8,
        blue_offset: 5,
        bilevel_threshold: 160,
        ..ImageEffectsSpec::default()
    };
    store
        .transact([TreeDocOp::SetDrawingEffects {
            drawing_id,
            effects: fx,
        }])
        .expect("set drawing effects");
    let d_elem = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let blip = find_descendant_kind(d_elem, NodeKind::PictureBlip).unwrap();
    assert!(
        blip.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.local_name.as_ref() == "lum")
    );
    assert!(
        blip.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.local_name.as_ref() == "biLevel")
    );
    assert!(
        blip.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.local_name.as_ref() == "hsl")
    );
    assert!(
        blip.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| {
                e.local_name.as_ref() == "extLst"
                    && e.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .any(|ext| {
                            ext.local_name.as_ref() == "ext"
                                && ext.attr(&XmlNamespace::None, "uri")
                                    == Some(ROCX_IMAGE_ADJUST_EXT_URI)
                        })
            })
    );
    assert_eq!(read_drawing_effects(d_elem), fx);
    assert_d9_parity(store.package());
    validate_package_invariants(store.package()).expect("valid package with effects");

    // Grayscale writes <a:grayscl/> and omits <a:biLevel>.
    let gray = ImageEffectsSpec {
        color_mode: ImageColorMode::Grayscale,
        bilevel_threshold: 210,
        ..ImageEffectsSpec::default()
    };
    store
        .transact([TreeDocOp::SetDrawingEffects {
            drawing_id,
            effects: gray,
        }])
        .expect("set grayscale");
    let d_gray = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let blip_gray = find_descendant_kind(d_gray, NodeKind::PictureBlip).unwrap();
    assert!(
        blip_gray
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.local_name.as_ref() == "grayscl")
    );
    assert!(
        blip_gray
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .all(|e| e.local_name.as_ref() != "biLevel")
    );
    assert_eq!(
        read_drawing_effects(d_gray).color_mode,
        ImageColorMode::Grayscale
    );

    // Identity clears all filter elements cleanly.
    store
        .transact([TreeDocOp::SetDrawingEffects {
            drawing_id,
            effects: ImageEffectsSpec::default(),
        }])
        .expect("reset effects");
    let d_id = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    let blip_id = find_descendant_kind(d_id, NodeKind::PictureBlip).unwrap();
    assert!(blip_id.children.is_empty());
    assert!(read_drawing_effects(d_id).is_identity());

    // Crop then CompressDrawingImages converting PNG -> JPEG and clearing baked <a:srcRect>.
    store
        .transact([TreeDocOp::CropDrawing {
            drawing_id,
            crop: DrawingCrop {
                left: 10_000,
                top: 10_000,
                right: 10_000,
                bottom: 10_000,
            },
        }])
        .expect("crop");
    let png_part = PartId::new("word/media/image1.png").unwrap();
    assert!(store.package().raw_part(&png_part).is_some());

    store
        .transact([TreeDocOp::CompressDrawingImages {
            targets: vec![CompressedImageTarget {
                part_id: None,
                drawing_id,
                content_type: "image/jpeg".to_owned(),
                bytes: JPEG_BYTES.to_vec(),
                reset_crop: true,
            }],
        }])
        .expect("compress PNG -> JPEG");
    validate_package_invariants(store.package()).expect("valid package after compress");
    assert!(store.package().raw_part(&png_part).is_none());
    let d_comp = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(find_descendant_kind(d_comp, NodeKind::PictureSrcRect).is_none());
    assert_d9_parity(store.package());

    // Atomic undo restores original PNG and <a:srcRect>; redo reapplies JPEG.
    assert!(store.undo().is_some());
    validate_package_invariants(store.package()).expect("valid package after undo");
    assert_eq!(store.package().raw_part(&png_part), Some(PNG_BYTES));
    let d_undone = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(find_descendant_kind(d_undone, NodeKind::PictureSrcRect).is_some());

    assert!(store.redo().is_some());
    validate_package_invariants(store.package()).expect("valid package after redo");
    assert!(store.package().raw_part(&png_part).is_none());
}
