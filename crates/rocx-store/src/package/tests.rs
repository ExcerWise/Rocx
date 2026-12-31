use rocx_contracts::{EngineError, ImportWarningKind, PartId, ResourceLimits};

use super::{MAX_XML_PARTS, OoxmlPackage};
use crate::errors::StoreError;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, PackageKind, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::oracle::{canonical_ooxml_hash, diff_semantic_digests, semantic_digest};

#[test]
fn blank_package_round_trips_through_both_d9_oracles() {
    let pkg = OoxmlPackage::new_blank();
    assert_eq!(pkg.package_kind(), PackageKind::Document);
    let before_fp = canonical_ooxml_hash(pkg.main_part());
    let before_digest = semantic_digest(&pkg);
    let bytes = pkg.to_bytes().expect("serialize zip");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(before_fp, canonical_ooxml_hash(reopened.main_part()));
    assert!(diff_semantic_digests(&before_digest, &semantic_digest(&reopened)).is_empty());

    let tpl = OoxmlPackage::new_blank_template();
    assert_eq!(tpl.package_kind(), PackageKind::Template);
    let tpl_bytes = tpl.to_bytes().expect("serialize template");
    let (tpl_reopened, tpl_warnings) =
        OoxmlPackage::from_bytes(&tpl_bytes, &ResourceLimits::DEFAULT).expect("reopen template");
    assert!(tpl_warnings.is_empty());
    assert_eq!(tpl_reopened.package_kind(), PackageKind::Template);
}

#[test]
fn enforces_max_xml_parts_and_repairs_dangling_relationships() {
    // 1) Dangling relationship is dropped with a Repair warning; the package stays valid.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="missing-styles.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let dangling_zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (repaired, warnings) = OoxmlPackage::from_bytes(&dangling_zip, &ResourceLimits::DEFAULT)
        .expect("dangling relationship is repaired, not rejected");
    let doc_id = PartId::new("word/document.xml").unwrap();
    assert!(repaired.relationships().for_owner(Some(&doc_id)).is_empty());
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].kind, ImportWarningKind::Repair);
    assert!(warnings[0].message.contains("word/missing-styles.xml"));
    let rels_part = repaired
        .part(&PartId::new("word/_rels/document.xml.rels").unwrap())
        .expect("rels part kept");
    assert!(
        rels_part
            .root
            .children
            .iter()
            .all(|c| c.as_element().is_none())
    );
    let resaved = repaired.to_bytes().expect("repaired package saves");
    let (reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&resaved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(reopen_warnings.is_empty());
    assert!(
        diff_semantic_digests(&semantic_digest(&repaired), &semantic_digest(&reopened)).is_empty()
    );

    // 2) Exceeding MAX_XML_PARTS fails with ResourceLimitExceeded.
    let mut owned_entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        ("word/document.xml".to_owned(), doc.into_bytes()),
    ];
    for i in 0..MAX_XML_PARTS {
        owned_entries.push((format!("word/extra{i}.xml"), b"<root/>".to_vec()));
    }
    let borrowed: Vec<(String, &[u8])> = owned_entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let too_many_zip = write_zip_deterministic(&borrowed).unwrap();
    assert!(matches!(
        OoxmlPackage::from_bytes(&too_many_zip, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    // Ensure PartId is referenced cleanly.
    assert!(
        OoxmlPackage::new_blank()
            .part(&PartId::new("word/styles.xml").unwrap())
            .is_some()
    );
}

/// Builds a minimal document package with `extra` entries and a document `.rels` payload.
fn minimal_zip(doc_rels: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let mut entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ];
    entries.extend(
        extra
            .iter()
            .map(|(name, bytes)| ((*name).to_owned(), *bytes)),
    );
    write_zip_deterministic(&entries).unwrap()
}

#[test]
fn malformed_orphan_xml_part_is_kept_raw_but_referenced_one_still_fails() {
    let empty_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
    let junk: &[u8] = b"======= ./word/fontTable.xml =======\n<?xml version=\"1.0\"?><w:fonts/>";
    let orphan_zip = minimal_zip(&empty_rels, &[("21401.xml", junk)]);
    let (pkg, warnings) = OoxmlPackage::from_bytes(&orphan_zip, &ResourceLimits::DEFAULT)
        .expect("unreferenced malformed part must not reject the package");
    let junk_id = PartId::new("21401.xml").unwrap();
    assert_eq!(pkg.raw_part(&junk_id), Some(junk));
    assert!(pkg.part(&junk_id).is_none());
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].kind, ImportWarningKind::UnreadablePart);
    assert_eq!(warnings[0].part.as_deref(), Some("21401.xml"));
    // Opaque bytes survive save and reload unchanged.
    let (reopened, _) =
        OoxmlPackage::from_bytes(&pkg.to_bytes().unwrap(), &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(reopened.raw_part(&junk_id), Some(junk));

    // The same malformed bytes in a referenced part are still a hard error.
    let styles_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let referenced_zip = minimal_zip(&styles_rels, &[("word/styles.xml", junk)]);
    assert!(matches!(
        OoxmlPackage::from_bytes(&referenced_zip, &ResourceLimits::DEFAULT),
        Err(StoreError::Xml(_))
    ));

    // Security rejections in orphan parts are never downgraded.
    let dtd: &[u8] = b"<!DOCTYPE x [<!ELEMENT x ANY>]><x/>";
    let dtd_zip = minimal_zip(&empty_rels, &[("orphan.xml", dtd)]);
    assert!(matches!(
        OoxmlPackage::from_bytes(&dtd_zip, &ResourceLimits::DEFAULT),
        Err(StoreError::DtdForbidden)
    ));
}

#[test]
fn strict_ooxml_package_opens_as_transitional_and_preserves_or_downgrades() {
    use crate::namespaces::OoxmlConformance;
    use crate::opc::read_zip_bounded;

    let strict_ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let strict_root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let strict_doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/styles" Target="styles.xml"/></Relationships>"#
    );
    let strict_doc = r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main" w:conformance="strict"><w:body><w:p><w:r><w:t>Strict</w:t></w:r></w:p></w:body></w:document>"#;
    let strict_styles = r#"<w:styles xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"/>"#;
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), strict_ct.as_bytes()),
        ("_rels/.rels".to_owned(), strict_root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            strict_doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), strict_doc.as_bytes()),
        ("word/styles.xml".to_owned(), strict_styles.as_bytes()),
    ])
    .unwrap();

    let (pkg, warnings) =
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("Strict package opens");
    assert!(warnings.is_empty());
    assert_eq!(pkg.conformance(), OoxmlConformance::Strict);
    assert_eq!(pkg.main_part().root.namespace, XmlNamespace::Wml);
    let doc_id = PartId::new("word/document.xml").unwrap();
    assert!(
        pkg.relationships()
            .find_by_type(Some(&doc_id), REL_TYPE_STYLES)
            .is_some()
    );

    // `to_bytes()` preserves Strict conformance (`purl.oclc.org` URIs & `w:conformance="strict"`).
    let saved_strict = pkg.to_bytes().expect("save strict");
    let strict_zip = read_zip_bounded(&saved_strict, &ResourceLimits::DEFAULT).unwrap();
    let raw_root_rels = std::str::from_utf8(&strict_zip.get("_rels/.rels").unwrap().bytes).unwrap();
    assert!(
        raw_root_rels
            .contains("http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument")
    );
    let raw_doc = std::str::from_utf8(&strict_zip.get("word/document.xml").unwrap().bytes).unwrap();
    assert!(raw_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
    assert!(raw_doc.contains(r#"w:conformance="strict""#));
    let (reopened_strict, reopen_strict_warnings) =
        OoxmlPackage::from_bytes(&saved_strict, &ResourceLimits::DEFAULT).unwrap();
    assert!(reopen_strict_warnings.is_empty());
    assert_eq!(reopened_strict.conformance(), OoxmlConformance::Strict);
    assert!(
        diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&reopened_strict))
            .is_empty()
    );

    // Explicit Transitional export downgrades Strict URIs and strips `w:conformance="strict"`.
    let (saved_trans, trans_warnings) = pkg
        .to_bytes_with_conformance(OoxmlConformance::Transitional, 32)
        .expect("downgrade to transitional");
    assert!(trans_warnings.is_empty());
    let trans_zip = read_zip_bounded(&saved_trans, &ResourceLimits::DEFAULT).unwrap();
    let trans_rels = std::str::from_utf8(&trans_zip.get("_rels/.rels").unwrap().bytes).unwrap();
    assert!(trans_rels.contains(REL_TYPE_OFFICE_DOCUMENT));
    assert!(!trans_rels.contains("purl.oclc.org"));
    let trans_doc =
        std::str::from_utf8(&trans_zip.get("word/document.xml").unwrap().bytes).unwrap();
    assert!(trans_doc.contains(WML_NS));
    assert!(!trans_doc.contains("purl.oclc.org"));
    assert!(!trans_doc.contains("conformance=\"strict\""));

    let (reopened_trans, _) =
        OoxmlPackage::from_bytes(&saved_trans, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(reopened_trans.conformance(), OoxmlConformance::Transitional);
    assert!(
        diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&reopened_trans)).is_empty()
    );
}

#[test]
fn detects_strict_conformance_from_each_signal_independently() {
    use crate::namespaces::OoxmlConformance;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let trans_root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let strict_root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let trans_doc =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let strict_ns_doc = r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"><w:body><w:p/></w:body></w:document>"#;
    let attr_only_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" w:conformance="strict"><w:body><w:p/></w:body></w:document>"#
    );

    // 1. Strict namespace URI only
    let zip_ns = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
        ("word/document.xml".to_owned(), strict_ns_doc.as_bytes()),
    ])
    .unwrap();
    assert_eq!(
        OoxmlPackage::from_bytes(&zip_ns, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
            .conformance(),
        OoxmlConformance::Strict
    );

    // 2. Strict relationship URI only
    let zip_rel = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), strict_root_rels.as_bytes()),
        ("word/document.xml".to_owned(), trans_doc.as_bytes()),
    ])
    .unwrap();
    assert_eq!(
        OoxmlPackage::from_bytes(&zip_rel, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
            .conformance(),
        OoxmlConformance::Strict
    );

    // 3. `w:document/@conformance="strict"` only
    let zip_attr = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
        ("word/document.xml".to_owned(), attr_only_doc.as_bytes()),
    ])
    .unwrap();
    assert_eq!(
        OoxmlPackage::from_bytes(&zip_attr, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
            .conformance(),
        OoxmlConformance::Strict
    );

    // 4. Pure Transitional stays Transitional
    let zip_trans = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
        ("word/document.xml".to_owned(), trans_doc.as_bytes()),
    ])
    .unwrap();
    assert_eq!(
        OoxmlPackage::from_bytes(&zip_trans, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
            .conformance(),
        OoxmlConformance::Transitional
    );
}

#[test]
fn deserialized_package_round_trips_and_validates_invariants() {
    let pkg = OoxmlPackage::new_blank();
    let encoded = postcard::to_allocvec(&pkg).expect("serialize OoxmlPackage");
    let decoded: OoxmlPackage = postcard::from_bytes(&encoded).expect("deserialize OoxmlPackage");
    assert_eq!(pkg, decoded);
    assert_eq!(
        canonical_ooxml_hash(pkg.main_part()),
        canonical_ooxml_hash(decoded.main_part())
    );
    decoded
        .validate_deserialized_invariants(&ResourceLimits::DEFAULT)
        .expect("valid deserialized invariants");

    let mut broken = decoded.clone();
    broken.main_part_id = PartId::new("word/missing.xml").unwrap();
    assert!(
        broken
            .validate_deserialized_invariants(&ResourceLimits::DEFAULT)
            .is_err()
    );

    let tight = ResourceLimits {
        max_xml_nodes: 1,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        decoded.validate_deserialized_invariants(&tight),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}

#[test]
fn collect_document_font_families_gathers_and_deduplicates_declared_fonts() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let font_table = format!(
        r#"<w:fonts xmlns:w="{WML_NS}"><w:font w:name="Calibri"/><w:font w:name="Georgia"/></w:fonts>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="calibri" w:eastAsia="MS Mincho"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:rFonts w:ascii="+mj-lt" w:hAnsi="Consolas"/></w:rPr><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/fontTable.xml".to_owned(), font_table.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();

    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let fonts = super::collect_document_font_families(&pkg);
    assert_eq!(fonts, vec!["Calibri", "Georgia", "MS Mincho", "Consolas"]);
}

#[test]
fn internal_fragment_hyperlink_relationship_survives_roundtrip() {
    use crate::{TargetMode, validate_package_invariants};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r##"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="#bookmark"/></Relationships>"##
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Link</w:t></w:r></w:p></w:body></w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();

    let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        warnings.is_empty(),
        "unexpected repair warning: {warnings:?}"
    );
    validate_package_invariants(&pkg).expect("invariants ok");
    let saved = pkg.to_bytes().expect("roundtrip save");
    let (reloaded, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    let rel = reloaded
        .relationships()
        .find_by_id(Some(reloaded.main_part_id()), "rId4")
        .expect("rId4 preserved");
    assert_eq!(rel.raw_target, "#bookmark");
    assert_eq!(rel.target_mode, TargetMode::Internal);
}

#[test]
fn repaired_picture_keeps_its_classification_across_reloads() {
    use crate::namespaces::{DRAWINGML_NS, PIC_NS, RELS_NS, WP_NS};
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="gone" Type="{RELS_NS}/image" Target="media/missing.png"/><Relationship Id="valid" Type="{RELS_NS}/image" Target="https://example.org/image.png" TargetMode="External"/></Relationships>"#
    );
    for link in ["", r#"r:link="valid""#] {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wp="{WP_NS}" xmlns:pic="{PIC_NS}">
                <w:body><w:p><w:r><w:t>Caption</w:t><w:drawing><wp:inline>
                <wp:extent cx="1000" cy="1000"/><wp:docPr id="1" name="Photo"/>
                <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic>
                <pic:nvPicPr><pic:cNvPr id="1" name="p"/><pic:cNvPicPr/></pic:nvPicPr>
                <pic:blipFill><a:blip r:embed="gone" {link}/><a:stretch/></pic:blipFill><pic:spPr/>
                </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let (mut pkg, warnings) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(!warnings.is_empty());
        let expected = semantic_digest(&pkg);
        for _ in 0..2 {
            pkg.validate_invariants().unwrap();
            let xml =
                String::from_utf8(crate::serialize::serialize_ooxml_part(pkg.main_part()).unwrap())
                    .unwrap();
            assert!(xml.contains("Caption") && !xml.contains("gone"));
            assert_eq!(xml.contains("valid"), !link.is_empty());
            (pkg, _) = OoxmlPackage::from_bytes(&pkg.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
                .unwrap();
            assert!(diff_semantic_digests(&expected, &semantic_digest(&pkg)).is_empty());
        }
    }
}

#[test]
fn dangling_relationship_scrubs_stale_rid_and_required_reference_elements() {
    use crate::namespaces::{RELS_NS, VML_NS};
    use crate::opc::{CONTENT_TYPE_HEADER, REL_TYPE_HEADER};
    use crate::serialize::serialize_ooxml_part;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId2" Type="{REL_TYPE_HEADER}" Target="header99.xml"/></Relationships>"#
    );
    let hdr_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p/><w:sectPr><w:headerReference w:type="default" r:id="rId1"/><w:headerReference w:type="first" r:id="rId2"/></w:sectPr></w:body></w:document>"#
    );
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}" xmlns:r="{RELS_NS}" xmlns:o="urn:schemas-microsoft-com:office:office"><w:p><w:r><w:pict><v:shape id="S1"><v:imagedata r:id="rId1" o:title="logo"/></v:shape></w:pict></w:r></w:p></w:hdr>"#
    );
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
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
    ])
    .unwrap();

    let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(warnings.len(), 2);

    let hdr_id = PartId::new("word/header1.xml").unwrap();
    assert!(pkg.relationships().for_owner(Some(&hdr_id)).is_empty());
    let hdr_part = pkg.part(&hdr_id).unwrap();
    let hdr_xml = String::from_utf8(serialize_ooxml_part(hdr_part).unwrap()).unwrap();
    assert!(
        !hdr_xml.contains("rId1"),
        "stale r:id must be stripped: {hdr_xml}"
    );
    assert!(
        hdr_xml.contains("o:title=\"logo\""),
        "non-rel attributes preserved: {hdr_xml}"
    );

    let doc_id = PartId::new("word/document.xml").unwrap();
    let doc_part = pkg.part(&doc_id).unwrap();
    let doc_xml = String::from_utf8(serialize_ooxml_part(doc_part).unwrap()).unwrap();
    assert!(
        doc_xml.contains("rId1"),
        "valid headerReference kept: {doc_xml}"
    );
    assert!(
        !doc_xml.contains("rId2"),
        "dangling headerReference removed: {doc_xml}"
    );

    let saved = pkg.to_bytes().expect("save");
    let (_, reopen_warnings) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        reopen_warnings.is_empty(),
        "expected clean reopen: {reopen_warnings:?}"
    );
}

#[test]
fn empty_referenced_custom_xml_part_loads_as_raw_and_round_trips() {
    use crate::opc::REL_TYPE_CUSTOM_XML;
    use crate::validate_package_invariants;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_CUSTOM_XML}" Target="../customXml/item1.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("customXml/item1.xml".to_owned(), b""),
    ])
    .unwrap();

    let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::UnreadablePart),
        "expected UnreadablePart warning: {warnings:?}"
    );
    validate_package_invariants(&pkg).expect("invariants valid");

    let cx_id = PartId::new("customXml/item1.xml").unwrap();
    assert_eq!(pkg.raw_part(&cx_id), Some(&b""[..]));

    let saved = pkg.to_bytes().expect("roundtrip save");
    let (reloaded, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(reloaded.raw_part(&cx_id), Some(&b""[..]));
}

#[test]
fn empty_orphaned_comments_rels_part_is_dropped_and_round_trips() {
    use crate::validate_package_invariants;

    let empty_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
    let orphaned_rels_id = PartId::new("word/_rels/comments.xml.rels").unwrap();
    let zip = minimal_zip(
        &empty_rels,
        &[(orphaned_rels_id.as_str(), empty_rels.as_bytes())],
    );

    let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("empty orphaned .rels is repaired on load");
    assert!(pkg.part(&orphaned_rels_id).is_none());
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].kind, ImportWarningKind::Repair);
    assert_eq!(
        warnings[0].part.as_deref(),
        Some("word/_rels/comments.xml.rels")
    );
    validate_package_invariants(&pkg).expect("invariants valid");

    let saved = pkg.to_bytes().expect("roundtrip save");
    let (reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert!(reopen_warnings.is_empty());
    assert!(reopened.part(&orphaned_rels_id).is_none());
}

#[test]
fn nonempty_orphaned_comments_rels_part_drops_part_and_relationships() {
    use crate::validate_package_invariants;

    let empty_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
    let orphan_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/missing.png"/></Relationships>"#
    );
    let orphaned_rels_id = PartId::new("word/_rels/comments.xml.rels").unwrap();
    let missing_owner = PartId::new("word/comments.xml").unwrap();
    let zip = minimal_zip(
        &empty_rels,
        &[(orphaned_rels_id.as_str(), orphan_rels.as_bytes())],
    );

    let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("non-empty orphaned .rels is repaired on load");
    assert!(pkg.part(&orphaned_rels_id).is_none());
    assert!(
        pkg.relationships()
            .for_owner(Some(&missing_owner))
            .is_empty()
    );
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].kind, ImportWarningKind::Repair);
    validate_package_invariants(&pkg).expect("invariants valid");
}

#[test]
fn internal_backslash_rel_target_resolves_and_roundtrips() {
    use crate::opc::REL_TYPE_IMAGE;
    use crate::validate_package_invariants;

    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media\image1.png"/></Relationships>"#
    );
    let zip = minimal_zip(&doc_rels, &[("word/media/image1.png", b"png-bytes")]);
    let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("internal backslash rel target loads");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    validate_package_invariants(&pkg).expect("invariants valid");

    let doc_id = PartId::new("word/document.xml").unwrap();
    let rel = pkg
        .relationships()
        .find_by_id(Some(&doc_id), "rId1")
        .unwrap();
    assert_eq!(rel.raw_target, "media/image1.png");
    assert_eq!(
        rel.resolved_target.as_ref().map(PartId::as_str),
        Some("word/media/image1.png")
    );

    let saved = pkg.to_bytes().expect("roundtrip save");
    let (reloaded, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert!(reopen_warnings.is_empty());
    let rel2 = reloaded
        .relationships()
        .find_by_id(Some(&doc_id), "rId1")
        .unwrap();
    assert_eq!(rel2.raw_target, "media/image1.png");
}

fn package_zip_with_doc(doc_xml: &str) -> Vec<u8> {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
    let entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
    ];
    write_zip_deterministic(&entries).unwrap()
}

#[test]
fn from_bytes_enforces_must_understand_and_preserves_ignorable_losslessly() {
    use crate::namespaces::{MC_NS, W14_NS, W16CID_NS, WPS_NS};

    // Unknown MustUnderstand returns StoreError::UnsupportedMustUnderstandNamespace.
    let unknown_zip = package_zip_with_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:unsupported" mc:MustUnderstand="ext"><w:body><w:p/></w:body></w:document>"#
    ));
    let err = OoxmlPackage::from_bytes(&unknown_zip, &ResourceLimits::DEFAULT)
        .expect_err("unknown MustUnderstand must reject package");
    assert!(matches!(
        err,
        StoreError::UnsupportedMustUnderstandNamespace {
            ref prefix,
            ref namespace,
            ..
        } if prefix == "ext" && namespace == "urn:example:unsupported"
    ));

    // Undeclared MustUnderstand returns StoreError::Xml.
    let undeclared_zip = package_zip_with_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" mc:MustUnderstand="ext"><w:body><w:p/></w:body></w:document>"#
    ));
    let err_undeclared = OoxmlPackage::from_bytes(&undeclared_zip, &ResourceLimits::DEFAULT)
        .expect_err("undeclared MustUnderstand must fail");
    assert!(matches!(err_undeclared, StoreError::Xml(_)));

    // Standard Word extension MustUnderstand + Ignorable unknown namespace passthrough loads & round-trips losslessly.
    let valid_zip = package_zip_with_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:w16cid="{W16CID_NS}" xmlns:wps="{WPS_NS}" xmlns:ext="urn:example:ignorable" mc:Ignorable="w14 w16cid ext" mc:MustUnderstand="w14 w16cid wps">
              <w:body>
                <ext:customMeta ext:flag="1"/>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice Requires="wps"><w:r><w:t>ChoiceTxt</w:t></w:r></mc:Choice>
                    <mc:Fallback><w:r><w:t>FallbackTxt</w:t></w:r></mc:Fallback>
                  </mc:AlternateContent>
                </w:p>
              </w:body>
            </w:document>"#
    ));
    let (pkg, warnings) = OoxmlPackage::from_bytes(&valid_zip, &ResourceLimits::DEFAULT)
        .expect("valid MCE package loads");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

    let saved = pkg.to_bytes().expect("save");
    let (reloaded, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reload");
    let saved_xml = String::from_utf8(
        crate::serialize_ooxml_part(reloaded.main_part()).expect("serialize main"),
    )
    .unwrap();
    assert!(saved_xml.contains("customMeta"));
    assert!(saved_xml.contains("ChoiceTxt"));
    assert!(saved_xml.contains("FallbackTxt"));
}

#[test]
fn dropping_dangling_svg_blip_relationship_removes_svg_blip_element() {
    use crate::validate_package_invariants;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/><Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="NULL"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body><w:p><w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><wp:docPr id="1" name="P"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="a"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId5"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rId6"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    let png = b"\x89PNG\r\n\x1a\n";
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/media/image1.png".to_owned(), png.as_slice()),
    ])
    .expect("zip");

    let (pkg, warnings) =
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("load pkg");
    assert!(
        warnings.iter().any(|w| w.message.contains("rId6")),
        "expected repair warning for rId6, got {warnings:?}"
    );
    validate_package_invariants(&pkg).expect("invariants valid");

    let saved_xml = String::from_utf8(
        crate::serialize_ooxml_part(pkg.main_part()).expect("serialize main"),
    )
    .expect("utf8");
    assert!(!saved_xml.contains("svgBlip"), "stale svgBlip left in {saved_xml}");
    assert!(!saved_xml.contains("rId6"), "stale rId6 left in {saved_xml}");
    assert!(
        saved_xml.contains(r#"r:embed="rId5""#),
        "valid fallback image rel rId5 lost in {saved_xml}"
    );
}
