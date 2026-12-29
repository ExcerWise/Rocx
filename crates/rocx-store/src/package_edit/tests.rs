use rocx_contracts::{PartId, ResourceLimits};

use super::{
    add_relationship, ensure_part, ensure_raw_part, has_vba_macros, list_activex_parts,
    remove_part, remove_relationship, set_main_document_content_type, strip_vba_macros,
    validate_package_invariants,
};
use crate::errors::{PackageInvariantCode, StoreError, WarningCollector};
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
    CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
    CONTENT_TYPE_TEMPLATE_MAIN, CONTENT_TYPE_VBA_DATA, CONTENT_TYPE_VBA_PROJECT, CONTENT_TYPE_XML,
    PackageKind, REL_TYPE_DIGITAL_SIGNATURE, REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
    REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_VBA_DATA, REL_TYPE_VBA_PROJECT, TargetMode,
    write_zip_deterministic,
};
use crate::package::OoxmlPackage;
use crate::tree::build_ooxml_part;
use crate::xml::read_xml_bounded;

#[test]
fn preserves_ignored_mime_non_required_raw_part_across_content_type_edits() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/customXml/item1.bin" ContentType="notamime"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let raw_custom = b"custom-raw-payload";
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("customXml/item1.bin".to_owned(), raw_custom),
    ])
    .unwrap();

    let (mut pkg, warnings) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(!warnings.is_empty());
    validate_package_invariants(&pkg).expect("ignored MIME on unreferenced raw part valid");

    let custom_id = PartId::new("customXml/item1.bin").unwrap();
    assert_eq!(pkg.raw_part(&custom_id), Some(raw_custom.as_slice()));

    let png_id = PartId::new("word/media/image1.png").unwrap();
    ensure_raw_part(&mut pkg, png_id.clone(), "image/png", vec![1, 2, 3, 4]).unwrap();

    let saved = pkg.to_bytes().unwrap();
    let (reopened, reopened_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(reopened.raw_part(&custom_id), Some(raw_custom.as_slice()));
    assert_eq!(reopened.raw_part(&png_id), Some([1u8, 2, 3, 4].as_slice()));
    assert!(
        reopened_warnings
            .iter()
            .any(|w| w.message.contains("notamime")),
        "expected ignored invalid MIME override to be preserved in [Content_Types].xml"
    );
}

#[test]
fn package_edit_keeps_parts_rels_and_content_types_synchronized() {
    let mut pkg = OoxmlPackage::new_blank();

    // Add modeled part word/numbering.xml + relationship from word/document.xml.
    let num_id = PartId::new("word/numbering.xml").unwrap();
    let num_xml = format!(r#"<w:numbering xmlns:w="{WML_NS}"/>"#);
    let raw_num = read_xml_bounded(num_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let mut warnings = WarningCollector::new(16);
    let num_part = build_ooxml_part(
        num_id.clone(),
        CONTENT_TYPE_NUMBERING,
        &raw_num,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, num_part).expect("ensure numbering part");
    let main_id = pkg.main_part_id().clone();
    let num_rid = add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_NUMBERING,
        "numbering.xml",
        TargetMode::Internal,
    )
    .expect("add numbering rel");

    // Add raw PNG part + image relationship.
    let img_id = PartId::new("word/media/image1.png").unwrap();
    let png = b"\x89PNG\r\n\x1a\nDATA".to_vec();
    ensure_raw_part(&mut pkg, img_id.clone(), "image/png", png.clone()).expect("ensure png");
    let img_rid = add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_IMAGE,
        "media/image1.png",
        TargetMode::Internal,
    )
    .expect("add img rel");
    validate_package_invariants(&pkg).expect("invariants valid after adds");

    // Save, reopen, and verify everything survived.
    let saved = pkg.to_bytes().unwrap();
    let (mut reopened, rw) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert!(rw.is_empty());
    assert!(reopened.part(&num_id).is_some());
    assert_eq!(reopened.raw_part(&img_id), Some(png.as_slice()));
    assert!(
        reopened
            .relationships()
            .find_by_id(Some(&main_id), &num_rid)
            .is_some()
    );
    assert!(
        reopened
            .relationships()
            .find_by_id(Some(&main_id), &img_rid)
            .is_some()
    );

    // Remove raw image part -> incoming rel and raw bytes both disappear cleanly.
    assert!(remove_part(&mut reopened, &img_id).expect("remove png"));
    assert!(reopened.raw_part(&img_id).is_none());
    assert!(
        reopened
            .relationships()
            .find_by_id(Some(&main_id), &img_rid)
            .is_none()
    );
    validate_package_invariants(&reopened).expect("invariants valid after remove_part");

    // Switch document -> template -> round trip.
    set_main_document_content_type(&mut reopened, PackageKind::Template)
        .expect("switch to template");
    assert_eq!(reopened.package_kind(), PackageKind::Template);
    let tpl_bytes = reopened.to_bytes().unwrap();
    let (tpl_reopened, _) = OoxmlPackage::from_bytes(&tpl_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(tpl_reopened.package_kind(), PackageKind::Template);

    // Remove relationship directly.
    assert!(
        remove_relationship(&mut reopened, Some(&main_id), &num_rid)
            .unwrap()
            .is_some()
    );
    assert!(
        reopened
            .relationships()
            .find_by_id(Some(&main_id), &num_rid)
            .is_none()
    );

    // Reserved part names must fail closed.
    let bad_id = PartId::new("[Content_Types].xml").unwrap();
    assert!(matches!(
        ensure_raw_part(&mut reopened, bad_id, "application/octet-stream", vec![]),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidPartName,
            ..
        })
    ));
}

#[test]
fn remove_part_clears_stale_rels_override_when_part_uses_default_extension() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="txt" ContentType="text/plain"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/customXml/_rels/item1.txt.rels" ContentType="{CONTENT_TYPE_RELS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let item_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("customXml/item1.txt".to_owned(), b"hello"),
        (
            "customXml/_rels/item1.txt.rels".to_owned(),
            item_rels.as_bytes(),
        ),
    ])
    .unwrap();

    let (mut pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let item_id = PartId::new("customXml/item1.txt").unwrap();
    let item_rels_id = PartId::new("customXml/_rels/item1.txt.rels").unwrap();
    assert!(pkg.raw_part(&item_id).is_some());
    assert!(pkg.part(&item_rels_id).is_some());

    assert!(remove_part(&mut pkg, &item_id).unwrap());
    assert!(pkg.raw_part(&item_id).is_none());
    assert!(pkg.part(&item_rels_id).is_none());
    assert!(!pkg.content_types().overrides().iter().any(|o| {
        o.part_name
            .eq_ignore_ascii_case("/customXml/_rels/item1.txt.rels")
    }));

    let saved = pkg.to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        !reopened.content_types().overrides().iter().any(|o| o
            .part_name
            .eq_ignore_ascii_case("/customXml/_rels/item1.txt.rels")),
        "stale .rels Override must not persist in [Content_Types].xml"
    );
}

#[test]
fn ensure_raw_part_and_remove_part_drop_replaced_or_removed_ignored_mime_records() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bin" ContentType="badmime"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/customXml/item1.bin" ContentType="notamime"/><Override PartName="/customXml/item2.bin" ContentType="badoverride"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("customXml/item1.bin".to_owned(), b"one"),
        ("customXml/item2.bin".to_owned(), b"two"),
    ])
    .unwrap();

    let (mut pkg, initial_warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(initial_warnings.len() >= 3);

    let item1_id = PartId::new("customXml/item1.bin").unwrap();
    let item2_id = PartId::new("customXml/item2.bin").unwrap();
    let item3_id = PartId::new("customXml/item3.bin").unwrap();

    // Removing item1.bin clears its ignored invalid-MIME Override from [Content_Types].xml.
    assert!(remove_part(&mut pkg, &item1_id).unwrap());
    let after_remove_bytes = pkg.to_bytes().unwrap();
    let (mut after_remove, after_remove_warnings) =
        OoxmlPackage::from_bytes(&after_remove_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        !after_remove_warnings
            .iter()
            .any(|w| w.message.contains("notamime")),
        "removed ignored-MIME Override must not persist in [Content_Types].xml"
    );

    // Replacing item2.bin and adding item3.bin clears ignored Override + Default for .bin.
    ensure_raw_part(
        &mut after_remove,
        item2_id.clone(),
        "application/octet-stream",
        b"fixed2".to_vec(),
    )
    .unwrap();
    ensure_raw_part(
        &mut after_remove,
        item3_id.clone(),
        "application/octet-stream",
        b"fixed3".to_vec(),
    )
    .unwrap();

    let final_bytes = after_remove.to_bytes().unwrap();
    let (reopened, reopened_warnings) =
        OoxmlPackage::from_bytes(&final_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        reopened_warnings.is_empty(),
        "replaced ignored-MIME records must not leak: {reopened_warnings:?}"
    );
    assert_eq!(
        reopened.content_types().resolve(item2_id.as_str()),
        Some("application/octet-stream")
    );
    assert_eq!(
        reopened.content_types().resolve(item3_id.as_str()),
        Some("application/octet-stream")
    );
    assert_eq!(
        reopened
            .content_types()
            .defaults()
            .iter()
            .filter(|d| d.extension.eq_ignore_ascii_case("bin"))
            .count(),
        1
    );
    assert!(
        reopened
            .content_types()
            .overrides()
            .iter()
            .filter(|o| o.part_name.eq_ignore_ascii_case("/customXml/item2.bin"))
            .count()
            <= 1
    );
}

#[test]
fn ensure_part_rejects_mismatched_package_kind_on_main_part() {
    let mut doc_pkg = OoxmlPackage::new_blank();
    let main_id = doc_pkg.main_part_id().clone();
    let mut warnings = WarningCollector::new(16);
    let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();

    let tpl_part = build_ooxml_part(
        main_id.clone(),
        CONTENT_TYPE_TEMPLATE_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    assert!(matches!(
        ensure_part(&mut doc_pkg, tpl_part),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            ..
        })
    ));

    let generic_xml_part =
        build_ooxml_part(main_id.clone(), CONTENT_TYPE_XML, &raw_doc, &mut warnings).unwrap();
    assert!(matches!(
        ensure_part(&mut doc_pkg, generic_xml_part),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            ..
        })
    ));
    validate_package_invariants(&doc_pkg).expect("rejected ensure_part leaves package valid");

    // Matching PackageKind succeeds on both Document and Template packages.
    let matching_doc =
        build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &raw_doc, &mut warnings).unwrap();
    ensure_part(&mut doc_pkg, matching_doc).expect("matching Document main part succeeds");

    let mut tpl_pkg = OoxmlPackage::new_blank_template();
    let tpl_main_id = tpl_pkg.main_part_id().clone();
    let mismatched_doc = build_ooxml_part(
        tpl_main_id,
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    assert!(matches!(
        ensure_part(&mut tpl_pkg, mismatched_doc),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            ..
        })
    ));
}

#[test]
fn strip_vba_macros_removes_vba_parts_rels_and_content_types_cleanly() {
    let mut pkg = OoxmlPackage::new_blank_macro_document();
    assert_eq!(pkg.package_kind(), PackageKind::MacroDocument);

    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    let vba_data_id = PartId::new("word/vbaData.xml").unwrap();
    let activex_id = PartId::new("word/activeX/activeX1.bin").unwrap();
    let main_id = pkg.main_part_id().clone();

    ensure_raw_part(
        &mut pkg,
        vba_id.clone(),
        CONTENT_TYPE_VBA_PROJECT,
        b"\xD0\xCF\x11\xE0FAKE_VBA".to_vec(),
    )
    .unwrap();
    let mut warnings = WarningCollector::new(16);
    let vba_data_xml = read_xml_bounded(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><wne:vbaSuppData xmlns:wne="http://schemas.microsoft.com/office/word/2006/wordml"/>"#,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
    let vba_data_part = build_ooxml_part(
        vba_data_id.clone(),
        CONTENT_TYPE_VBA_DATA,
        &vba_data_xml,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, vba_data_part).unwrap();
    ensure_raw_part(
        &mut pkg,
        activex_id.clone(),
        CONTENT_TYPE_ACTIVEX_BIN,
        b"ACTIVEX_BIN".to_vec(),
    )
    .unwrap();

    let _ = add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .unwrap();
    let _ = add_relationship(
        &mut pkg,
        Some(&vba_id),
        REL_TYPE_VBA_DATA,
        "vbaData.xml",
        TargetMode::Internal,
    )
    .unwrap();

    assert!(has_vba_macros(&pkg));
    assert_eq!(list_activex_parts(&pkg), vec![activex_id.clone()]);

    let stripped = strip_vba_macros(&mut pkg).unwrap();
    assert!(stripped);
    assert!(!has_vba_macros(&pkg));
    assert!(pkg.raw_part(&vba_id).is_none());
    assert!(pkg.part(&vba_data_id).is_none());
    assert!(pkg.raw_part(&activex_id).is_some());
    assert!(pkg.content_types().resolve("word/vbaProject.bin").is_none());
    assert_ne!(
        pkg.content_types().resolve("word/vbaData.xml"),
        Some(CONTENT_TYPE_VBA_DATA)
    );
    assert!(
        !pkg.content_types()
            .resolved_overrides()
            .contains_key("word/vbadata.xml")
    );

    set_main_document_content_type(&mut pkg, PackageKind::Document).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reopened, rw) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(rw.is_empty());
    assert_eq!(reopened.package_kind(), PackageKind::Document);
    assert!(!has_vba_macros(&reopened));
    assert!(reopened.raw_part(&activex_id).is_some());
}

#[test]
fn digital_signature_detection_listing_and_stripping_roundtrips_cleanly() {
    let mut pkg = OoxmlPackage::new_blank();
    assert!(!pkg.has_digital_signatures());
    assert!(pkg.list_digital_signature_parts().is_empty());
    assert!(!pkg.strip_digital_signatures());

    let origin_id = PartId::new("_xmlsignatures/origin.sigs").unwrap();
    let sig1_id = PartId::new("_xmlsignatures/sig1.xml").unwrap();
    let cert_id = PartId::new("_xmlsignatures/cert.cer").unwrap();

    ensure_raw_part(
        &mut pkg,
        origin_id.clone(),
        CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN,
        Vec::new(),
    )
    .unwrap();
    ensure_raw_part(
        &mut pkg,
        cert_id.clone(),
        CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
        b"CERT".to_vec(),
    )
    .unwrap();

    let mut warnings = WarningCollector::new(16);
    let sig_xml = read_xml_bounded(
            br#"<?xml version="1.0" encoding="UTF-8"?><Signature xmlns="http://www.w3.org/2000/09/xmldsig#"/>"#,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
    let sig_part = build_ooxml_part(
        sig1_id.clone(),
        CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
        &sig_xml,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, sig_part).unwrap();

    let _ = add_relationship(
        &mut pkg,
        None,
        REL_TYPE_DIGITAL_SIGNATURE_ORIGIN,
        "_xmlsignatures/origin.sigs",
        TargetMode::Internal,
    )
    .unwrap();
    let _ = add_relationship(
        &mut pkg,
        Some(&origin_id),
        REL_TYPE_DIGITAL_SIGNATURE,
        "sig1.xml",
        TargetMode::Internal,
    )
    .unwrap();
    let _ = add_relationship(
        &mut pkg,
        Some(&origin_id),
        REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
        "cert.cer",
        TargetMode::Internal,
    )
    .unwrap();

    assert!(pkg.has_digital_signatures());
    let listed = pkg.list_digital_signature_parts();
    assert_eq!(listed.len(), 4);
    assert!(listed.iter().any(|p| p == &origin_id));
    assert!(listed.iter().any(|p| p == &sig1_id));
    assert!(listed.iter().any(|p| p == &cert_id));
    assert!(
        listed
            .iter()
            .any(|p| p.as_str() == "_xmlsignatures/_rels/origin.sigs.rels")
    );

    assert!(pkg.strip_digital_signatures());
    assert!(!pkg.has_digital_signatures());
    assert!(pkg.list_digital_signature_parts().is_empty());
    assert!(!pkg.strip_digital_signatures());
    assert!(pkg.part(&sig1_id).is_none());
    assert!(pkg.raw_part(&origin_id).is_none());
    assert!(pkg.raw_part(&cert_id).is_none());
    assert!(
        pkg.part(&PartId::new("_xmlsignatures/_rels/origin.sigs.rels").unwrap())
            .is_none()
    );
    assert!(
        pkg.relationships()
            .find_by_type(None, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN)
            .is_none()
    );
    assert!(
        pkg.content_types()
            .resolve("_xmlsignatures/origin.sigs")
            .is_none()
    );
    assert!(
        pkg.content_types()
            .resolve("_xmlsignatures/cert.cer")
            .is_none()
    );
    assert_ne!(
        pkg.content_types().resolve("_xmlsignatures/sig1.xml"),
        Some(CONTENT_TYPE_DIGITAL_SIGNATURE_XML)
    );
    assert!(
        !pkg.content_types()
            .resolved_overrides()
            .contains_key("_xmlsignatures/sig1.xml")
    );
    pkg.validate_invariants().unwrap();

    let bytes = pkg.to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(!reopened.has_digital_signatures());
}

#[test]
fn write_embedded_fonts_double_save_removes_orphaned_odttf_parts_and_rels() {
    use super::{EmbeddedFontAsset, EmbeddedFontSlot, write_embedded_fonts_to_package};

    let mut pkg = OoxmlPackage::new_blank();
    let asset_v1 = EmbeddedFontAsset {
        family: "Calibri".to_owned(),
        slot: EmbeddedFontSlot::Regular,
        font_key_guid: Some("{11111111-2222-3333-4444-555555555555}".to_owned()),
        subsetted: true,
        bytes: vec![0x42; 64],
    };
    write_embedded_fonts_to_package(&mut pkg, &[asset_v1]).expect("first embed save");
    let font1 = PartId::new("word/fonts/font1.odttf").unwrap();
    assert!(pkg.raw_part(&font1).is_some());

    let asset_v2 = EmbeddedFontAsset {
        family: "Calibri".to_owned(),
        slot: EmbeddedFontSlot::Regular,
        font_key_guid: Some("{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".to_owned()),
        subsetted: true,
        bytes: vec![0x99; 48],
    };
    write_embedded_fonts_to_package(&mut pkg, &[asset_v2]).expect("second embed save");
    let font2 = PartId::new("word/fonts/font2.odttf").unwrap();
    assert!(
        pkg.raw_part(&font1).is_none(),
        "replaced font1.odttf must be pruned"
    );
    assert!(pkg.raw_part(&font2).is_some());
    let ft_id = PartId::new("word/fontTable.xml").unwrap();
    assert_eq!(
        pkg.relationships().for_owner(Some(&ft_id)).len(),
        1,
        "replaced relationship must be removed"
    );
}

#[test]
fn remove_part_scrubs_dangling_ole_and_av_relationship_elements() {
    use crate::namespaces::{DRAWINGML_NS, OLE_OFFICE_NS, RELS_NS, VML_NS};
    use crate::opc::{REL_TYPE_AUDIO, REL_TYPE_IMAGE, REL_TYPE_OLE_OBJECT};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/><Default Extension="png" ContentType="image/png"/><Default Extension="mp3" ContentType="audio/mpeg"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/preview.png"/><Relationship Id="rId2" Type="{REL_TYPE_OLE_OBJECT}" Target="embeddings/oleObject1.bin"/><Relationship Id="rId3" Type="{REL_TYPE_AUDIO}" Target="media/clip.mp3"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:v="{VML_NS}" xmlns:o="{OLE_OFFICE_NS}" xmlns:a="{DRAWINGML_NS}"><w:body><w:p><w:r><w:object><v:shape id="_x0000_i1025"><v:imagedata r:id="rId1"/></v:shape><o:OLEObject Type="Embed" ProgID="Package" ShapeID="_x0000_i1025" r:id="rId2"/></w:object></w:r><w:r><a:audioFile r:link="rId3"/></w:r></w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/media/preview.png".to_owned(), b"pngdata"),
        ("word/embeddings/oleObject1.bin".to_owned(), b"oledata"),
        ("word/media/clip.mp3".to_owned(), b"mp3data"),
    ])
    .unwrap();

    let (mut pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let ole_id = PartId::new("word/embeddings/oleObject1.bin").unwrap();
    let audio_id = PartId::new("word/media/clip.mp3").unwrap();

    assert!(remove_part(&mut pkg, &ole_id).unwrap());
    assert!(remove_part(&mut pkg, &audio_id).unwrap());
    validate_package_invariants(&pkg).expect("invariants valid after scrubbing OLE/AV");

    let doc_xml = String::from_utf8(crate::serialize_ooxml_part(pkg.main_part()).unwrap()).unwrap();
    assert!(
        !doc_xml.contains("OLEObject"),
        "dangling o:OLEObject must be removed: {doc_xml}"
    );
    assert!(
        !doc_xml.contains("rId2"),
        "dangling OLE r:id must be removed: {doc_xml}"
    );
    assert!(
        !doc_xml.contains("audioFile"),
        "dangling a:audioFile must be removed: {doc_xml}"
    );
    assert!(
        !doc_xml.contains("rId3"),
        "dangling audio r:link must be removed: {doc_xml}"
    );
    assert!(
        doc_xml.contains("imagedata") && doc_xml.contains("rId1"),
        "preview image must remain: {doc_xml}"
    );
}
