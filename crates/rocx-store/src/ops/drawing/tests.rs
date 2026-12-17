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

mod drawing_ops_manage;
mod word_authored_washout;
