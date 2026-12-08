#![forbid(unsafe_code)]

use rocx_contracts::ResourceLimits;
use rocx_store::ops::media_ole::{
    EmbeddedMediaSpec, EmbeddedObjectKind, EmbeddedObjectUpdateSpec, MAX_EMBEDDED_OBJECT_BYTES,
    extract_embedded_object_bytes, list_embedded_objects,
};
use rocx_store::{
    OoxmlPackage, StoreRejection, TreeDocOp, TreeDocumentStore, validate_package_invariants,
};

#[test]
fn ole_and_media_store_ops_enforce_allowlist_size_cap_and_gc() {
    let pkg = OoxmlPackage::new_blank();
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.index().paragraphs()[0];

    let pdf_bytes = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n".to_vec();
    let xlsx_bytes = b"PK\x03\x04\x14\x00\x00\x00\x08\x00xlsx-dummy-payload".to_vec();
    let mp4_bytes = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec();

    // 1. Valid inert OLE attachments (.pdf, .xlsx) and embedded video (.mp4) + online card succeed.
    let c1 = store
        .transact([TreeDocOp::InsertOleObject {
            paragraph_id: p0,
            offset: 0,
            filename: "report.pdf".to_owned(),
            bytes: pdf_bytes.clone(),
            prog_id: None,
            display_as_icon: true,
        }])
        .expect("insert pdf ole");
    let pdf_id = c1.created_nodes[0];

    let c2 = store
        .transact([TreeDocOp::InsertOleObject {
            paragraph_id: p0,
            offset: 1,
            filename: "budget.xlsx".to_owned(),
            bytes: xlsx_bytes.clone(),
            prog_id: Some("Excel.Sheet.12".to_owned()),
            display_as_icon: false,
        }])
        .expect("insert xlsx ole");
    let xlsx_id = c2.created_nodes[0];

    let c3 = store
        .transact([TreeDocOp::InsertEmbeddedMedia {
            paragraph_id: p0,
            offset: 2,
            spec: EmbeddedMediaSpec::LocalMedia {
                filename: "clip.mp4".to_owned(),
                bytes: mp4_bytes.clone(),
                label: Some("Product Demo".to_owned()),
                width_emu: None,
                height_emu: None,
                poster_image: None,
                anchor: None,
            },
        }])
        .expect("insert mp4 media");
    let mp4_id = c3.created_nodes[0];

    let c4 = store
        .transact([TreeDocOp::InsertEmbeddedMedia {
            paragraph_id: p0,
            offset: 3,
            spec: EmbeddedMediaSpec::OnlineMedia {
                url: "https://example.com/watch?v=123".to_owned(),
                title: Some("Training Stream".to_owned()),
                width_emu: None,
                height_emu: None,
                anchor: None,
            },
        }])
        .expect("insert online media");
    let online_id = c4.created_nodes[0];

    validate_package_invariants(store.package()).expect("invariants valid after inserts");

    let items = list_embedded_objects(store.package());
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].kind, EmbeddedObjectKind::OleObject);
    assert_eq!(items[0].label, "report.pdf");
    assert!(items[0].display_as_icon);
    assert_eq!(items[1].kind, EmbeddedObjectKind::OleObject);
    assert_eq!(items[1].label, "budget.xlsx");
    assert!(!items[1].display_as_icon);
    assert_eq!(items[2].kind, EmbeddedObjectKind::Video);
    assert_eq!(items[2].label, "Product Demo");
    assert_eq!(items[3].kind, EmbeddedObjectKind::OnlineMedia);
    assert_eq!(
        items[3].online_url.as_deref(),
        Some("https://example.com/watch?v=123")
    );

    let (pdf_name, pdf_out) =
        extract_embedded_object_bytes(store.package(), pdf_id).expect("extract pdf");
    assert_eq!(pdf_name, "report.pdf");
    assert_eq!(pdf_out, pdf_bytes);

    let (xlsx_name, xlsx_out) =
        extract_embedded_object_bytes(store.package(), xlsx_id).expect("extract xlsx");
    assert_eq!(xlsx_name, "budget.xlsx");
    assert_eq!(xlsx_out, xlsx_bytes);

    let (mp4_name, mp4_out) =
        extract_embedded_object_bytes(store.package(), mp4_id).expect("extract mp4");
    assert_eq!(mp4_name, "clip.mp4");
    assert_eq!(mp4_out, mp4_bytes);

    // Online media card has no local binary payload to extract.
    assert!(extract_embedded_object_bytes(store.package(), online_id).is_err());

    // 2. Round-trip save and reopen preserves everything cleanly.
    let zip_bytes = store.package().to_bytes().expect("serialize package");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("reopen package");
    assert!(warnings.is_empty());
    validate_package_invariants(&reopened).expect("reopened invariants");
    assert_eq!(list_embedded_objects(&reopened).len(), 4);

    assert_security_rejections(&mut store, p0);
    assert_gc_and_undo_redo(&mut store, pdf_id, mp4_id, &items);
}

fn assert_security_rejections(store: &mut TreeDocumentStore, p0: rocx_contracts::NodeId) {
    for bad_name in [
        "malware.exe",
        "SCRIPT.PS1",
        "run.bat",
        "payload.dll",
        "hack.sh",
        "dropper.pdf.exe",
    ] {
        assert!(
            matches!(
                store.transact([TreeDocOp::InsertOleObject {
                    paragraph_id: p0,
                    offset: 0,
                    filename: bad_name.to_owned(),
                    bytes: b"safe-bytes".to_vec(),
                    prog_id: None,
                    display_as_icon: true,
                }]),
                Err(StoreRejection::InvalidArgs(_))
            ),
            "expected rejection for `{bad_name}`"
        );
    }

    for bad_magic in [
        b"MZ\x90\x00\x03\x00\x00\x00".as_slice(),
        b"\x7FELF\x02\x01\x01\x00".as_slice(),
        b"#!/bin/sh\nrm -rf /".as_slice(),
        b"\xCF\xFA\xED\xFE\x07\x00\x00\x01".as_slice(),
    ] {
        assert!(matches!(
            store.transact([TreeDocOp::InsertOleObject {
                paragraph_id: p0,
                offset: 0,
                filename: "disguised.pdf".to_owned(),
                bytes: bad_magic.to_vec(),
                prog_id: None,
                display_as_icon: true,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::InsertEmbeddedMedia {
                paragraph_id: p0,
                offset: 0,
                spec: EmbeddedMediaSpec::LocalMedia {
                    filename: "disguised.mp4".to_owned(),
                    bytes: bad_magic.to_vec(),
                    label: None,
                    width_emu: None,
                    height_emu: None,
                    poster_image: None,
                    anchor: None,
                },
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    let oversized = vec![b'A'; MAX_EMBEDDED_OBJECT_BYTES + 1];
    assert!(matches!(
        store.transact([TreeDocOp::InsertOleObject {
            paragraph_id: p0,
            offset: 0,
            filename: "huge.txt".to_owned(),
            bytes: oversized.clone(),
            prog_id: None,
            display_as_icon: true,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertEmbeddedMedia {
            paragraph_id: p0,
            offset: 0,
            spec: EmbeddedMediaSpec::LocalMedia {
                filename: "huge.mp4".to_owned(),
                bytes: oversized,
                label: None,
                width_emu: None,
                height_emu: None,
                poster_image: None,
                anchor: None,
            },
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    for bad_url in [
        "javascript:alert(1)",
        "file:///C:/Windows/System32/calc.exe",
        "ftp://files.example.org/video.mp4",
        "",
    ] {
        assert!(matches!(
            store.transact([TreeDocOp::InsertEmbeddedMedia {
                paragraph_id: p0,
                offset: 0,
                spec: EmbeddedMediaSpec::OnlineMedia {
                    url: bad_url.to_owned(),
                    title: None,
                    width_emu: None,
                    height_emu: None,
                    anchor: None,
                },
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
}

fn assert_gc_and_undo_redo(
    store: &mut TreeDocumentStore,
    pdf_id: rocx_contracts::NodeId,
    mp4_id: rocx_contracts::NodeId,
    items: &[rocx_store::EmbeddedObjectSummary],
) {
    let pdf_part = items[0].target_part.clone().expect("pdf target part");
    let mp4_part = items[2].target_part.clone().expect("mp4 target part");

    store
        .transact([TreeDocOp::DeleteEmbeddedObject { node_id: pdf_id }])
        .expect("delete pdf ole");
    assert!(store.package().raw_part(&pdf_part).is_none());
    validate_package_invariants(store.package()).expect("invariants after pdf delete");

    store
        .transact([TreeDocOp::DeleteEmbeddedObject { node_id: mp4_id }])
        .expect("delete mp4 media");
    assert!(store.package().raw_part(&mp4_part).is_none());
    assert_eq!(list_embedded_objects(store.package()).len(), 2);
    validate_package_invariants(store.package()).expect("invariants after mp4 delete");

    store.undo().expect("undo mp4 delete");
    assert!(store.package().raw_part(&mp4_part).is_some());
    assert_eq!(list_embedded_objects(store.package()).len(), 3);
    validate_package_invariants(store.package()).expect("invariants after undo");

    store.redo().expect("redo mp4 delete");
    assert!(store.package().raw_part(&mp4_part).is_none());
    assert_eq!(list_embedded_objects(store.package()).len(), 2);
    validate_package_invariants(store.package()).expect("invariants after redo");
}

#[test]
fn update_embedded_object_updates_ole_media_and_online_in_place_and_undoes() {
    let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
    let p0 = store.index().paragraphs()[0];

    let ole_id = store
        .transact([TreeDocOp::InsertOleObject {
            paragraph_id: p0,
            offset: 0,
            filename: "contract.pdf".to_owned(),
            bytes: b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".to_vec(),
            prog_id: None,
            display_as_icon: true,
        }])
        .expect("insert ole")
        .created_nodes[0];

    let media_id = store
        .transact([TreeDocOp::InsertEmbeddedMedia {
            paragraph_id: p0,
            offset: 1,
            spec: EmbeddedMediaSpec::LocalMedia {
                filename: "clip.mp4".to_owned(),
                bytes: b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec(),
                label: Some("Initial Clip".to_owned()),
                width_emu: None,
                height_emu: None,
                poster_image: None,
                anchor: None,
            },
        }])
        .expect("insert media")
        .created_nodes[0];

    let online_id = store
        .transact([TreeDocOp::InsertEmbeddedMedia {
            paragraph_id: p0,
            offset: 2,
            spec: EmbeddedMediaSpec::OnlineMedia {
                url: "https://example.com/v1".to_owned(),
                title: Some("Old Stream".to_owned()),
                width_emu: None,
                height_emu: None,
                anchor: None,
            },
        }])
        .expect("insert online")
        .created_nodes[0];

    // Toggle OLE display_as_icon to false in place.
    store
        .transact([TreeDocOp::UpdateEmbeddedObject {
            node_id: ole_id,
            spec: EmbeddedObjectUpdateSpec::Ole {
                display_as_icon: false,
            },
        }])
        .expect("update ole icon flag");
    let after_ole = list_embedded_objects(store.package());
    assert_eq!(after_ole.len(), 3);
    assert!(!after_ole[0].display_as_icon);

    // Update LocalMedia label in place without creating duplicates.
    store
        .transact([TreeDocOp::UpdateEmbeddedObject {
            node_id: media_id,
            spec: EmbeddedObjectUpdateSpec::Media {
                label: Some("Updated Clip".to_owned()),
                poster_image: None,
            },
        }])
        .expect("update media label");
    let after_media = list_embedded_objects(store.package());
    assert_eq!(after_media.len(), 3);
    assert_eq!(after_media[1].label, "Updated Clip");

    // Update OnlineMedia URL & title in place and reject unsafe URL updates.
    assert!(matches!(
        store.transact([TreeDocOp::UpdateEmbeddedObject {
            node_id: online_id,
            spec: EmbeddedObjectUpdateSpec::OnlineMedia {
                url: "javascript:alert(1)".to_owned(),
                title: Some("Bad".to_owned()),
            },
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    store
        .transact([TreeDocOp::UpdateEmbeddedObject {
            node_id: online_id,
            spec: EmbeddedObjectUpdateSpec::OnlineMedia {
                url: "https://cdn.example.org/v2".to_owned(),
                title: Some("New Stream".to_owned()),
            },
        }])
        .expect("update online media");
    let after_online = list_embedded_objects(store.package());
    assert_eq!(after_online.len(), 3);
    assert_eq!(after_online[2].label, "New Stream");
    assert_eq!(
        after_online[2].online_url.as_deref(),
        Some("https://cdn.example.org/v2")
    );
    validate_package_invariants(store.package()).expect("invariants valid after updates");

    // Undo restores previous OnlineMedia title/URL cleanly.
    store.undo().expect("undo online update");
    let undone = list_embedded_objects(store.package());
    assert_eq!(undone[2].label, "Old Stream");
    assert_eq!(
        undone[2].online_url.as_deref(),
        Some("https://example.com/v1")
    );
    store.redo().expect("redo online update");
    let redone = list_embedded_objects(store.package());
    assert_eq!(redone[2].label, "New Stream");
}
