use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W14_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::sdt::{
    ContentControlKind, ContentControlListItem, ContentControlLock, ContentControlValue,
    list_document_content_controls,
};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlElement};

fn pkg_with_settings(doc_xml: &str, settings_xml: &str) -> OoxmlPackage {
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
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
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
    let d1 = semantic_digest(pkg);
    let d2 = semantic_digest(&reopened);
    assert!(diff_semantic_digests(&d1, &d2).is_empty());
}

fn collect_fld_begins(elem: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
    if elem.kind == NodeKind::FldChar && elem.wml_attr("fldCharType") == Some("begin") {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_fld_begins(ce, out);
        }
    }
}

fn pkg_with_custom_xml(doc_xml: &str, custom_xml: &str, store_item_id: &str) -> OoxmlPackage {
    use crate::namespaces::{DS_NS, W15_NS};
    use crate::opc::{
        CONTENT_TYPE_CUSTOM_XML_PROPS, CONTENT_TYPE_XML, REL_TYPE_CUSTOM_XML,
        REL_TYPE_CUSTOM_XML_PROPS,
    };
    let _ = W15_NS;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/customXml/item1.xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/customXml/itemProps1.xml" ContentType="{CONTENT_TYPE_CUSTOM_XML_PROPS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_CUSTOM_XML}" Target="../customXml/item1.xml"/></Relationships>"#
    );
    let item_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_CUSTOM_XML_PROPS}" Target="itemProps1.xml"/></Relationships>"#
    );
    let props_xml = format!(
        r#"<ds:datastoreItem xmlns:ds="{DS_NS}" ds:itemID="{store_item_id}"><ds:schemaRefs/></ds:datastoreItem>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("customXml/item1.xml".to_owned(), custom_xml.as_bytes()),
        (
            "customXml/_rels/item1.xml.rels".to_owned(),
            item_rels.as_bytes(),
        ),
        ("customXml/itemProps1.xml".to_owned(), props_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("build customXml zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse customXml package")
        .0
}

mod content_control_seven;
mod picture_sdt_alt;
mod sdt_legacy_form;
