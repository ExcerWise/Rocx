use rocx_contracts::{
    CustomPropertyType, DocumentCustomProperty, MAX_ZOTERO_PREF_CHUNK_CHARS, ZoteroDocumentPrefs,
    ZoteroNoteType,
};

use super::*;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, REL_TYPE_OFFICE_DOCUMENT,
    write_zip_deterministic,
};
use crate::ops::lifecycle::{LifecycleOp, apply_lifecycle_op};
use rocx_contracts::ResourceLimits;

fn minimal_package() -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hi</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

#[test]
fn zotero_prefs_xml_round_trips_and_chunks_at_255_utf16_units() {
    let long_style = format!(
        "http://www.zotero.org/styles/{}",
        "a-long-style-name-".repeat(12)
    );
    let prefs = ZoteroDocumentPrefs {
        data_version: 3,
        zotero_version: "7.0.15".to_owned(),
        session_id: "RocxSess12".to_owned(),
        style_id: long_style,
        locale: "de-DE".to_owned(),
        has_bibliography: true,
        field_type: "Field".to_owned(),
        note_type: ZoteroNoteType::Endnotes,
        automatic_journal_abbreviations: true,
    };

    let xml = serialize_zotero_document_prefs_xml(&prefs).unwrap();
    let chunks = chunk_zotero_pref_properties(&xml).unwrap();

    assert!(chunks.len() >= 2);
    for (idx, chunk) in chunks.iter().enumerate() {
        assert_eq!(chunk.name, format!("ZOTERO_PREF_{}", idx + 1));
        assert!(chunk.value.encode_utf16().count() <= MAX_ZOTERO_PREF_CHUNK_CHARS);
    }

    let reassembled: String = chunks.iter().map(|c| c.value.as_str()).collect();
    let parsed = parse_zotero_document_prefs_xml(&reassembled).unwrap();

    assert_eq!(parsed, prefs);
}

#[test]
fn chunking_handles_surrogate_pairs_without_splitting() {
    let xml = format!("{}😀{}", "a".repeat(254), "b".repeat(10));
    let chunks = chunk_zotero_pref_properties(&xml).unwrap();

    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].value.encode_utf16().count(), 254);
    assert!(chunks[1].value.starts_with('😀'));
}

#[test]
fn apply_set_zotero_document_prefs_preserves_other_custom_props() {
    let mut pkg = minimal_package();
    let custom_keep = DocumentCustomProperty {
        name: "ProjectCode".to_owned(),
        prop_type: CustomPropertyType::Text,
        value: "PRJ-99".to_owned(),
    };

    apply_lifecycle_op(
        &mut pkg,
        &LifecycleOp::SetCustomProperties(vec![custom_keep.clone()]),
    )
    .unwrap();

    let prefs = ZoteroDocumentPrefs {
        session_id: "S1".to_owned(),
        style_id: "http://www.zotero.org/styles/ieee".to_owned(),
        has_bibliography: true,
        ..ZoteroDocumentPrefs::default()
    };

    apply_lifecycle_op(
        &mut pkg,
        &LifecycleOp::SetZoteroDocumentPrefs(Some(prefs.clone())),
    )
    .unwrap();

    assert_eq!(read_zotero_document_prefs(&pkg), Some(prefs));
    assert!(count_zotero_pref_properties(&pkg) >= 1);
    assert!(read_custom_properties(&pkg).contains(&custom_keep));

    apply_lifecycle_op(&mut pkg, &LifecycleOp::SetZoteroDocumentPrefs(None)).unwrap();

    assert_eq!(read_zotero_document_prefs(&pkg), None);
    assert_eq!(count_zotero_pref_properties(&pkg), 0);
    assert_eq!(read_custom_properties(&pkg), vec![custom_keep]);
}

#[test]
fn rejects_malformed_or_missing_root_prefs_xml() {
    assert!(parse_zotero_document_prefs_xml("<other/>").is_err());
    assert!(parse_zotero_document_prefs_xml("<data><broken").is_err());
    assert!(!is_zotero_pref_property_name("ZOTERO_PREF_0"));
    assert!(!is_zotero_pref_property_name("ZOTERO_PREF_abc"));
    assert!(!is_zotero_pref_property_name("CustomProp"));
    assert!(is_zotero_pref_property_name("ZOTERO_PREF_12"));
}
