use rocx_contracts::{PartId, ResourceLimits};

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::drawing::{
    DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap, DrawingWrapText,
    HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom, VerticalPlacement,
    VerticalRelativeFrom,
};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::store::{StoryScope, TransactionOptions, TreeDocumentStore, TreePackageStore};
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01";
const JPEG_BYTES: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
const SVG_BYTES: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;

fn pkg_from_doc_xml(doc_xml: &str) -> OoxmlPackage {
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
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    .expect("zip fixture");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open fixture")
        .0
}

fn assert_d9_parity(pkg: &OoxmlPackage) {
    let saved = pkg.to_bytes().expect("serialize");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    for (part_id, part) in pkg.parts() {
        let reopened_part = reopened.part(part_id).expect("part survives reopen");
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part)
        );
    }
    for (raw_id, raw_bytes) in pkg.raw_parts() {
        assert_eq!(
            reopened.raw_part(raw_id),
            Some(raw_bytes.as_slice()),
            "raw part `{}` mismatch across save/reopen",
            raw_id.as_str()
        );
    }
    let d1 = semantic_digest(pkg);
    let d2 = semantic_digest(&reopened);
    assert!(diff_semantic_digests(&d1, &d2).is_empty());
}

fn find_descendant_kind(elem: &OoxmlElement, kind: NodeKind) -> Option<&OoxmlElement> {
    if elem.kind == kind {
        return Some(elem);
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(|c| find_descendant_kind(c, kind))
}

fn verify_drawing_rejections(
    store: &mut TreeDocumentStore,
    drawing_id: rocx_contracts::NodeId,
    para_id: rocx_contracts::NodeId,
) {
    assert!(matches!(
        store.transact([TreeDocOp::SetDrawingMetadata {
            drawing_id,
            name: None,
            alt_text: None,
            title: None,
            hyperlink: Some(Some("javascript:alert(1)".to_owned())),
            decorative: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::CropDrawing {
            drawing_id,
            crop: DrawingCrop {
                left: 60_000,
                top: 0,
                right: 40_000,
                bottom: 0,
            },
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::SetDrawingWrap {
            drawing_id,
            wrap: DrawingWrap::Tight {
                wrap_text: DrawingWrapText::BothSides,
                polygon: Some(vec![(0, 0), (100, 100)]),
            },
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertDrawing {
            paragraph_id: para_id,
            offset: 0,
            width_emu: 0,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: PNG_BYTES.to_vec(),
            name: "ZeroW".to_owned(),
            alt_text: None,
            anchor: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertDrawing {
            paragraph_id: para_id,
            offset: 0,
            width_emu: 100,
            height_emu: 100,
            content_type: "application/x-msdownload".to_owned(),
            bytes: vec![1, 2, 3],
            name: "BadMime".to_owned(),
            alt_text: None,
            anchor: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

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

fn test_insert_textbox(
    store: &mut TreeDocumentStore,
    p0: rocx_contracts::NodeId,
    name: &str,
    text: &str,
) -> rocx_contracts::NodeId {
    use super::{ShapeInsertSpec, ShapeVerticalAnchor};
    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};

    let ch = store
        .transact([TreeDocOp::InsertShape {
            paragraph_id: p0,
            offset: 0,
            spec: ShapeInsertSpec {
                preset: ShapePresetKind::Rect,
                width_emu: 1_828_800,
                height_emu: 457_200,
                name: name.to_owned(),
                alt_text: None,
                fill_hex: Some("FFFFFF".to_owned()),
                stroke_hex: Some("000000".to_owned()),
                stroke_width_emu: 9_525,
                stroke_dash: ShapeStrokeDash::Solid,
                is_textbox: true,
                body_text: Some(text.to_owned()),
                vertical_anchor: ShapeVerticalAnchor::Top,
                text_insets: None,
                head_end: None,
                tail_end: None,
            },
            anchor: None,
        }])
        .expect("insert textbox");
    *ch.created_nodes
        .iter()
        .find(|&&id| {
            find_element_in_part(store.package().main_part(), id)
                .is_some_and(|e| e.kind == NodeKind::Drawing)
        })
        .expect("tbx id")
}

fn test_verify_shape_insert_and_update(
    store: &mut TreeDocumentStore,
    main_part: &PartId,
    p0: rocx_contracts::NodeId,
) {
    use super::{
        ShapeInsertSpec, ShapeTextInsets, ShapeUpdateSpec, ShapeVerticalAnchor, read_shape_summary,
    };
    use crate::package_edit::validate_package_invariants;
    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};

    let ins_shape = store
        .transact([TreeDocOp::InsertShape {
            paragraph_id: p0,
            offset: 0,
            spec: ShapeInsertSpec {
                preset: ShapePresetKind::Star5,
                width_emu: 1_828_800,
                height_emu: 914_400,
                name: "Star1".to_owned(),
                alt_text: Some("A star".to_owned()),
                fill_hex: Some("336699".to_owned()),
                stroke_hex: Some("112233".to_owned()),
                stroke_width_emu: 12_700,
                stroke_dash: ShapeStrokeDash::Solid,
                is_textbox: false,
                body_text: None,
                vertical_anchor: ShapeVerticalAnchor::Top,
                text_insets: None,
                head_end: None,
                tail_end: None,
            },
            anchor: None,
        }])
        .expect("insert shape");
    let shape_id = *ins_shape
        .created_nodes
        .iter()
        .find(|&&id| {
            find_element_in_part(store.package().main_part(), id)
                .is_some_and(|e| e.kind == NodeKind::Drawing)
        })
        .expect("created shape drawing id");
    let sum0 = read_shape_summary(store.package(), main_part, shape_id).expect("summary");
    assert_eq!(sum0.preset, Some(ShapePresetKind::Star5));
    assert_eq!(sum0.fill_hex.as_deref(), Some("336699"));
    assert!(!sum0.is_textbox);
    validate_package_invariants(store.package()).expect("valid after insert shape");

    store
        .transact([TreeDocOp::UpdateShapeStyle {
            drawing_id: shape_id,
            update: ShapeUpdateSpec {
                preset: Some(ShapePresetKind::Heart),
                fill_hex: Some(Some("FF5500".to_owned())),
                stroke_hex: Some(Some("224466".to_owned())),
                stroke_width_emu: Some(25_400),
                stroke_dash: Some(ShapeStrokeDash::DashDot),
                vertical_anchor: Some(ShapeVerticalAnchor::Center),
                text_insets: Some(ShapeTextInsets {
                    left_emu: 36_000,
                    top_emu: 18_000,
                    right_emu: 36_000,
                    bottom_emu: 18_000,
                }),
                body_text: Some("Hello Heart".to_owned()),
            },
        }])
        .expect("update shape style");
    let sum1 = read_shape_summary(store.package(), main_part, shape_id).expect("summary 1");
    assert_eq!(sum1.preset, Some(ShapePresetKind::Heart));
    assert_eq!(sum1.fill_hex.as_deref(), Some("FF5500"));
    assert_eq!(sum1.stroke_hex.as_deref(), Some("224466"));
    assert_eq!(sum1.stroke_width_emu, Some(25_400));
    assert_eq!(sum1.stroke_dash, ShapeStrokeDash::DashDot);
    assert_eq!(sum1.vertical_anchor, ShapeVerticalAnchor::Center);
    assert_eq!(sum1.text_insets.left_emu, 36_000);
    assert!(sum1.is_textbox);
    assert_eq!(sum1.body_text, "Hello Heart");
    validate_package_invariants(store.package()).expect("valid after update shape style");

    for preset in [
        ShapePresetKind::Snip1Rect,
        ShapePresetKind::WedgeRoundRectCallout,
    ] {
        let res = store
            .transact([TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset,
                    width_emu: 914_400,
                    height_emu: 457_200,
                    name: format!("Shape-{}", preset.as_prst_str()),
                    alt_text: None,
                    fill_hex: None,
                    stroke_hex: None,
                    stroke_width_emu: 12_700,
                    stroke_dash: ShapeStrokeDash::Solid,
                    is_textbox: false,
                    body_text: None,
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }])
            .expect("insert snip/callout preset");
        let id = *res
            .created_nodes
            .iter()
            .find(|&&id| {
                find_element_in_part(store.package().main_part(), id)
                    .is_some_and(|e| e.kind == NodeKind::Drawing)
            })
            .expect("created drawing id");
        let summary = read_shape_summary(store.package(), main_part, id).expect("summary");
        assert_eq!(summary.preset, Some(preset));
    }

    // Line shape with both arrow heads emits <a:headEnd> and <a:tailEnd>.
    let arr = store
        .transact([TreeDocOp::InsertShape {
            paragraph_id: p0,
            offset: 0,
            spec: ShapeInsertSpec {
                preset: ShapePresetKind::Line,
                width_emu: 914_400,
                height_emu: 914_400,
                fill_hex: None,
                head_end: Some("triangle".to_owned()),
                tail_end: Some("stealth".to_owned()),
                ..ShapeInsertSpec::default()
            },
            anchor: None,
        }])
        .expect("insert arrow line");
    assert!(!arr.created_nodes.is_empty());
    let doc_xml = String::from_utf8(
        crate::serialize_ooxml_part(store.package().part(main_part).expect("main part"))
            .expect("serialize doc xml"),
    )
    .expect("utf8 xml");
    assert!(doc_xml.contains(r#"<a:headEnd type="triangle"/>"#));
    assert!(doc_xml.contains(r#"<a:tailEnd type="stealth"/>"#));
    assert!(
        store
            .transact([TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Line,
                    head_end: Some("bogus".to_owned()),
                    ..ShapeInsertSpec::default()
                },
                anchor: None,
            }])
            .is_err()
    );
    validate_package_invariants(store.package()).expect("valid after snip/callout presets");
}

fn test_assert_cycle_and_bound_rejections(
    store: &mut TreeDocumentStore,
    p0: rocx_contracts::NodeId,
    box1: rocx_contracts::NodeId,
    box2: rocx_contracts::NodeId,
    box3: rocx_contracts::NodeId,
) {
    for (src, dst) in [(box1, box1), (box2, box1), (box3, box2), (box3, box1)] {
        assert!(
            store
                .transact([TreeDocOp::LinkTextBoxes {
                    source_drawing_id: src,
                    target_drawing_id: dst,
                }])
                .is_err()
        );
    }

    let mut chain_boxes = vec![box1, box2];
    for idx in 3..=32 {
        let b = test_insert_textbox(store, p0, &format!("Box{idx}"), "");
        let prev = *chain_boxes.last().unwrap();
        store
            .transact([TreeDocOp::LinkTextBoxes {
                source_drawing_id: prev,
                target_drawing_id: b,
            }])
            .unwrap_or_else(|e| panic!("link box {idx} failed: {e:?}"));
        chain_boxes.push(b);
    }
    let box33 = test_insert_textbox(store, p0, "Box33", "");
    assert!(
        store
            .transact([TreeDocOp::LinkTextBoxes {
                source_drawing_id: box1,
                target_drawing_id: box33,
            }])
            .is_err(),
        "chain > 32 boxes must be rejected"
    );
}

#[test]
fn shape_insert_style_and_linked_textbox_chain_round_trip_and_reject_cycles() {
    use super::read_shape_summary;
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

fn verify_3box_middle_and_head_unlink_and_routing() {
    use super::{ShapeUpdateSpec, read_shape_summary};
    use crate::package_edit::validate_package_invariants;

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

    let b_a = test_insert_textbox(&mut store, p0, "A", "Alpha");
    let b_b = test_insert_textbox(&mut store, p0, "B", "Bravo");
    let b_c = test_insert_textbox(&mut store, p0, "C", "Charlie");
    let b_d = test_insert_textbox(&mut store, p0, "D", "Delta");

    for (s, t) in [(b_a, b_b), (b_b, b_c), (b_c, b_d)] {
        store
            .transact([TreeDocOp::LinkTextBoxes {
                source_drawing_id: s,
                target_drawing_id: t,
            }])
            .expect("link 4-box chain");
    }
    let cid = read_shape_summary(store.package(), &main_part, b_a)
        .unwrap()
        .linked_txbx_id
        .expect("chain id");

    // Follower UpdateShapeStyle: clear fill_hex=Some(None) + stroke_hex=Some(None) & route body_text to head.
    store
        .transact([TreeDocOp::UpdateShapeStyle {
            drawing_id: b_b,
            update: ShapeUpdateSpec {
                fill_hex: Some(None),
                stroke_hex: Some(None),
                body_text: Some("Routed Via Follower".to_owned()),
                ..ShapeUpdateSpec::default()
            },
        }])
        .expect("follower style + body_text update");
    let sum_a0 = read_shape_summary(store.package(), &main_part, b_a).unwrap();
    let sum_b0 = read_shape_summary(store.package(), &main_part, b_b).unwrap();
    assert_eq!(sum_a0.body_text, "Routed Via Follower");
    assert_eq!(sum_b0.fill_hex, None);
    assert_eq!(sum_b0.stroke_hex, None);

    // Unlink middle follower B from (A -> B -> C -> D): C becomes seq=1, D becomes seq=2.
    store
        .transact([TreeDocOp::UnlinkTextBox { drawing_id: b_b }])
        .expect("unlink middle follower B");
    assert_eq!(
        read_shape_summary(store.package(), &main_part, b_b)
            .unwrap()
            .linked_txbx_id,
        None
    );
    assert_eq!(
        read_shape_summary(store.package(), &main_part, b_c)
            .unwrap()
            .linked_txbx_seq,
        Some(1)
    );
    assert_eq!(
        read_shape_summary(store.package(), &main_part, b_d)
            .unwrap()
            .linked_txbx_seq,
        Some(2)
    );
    validate_package_invariants(store.package()).expect("valid after middle unlink");

    // Unlink head A with 2 followers (C, D): A keeps text as standalone, C becomes new head seq=0, D becomes seq=1.
    store
        .transact([TreeDocOp::UnlinkTextBox { drawing_id: b_a }])
        .expect("unlink head A from 3-box chain");
    let sum_a1 = read_shape_summary(store.package(), &main_part, b_a).unwrap();
    let sum_c1 = read_shape_summary(store.package(), &main_part, b_c).unwrap();
    let sum_d1 = read_shape_summary(store.package(), &main_part, b_d).unwrap();
    assert_eq!(sum_a1.linked_txbx_id, None);
    assert_eq!(sum_a1.body_text, "Routed Via Follower");
    assert_eq!(sum_c1.linked_txbx_id, Some(cid));
    assert_eq!(sum_c1.linked_txbx_seq, Some(0));
    assert_eq!(sum_d1.linked_txbx_id, Some(cid));
    assert_eq!(sum_d1.linked_txbx_seq, Some(1));
    validate_package_invariants(store.package()).expect("valid after head promote");

    // Unlink head C with 1 remaining follower D: both C and D become unlinked standalone boxes.
    store
        .transact([TreeDocOp::UnlinkTextBox { drawing_id: b_c }])
        .expect("unlink head C from 2-box chain");
    assert_eq!(
        read_shape_summary(store.package(), &main_part, b_c)
            .unwrap()
            .linked_txbx_id,
        None
    );
    assert_eq!(
        read_shape_summary(store.package(), &main_part, b_d)
            .unwrap()
            .linked_txbx_id,
        None
    );
    assert_d9_parity(store.package());
}

fn verify_locked_sibling_unlink_rejection() {
    use super::read_shape_summary;
    use crate::namespaces::{DRAWINGML_NS as A_NS, WP_NS, WPS_NS};

    let make_sdt_drawing = |id: u32, txbx_xml: &str| {
        format!(
            r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:drawing><wp:inline>
                    <wp:extent cx="1828800" cy="457200"/><wp:docPr id="{id}" name="Locked{id}"/>
                    <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>{txbx_xml}<wps:bodyPr/></wps:wsp></a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p></w:sdtContent></w:sdt>"#
        )
    };
    let make_open_drawing = |id: u32, txbx_xml: &str| {
        format!(
            r#"<w:p><w:r><w:drawing><wp:inline>
                    <wp:extent cx="1828800" cy="457200"/><wp:docPr id="{id}" name="Open{id}"/>
                    <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>{txbx_xml}<wps:bodyPr/></wps:wsp></a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>"#
        )
    };

    // Chain 10: locked head + unlocked follower. Unlinking unlocked follower must reject!
    // Chain 20: unlocked head + locked follower + unlocked follower. Unlinking head or open follower must reject!
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
                {}
                {}
                {}
                {}
                {}
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#,
        make_sdt_drawing(
            1,
            r#"<wps:txbx id="10"><w:txbxContent><w:p><w:r><w:t>LockedHead</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
        ),
        make_open_drawing(2, r#"<wps:linkedTxbx id="10" seq="1"/>"#),
        make_open_drawing(
            3,
            r#"<wps:txbx id="20"><w:txbxContent><w:p><w:r><w:t>OpenHead</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
        ),
        make_sdt_drawing(4, r#"<wps:linkedTxbx id="20" seq="1"/>"#),
        make_open_drawing(5, r#"<wps:linkedTxbx id="20" seq="2"/>"#),
    );
    let pkg = pkg_from_doc_xml(&doc);
    let main_part = pkg.main_part_id().clone();
    let mut store = TreeDocumentStore::new(pkg);

    let drawings: Vec<rocx_contracts::NodeId> = {
        let mut ids = Vec::new();
        fn collect_ids(e: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
            if e.kind == NodeKind::Drawing {
                out.push(e.id);
            }
            for ch in &e.children {
                if let OoxmlNode::Element(ce) = ch {
                    collect_ids(ce, out);
                }
            }
        }
        collect_ids(&store.package().main_part().root, &mut ids);
        ids
    };
    assert_eq!(drawings.len(), 5);
    let (c10_open_f, c20_open_h, c20_open_f2) = (drawings[1], drawings[2], drawings[4]);

    for target in [c10_open_f, c20_open_h, c20_open_f2] {
        let err = store.transact([TreeDocOp::UnlinkTextBox { drawing_id: target }]);
        assert_eq!(
            err,
            Err(StoreRejection::ContentControlLocked),
            "unlinking drawing {target:?} must reject when affected sibling is contentLocked"
        );
    }
    assert_eq!(
        read_shape_summary(store.package(), &main_part, drawings[0])
            .unwrap()
            .linked_txbx_id,
        Some(10)
    );
}

#[test]
fn shape_unlink_head_middle_follower_sdt_lock_and_style_routing() {
    verify_3box_middle_and_head_unlink_and_routing();
    verify_locked_sibling_unlink_rejection();
}

#[test]
fn read_shape_summary_on_linked_follower_resolves_chain_head_body_text() {
    use super::read_shape_summary;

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

fn verify_smartart_parts_present(pkg: &OoxmlPackage, main_id: &PartId) {
    use crate::opc::{
        CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING,
        CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_DIAGRAM_COLORS,
        REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_DIAGRAM_LAYOUT,
        REL_TYPE_DIAGRAM_QUICK_STYLE,
    };

    for (path, expected_ct) in [
        ("word/diagrams/data1.xml", CONTENT_TYPE_DIAGRAM_DATA),
        ("word/diagrams/layout1.xml", CONTENT_TYPE_DIAGRAM_LAYOUT),
        ("word/diagrams/colors1.xml", CONTENT_TYPE_DIAGRAM_COLORS),
        (
            "word/diagrams/quickStyle1.xml",
            CONTENT_TYPE_DIAGRAM_QUICK_STYLE,
        ),
        ("word/diagrams/drawing1.xml", CONTENT_TYPE_DIAGRAM_DRAWING),
    ] {
        let pid = PartId::new(path).unwrap();
        assert!(pkg.part(&pid).is_some(), "missing {path}");
        assert_eq!(pkg.content_types().resolve(pid.as_str()), Some(expected_ct));
    }
    let data1_id = PartId::new("word/diagrams/data1.xml").unwrap();
    assert_eq!(
        pkg.relationships()
            .for_owner(Some(&data1_id))
            .iter()
            .filter(|r| r.rel_type == REL_TYPE_DIAGRAM_DRAWING)
            .count(),
        1
    );
    for rel_ty in [
        REL_TYPE_DIAGRAM_DATA,
        REL_TYPE_DIAGRAM_LAYOUT,
        REL_TYPE_DIAGRAM_COLORS,
        REL_TYPE_DIAGRAM_QUICK_STYLE,
    ] {
        let count = pkg
            .relationships()
            .for_owner(Some(main_id))
            .iter()
            .filter(|r| r.rel_type == rel_ty)
            .count();
        assert_eq!(count, 1);
    }
}

fn verify_smartart_cycle_rejection() {
    use crate::namespaces::{DGM_NS, DRAWINGML_NS};

    let cyclic_data = format!(
        r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{DRAWINGML_NS}">
                <dgm:ptLst>
                    <dgm:pt modelId="doc" type="doc"/>
                    <dgm:pt modelId="a" type="node"><dgm:t><a:p><a:r><a:t>Node A</a:t></a:r></a:p></dgm:t></dgm:pt>
                    <dgm:pt modelId="b" type="node"><dgm:t><a:p><a:r><a:t>Node B</a:t></a:r></a:p></dgm:t></dgm:pt>
                </dgm:ptLst>
                <dgm:cxnLst>
                    <dgm:cxn modelId="c0" type="parOf" srcId="doc" destId="a" srcOrd="0" destOrd="0"/>
                    <dgm:cxn modelId="c1" type="parOf" srcId="a" destId="b" srcOrd="0" destOrd="0"/>
                    <dgm:cxn modelId="c2" type="parOf" srcId="b" destId="a" srcOrd="0" destOrd="0"/>
                    <dgm:cxn modelId="c3" type="parOf" srcId="b" destId="b" srcOrd="1" destOrd="0"/>
                </dgm:cxnLst>
            </dgm:dataModel>"#
    );
    let parsed_cyclic = crate::smartart::parse_diagram_data_xml_str(&cyclic_data);
    assert_eq!(parsed_cyclic.len(), 1);
    assert_eq!(parsed_cyclic[0].id, "a");
    assert_eq!(parsed_cyclic[0].children.len(), 1);
    assert_eq!(parsed_cyclic[0].children[0].id, "b");
    assert!(parsed_cyclic[0].children[0].children.is_empty());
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

fn verify_qr_v1_hello() {
    use rocx_contracts::QrErrorCorrection;

    use crate::barcode::encode_qr_matrix;

    let qr = encode_qr_matrix(b"HELLO", QrErrorCorrection::M).expect("QR V1-M HELLO");
    assert_eq!(qr.version, 1);
    assert_eq!(qr.size, 21);
    assert!(qr.mask < 8);
    const EXPECTED_M_FORMAT: [u16; 8] = [
        0x5412, 0x5125, 0x5E7C, 0x5B4B, 0x45F9, 0x40CE, 0x4F97, 0x4AA0,
    ];
    assert_eq!(qr.format_bits, EXPECTED_M_FORMAT[usize::from(qr.mask)]);
    assert!(qr.module(13, 8));
    assert!(qr.module(0, 0));
    assert!(!qr.module(1, 1));
    assert!(qr.module(2, 2));
    assert!(!qr.module(7, 7));
    let expected_msb = ((qr.format_bits >> 14) & 1) != 0;
    let expected_lsb = (qr.format_bits & 1) != 0;
    assert_eq!(qr.module(8, 0), expected_msb);
    assert_eq!(qr.module(20, 8), expected_msb);
    assert_eq!(qr.module(0, 8), expected_lsb);
    assert_eq!(qr.module(8, 20), expected_lsb);
    let codewords = qr.decode_unmasked_codewords();
    assert_eq!(codewords.len(), 26);
    assert_eq!(
        &codewords[..16],
        &[
            0x40, 0x54, 0x84, 0x54, 0xC4, 0xC4, 0xF0, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC,
            0x11, 0xEC
        ]
    );
    assert!(crate::barcode::verify_gf256_rs_syndrome(&codewords, 10));
}

fn verify_1d_barcode_validation_and_vectors() {
    use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

    use crate::barcode::{BarcodeSpec, code128_checksum_and_patterns, render_barcode_svg};

    let ean_valid = BarcodeSpec {
        symbology: BarcodeSymbology::Ean13,
        payload: "4006381333931".to_owned(),
        ec_level: QrErrorCorrection::M,
        fg_hex: "000000".to_owned(),
        bg_hex: Some("FFFFFF".to_owned()),
        show_human_text: true,
        width_emu: 2_743_200,
        height_emu: 1_143_000,
    };
    let ean_svg = render_barcode_svg(&ean_valid).expect("valid EAN-13");
    assert!(ean_svg.contains("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(ean_svg.contains("<rect "));
    let ean_12 = BarcodeSpec {
        payload: "400638133393".to_owned(),
        ..ean_valid.clone()
    };
    assert_eq!(
        render_barcode_svg(&ean_12).expect("12-digit EAN-13"),
        ean_svg
    );
    let ean_bad_check = BarcodeSpec {
        payload: "4006381333930".to_owned(),
        ..ean_valid.clone()
    };
    assert!(matches!(
        ean_bad_check.validate(),
        Err(StoreRejection::InvalidArgs(_))
    ));

    let (c128_check, c128_syms) = code128_checksum_and_patterns("ABC").expect("Code 128 ABC");
    assert_eq!(c128_check, 1);
    assert_eq!(c128_syms, vec![104, 33, 34, 35, 1, 106]);

    let bad_c128 = BarcodeSpec {
        symbology: BarcodeSymbology::Code128,
        payload: "BAD\x01CHAR".to_owned(),
        ..ean_valid.clone()
    };
    assert!(matches!(
        bad_c128.validate(),
        Err(StoreRejection::InvalidArgs(_))
    ));

    let bad_c39 = BarcodeSpec {
        symbology: BarcodeSymbology::Code39,
        payload: "lowercase".to_owned(),
        ..ean_valid.clone()
    };
    assert!(matches!(
        bad_c39.validate(),
        Err(StoreRejection::InvalidArgs(_))
    ));
    let bad_c39_star = BarcodeSpec {
        symbology: BarcodeSymbology::Code39,
        payload: "*ABC*".to_owned(),
        ..ean_valid
    };
    assert!(matches!(
        bad_c39_star.validate(),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

fn verify_barcode_store_ops_round_trip() {
    use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

    use crate::barcode::BarcodeSpec;
    use crate::ops::find_element_in_part;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Barcode host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = pkg_from_doc_xml(&doc);
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];

    let qr_spec = BarcodeSpec {
        symbology: BarcodeSymbology::QrCode,
        payload: "HELLO".to_owned(),
        ec_level: QrErrorCorrection::M,
        fg_hex: "112233".to_owned(),
        bg_hex: Some("FFFFFF".to_owned()),
        show_human_text: false,
        width_emu: 1_828_800,
        height_emu: 1_828_800,
    };
    let chg = store
        .transact([TreeDocOp::InsertBarcode {
            paragraph_id: p0,
            offset: 0,
            spec: qr_spec.clone(),
            anchor: None,
        }])
        .expect("InsertBarcode");
    let drawing_id = chg.created_nodes[0];
    let media1 = PartId::new("word/media/image1.svg").unwrap();
    assert!(store.package().raw_part(&media1).is_some());
    store
        .package()
        .validate_invariants()
        .expect("post-insert invariants");
    let drawing = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert_eq!(
        crate::barcode::read_barcode_spec(drawing),
        Some(qr_spec.clone())
    );

    let c39_spec = BarcodeSpec {
        symbology: BarcodeSymbology::Code39,
        payload: "ROCX-42".to_owned(),
        ec_level: QrErrorCorrection::H,
        fg_hex: "000000".to_owned(),
        bg_hex: None,
        show_human_text: true,
        width_emu: 2_743_200,
        height_emu: 914_400,
    };
    store
        .transact([TreeDocOp::UpdateBarcode {
            drawing_id,
            spec: c39_spec.clone(),
        }])
        .expect("UpdateBarcode");
    let media2 = PartId::new("word/media/image2.svg").unwrap();
    assert!(store.package().raw_part(&media1).is_none());
    assert!(store.package().raw_part(&media2).is_some());
    store
        .package()
        .validate_invariants()
        .expect("post-update invariants");
    let drawing_after = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert_eq!(
        crate::barcode::read_barcode_spec(drawing_after),
        Some(c39_spec)
    );

    store.undo().expect("undo UpdateBarcode");
    assert!(store.package().raw_part(&media1).is_some());
    assert!(store.package().raw_part(&media2).is_none());
    let drawing_undo = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert_eq!(
        crate::barcode::read_barcode_spec(drawing_undo),
        Some(qr_spec)
    );

    store.redo().expect("redo UpdateBarcode");
    assert!(store.package().raw_part(&media2).is_some());
    store
        .transact([TreeDocOp::DeleteDrawing { drawing_id }])
        .expect("DeleteDrawing");
    assert!(store.package().raw_part(&media2).is_none());
    store.undo().expect("undo DeleteDrawing");
    assert!(store.package().raw_part(&media2).is_some());
    store.undo().expect("undo UpdateBarcode 2");
    store.undo().expect("undo InsertBarcode");
    assert!(store.package().raw_part(&media1).is_none());
    store
        .package()
        .validate_invariants()
        .expect("post-undo-all invariants");
}

#[test]
fn barcode_qr_code128_ean13_code39_emit_valid_vectors_and_reject_bad_payloads() {
    verify_qr_v1_hello();
    verify_1d_barcode_validation_and_vectors();
    verify_barcode_store_ops_round_trip();
}
