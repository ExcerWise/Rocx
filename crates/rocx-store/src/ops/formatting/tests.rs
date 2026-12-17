use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{OoxmlProperty, TreeDocOp, find_element_in_part};
use crate::package::OoxmlPackage;
use crate::store::TreeDocumentStore;
use crate::tree::OoxmlNode;

fn make_pkg(doc_xml: &str) -> OoxmlPackage {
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

fn verify_run_typography_guards(store: &mut TreeDocumentStore, p0: rocx_contracts::NodeId) {
    use rocx_contracts::{
        FontVariationCoord, MAX_VARIATION_AXES, OpenTypeFeatureSettings, OpenTypeLigatures,
    };
    assert!(matches!(
        store.transact([TreeDocOp::SetRunTypography {
            paragraph_id: p0,
            start: 0,
            end: 5,
            opentype: None,
            variations: None,
            char_scale_pct: Some(Some(601)),
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::SetRunTypography {
            paragraph_id: p0,
            start: 0,
            end: 5,
            opentype: None,
            variations: Some(vec![
                FontVariationCoord::new(*b"wght", 500.0).unwrap();
                MAX_VARIATION_AXES + 1
            ]),
            char_scale_pct: None,
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    let guarded_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:sdt>
      <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
      <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
    </w:sdt>
    <w:p><w:ins w:id="1" w:author="A"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
  </w:body>
</w:document>"#
    );
    let mut guarded = TreeDocumentStore::new(make_pkg(&guarded_xml));
    let locked_pid = guarded.index().paragraphs()[0];
    let rev_pid = guarded.index().paragraphs()[1];
    assert!(matches!(
        guarded.transact([TreeDocOp::SetRunTypography {
            paragraph_id: locked_pid,
            start: 0,
            end: 6,
            opentype: Some(OpenTypeFeatureSettings {
                ligatures: Some(OpenTypeLigatures::All),
                ..OpenTypeFeatureSettings::default()
            }),
            variations: None,
            char_scale_pct: None,
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::ContentControlLocked)
    ));
    assert!(matches!(
        guarded.transact([TreeDocOp::SetRunTypography {
            paragraph_id: rev_pid,
            start: 0,
            end: 7,
            opentype: Some(OpenTypeFeatureSettings {
                ligatures: Some(OpenTypeLigatures::Standard),
                ..OpenTypeFeatureSettings::default()
            }),
            variations: None,
            char_scale_pct: None,
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
}

mod drop_cap_split;
mod duplicate_property_names;
