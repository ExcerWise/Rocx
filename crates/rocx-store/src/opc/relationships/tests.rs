use std::path::Path;

use rocx_contracts::{EngineError, PartId, ResourceLimits, TemplateTargetPolicy};

use super::{
    MAX_PACKAGE_RELATIONSHIPS, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_CHART,
    REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, TargetMode, is_payload_relationship_type, parse_package_relationships,
    parse_relationships,
};
use crate::errors::{PackageInvariantCode, StoreError};

#[test]
fn exempts_attached_template_from_hyperlink_stripping_and_rejects_duplicate_ids() {
    let dup_xml = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
        </Relationships>"#;
    let doc = PartId::new("word/document.xml").unwrap();
    assert!(matches!(
        parse_relationships(Some(&doc), dup_xml, &ResourceLimits::DEFAULT),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::DuplicateRelationshipId,
            ..
        })
    ));

    let settings = PartId::new("word/settings.xml").unwrap();
    let ext_xml = format!(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"{REL_TYPE_ATTACHED_TEMPLATE}\" Target=\"file:///C:/Templates/Corp.dotx\" TargetMode=\"External\"/>\
             <Relationship Id=\"rId2\" Type=\"{REL_TYPE_HYPERLINK}\" Target=\"java&#x9;script:alert(1)\" TargetMode=\"External\"/>\
             <Relationship Id=\"rId3\" Type=\"{REL_TYPE_HYPERLINK}\" Target=\"https://example.com/a&#x9;b\" TargetMode=\"External\"/>\
             </Relationships>"
    );
    let set = parse_relationships(
        Some(&settings),
        ext_xml.as_bytes(),
        &ResourceLimits::DEFAULT,
    )
    .expect("parse external rels");
    assert_eq!(set.external_targets().len(), 3);
    assert_eq!(
        set.external_targets()[0].raw_target,
        "file:///C:/Templates/Corp.dotx"
    );
    assert_eq!(
        set.external_targets()[0].attached_template_policy(Path::new(r"C:\Templates")),
        Some(TemplateTargetPolicy::AllowAutoUpdate)
    );
    assert_eq!(set.external_targets()[1].sanitized_hyperlink, None);
    assert_eq!(
        set.external_targets()[2].sanitized_hyperlink.as_deref(),
        Some("https://example.com/ab")
    );
}

#[test]
fn resolves_internal_targets_handles_uppercase_rels_and_enforces_cap() {
    let root_rels_id = PartId::new("_rels/.RELS").unwrap();
    let root_xml = format!(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"{REL_TYPE_OFFICE_DOCUMENT}\" Target=\"word/document.xml\"/>\
             </Relationships>"
    );
    let doc_rels_id = PartId::new("word/_rels/document.xml.RELS").unwrap();
    let doc_xml = format!(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"{REL_TYPE_STYLES}\" Target=\"styles.xml\"/>\
             <Relationship Id=\"rId2\" Type=\"{REL_TYPE_IMAGE}\" Target=\"media/pic.png\"/>\
             </Relationships>"
    );
    let set = parse_package_relationships(
        [
            (&root_rels_id, root_xml.as_bytes()),
            (&doc_rels_id, doc_xml.as_bytes()),
        ],
        &ResourceLimits::DEFAULT,
    )
    .expect("parse package rels");
    assert_eq!(set.len(), 3);

    let main_rel = set.find_by_type(None, REL_TYPE_OFFICE_DOCUMENT).unwrap();
    assert_eq!(main_rel.target_mode, TargetMode::Internal);
    assert_eq!(
        main_rel.resolved_target.as_ref().map(PartId::as_str),
        Some("word/document.xml")
    );
    let doc = PartId::new("word/document.xml").unwrap();
    assert_eq!(
        set.find_by_id(Some(&doc), "rId1")
            .and_then(|r| r.resolved_target.as_ref())
            .map(PartId::as_str),
        Some("word/styles.xml")
    );
    assert!(is_payload_relationship_type(REL_TYPE_IMAGE));
    assert!(!is_payload_relationship_type(REL_TYPE_STYLES));

    let doc = PartId::new("word/document.xml").unwrap();
    let escaping = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="../../secret.xml"/>
        </Relationships>"#;
    assert!(matches!(
        parse_relationships(Some(&doc), escaping, &ResourceLimits::DEFAULT),
        Err(StoreError::BadPartName(_))
    ));

    let mut many = String::from(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for i in 0..=MAX_PACKAGE_RELATIONSHIPS {
        many.push_str(&format!(
            "<Relationship Id=\"rId{i}\" Type=\"{REL_TYPE_STYLES}\" Target=\"styles.xml\"/>"
        ));
    }
    many.push_str("</Relationships>");
    assert!(matches!(
        parse_relationships(Some(&doc), many.as_bytes(), &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}

#[test]
fn normalizes_strict_ooxml_relationship_types() {
    use super::{
        REL_TYPE_CUSTOM_PROPERTIES, REL_TYPE_EXTENDED_PROPERTIES, transitional_relationship_type,
    };

    assert_eq!(
        transitional_relationship_type(
            "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
        )
        .as_deref(),
        Some(REL_TYPE_OFFICE_DOCUMENT)
    );
    assert_eq!(
        transitional_relationship_type(
            "http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties"
        )
        .as_deref(),
        Some(REL_TYPE_EXTENDED_PROPERTIES)
    );
    assert_eq!(
        transitional_relationship_type(
            "http://purl.oclc.org/ooxml/officeDocument/relationships/customProperties"
        )
        .as_deref(),
        Some(REL_TYPE_CUSTOM_PROPERTIES)
    );
    assert_eq!(
        transitional_relationship_type(
            "http://purl.oclc.org/ooxml/officeDocument/relationships/metadata/thumbnail"
        )
        .as_deref(),
        Some("http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail")
    );
    assert_eq!(transitional_relationship_type(REL_TYPE_STYLES), None);

    let strict_rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/>
            <Relationship Id="rId2" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties" Target="docProps/app.xml"/>
        </Relationships>"#;
    let parsed = parse_relationships(None, strict_rels, &ResourceLimits::DEFAULT)
        .expect("strict rels parse");
    assert_eq!(
        parsed.find_by_id(None, "rId1").unwrap().rel_type,
        REL_TYPE_OFFICE_DOCUMENT
    );
    assert_eq!(
        parsed.find_by_id(None, "rId2").unwrap().rel_type,
        REL_TYPE_EXTENDED_PROPERTIES
    );
}

#[test]
fn chart_and_diagram_drawing_relationship_constants_match_ooxml_uris() {
    assert_eq!(
        REL_TYPE_CHART,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
    );
    assert_eq!(
        REL_TYPE_DIAGRAM_DRAWING,
        "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing"
    );
}

#[test]
fn maps_transitional_relationship_types_to_strict_and_detects_conformance() {
    use super::{
        REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_CORE_PROPERTIES, REL_TYPE_CUSTOM_PROPERTIES,
        REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
        REL_TYPE_SETTINGS, is_strict_relationship_type,
        parse_package_relationships_with_conformance, strict_relationship_type,
        transitional_relationship_type,
    };
    use crate::namespaces::OoxmlConformance;

    for (transitional, strict) in [
        (
            REL_TYPE_OFFICE_DOCUMENT,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument",
        ),
        (
            REL_TYPE_STYLES,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/styles",
        ),
        (
            REL_TYPE_SETTINGS,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/settings",
        ),
        (
            REL_TYPE_HEADER,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/header",
        ),
        (
            REL_TYPE_HYPERLINK,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/hyperlink",
        ),
        (
            REL_TYPE_IMAGE,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/image",
        ),
        (
            REL_TYPE_EXTENDED_PROPERTIES,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties",
        ),
        (
            REL_TYPE_CUSTOM_PROPERTIES,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/customProperties",
        ),
        (
            "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail",
            "http://purl.oclc.org/ooxml/officeDocument/relationships/metadata/thumbnail",
        ),
    ] {
        assert_eq!(
            strict_relationship_type(transitional).as_deref(),
            Some(strict)
        );
        assert_eq!(
            transitional_relationship_type(strict).as_deref(),
            Some(transitional)
        );
        assert!(is_strict_relationship_type(strict));
        assert!(!is_strict_relationship_type(transitional));
    }

    // OPC core-properties and MS extension rels remain unchanged across Strict/Transitional.
    assert_eq!(strict_relationship_type(REL_TYPE_CORE_PROPERTIES), None);
    assert_eq!(strict_relationship_type(REL_TYPE_COMMENTS_EXTENDED), None);

    let root_id = PartId::new("_rels/.rels").unwrap();
    let trans_xml = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let (_, trans_conf) = parse_package_relationships_with_conformance(
        [(&root_id, trans_xml.as_bytes())],
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    assert_eq!(trans_conf, OoxmlConformance::Transitional);

    let strict_xml = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let (_, strict_conf) = parse_package_relationships_with_conformance(
        [(&root_id, strict_xml.as_slice())],
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    assert_eq!(strict_conf, OoxmlConformance::Strict);
}

#[test]
fn normalizes_backslashes_in_internal_targets_only_and_keeps_hostile_rejections() {
    let doc = PartId::new("word/document.xml").unwrap();
    let rels_xml = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media\image1.png"/>
            <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="\\fileserver\share\doc.pdf" TargetMode="External"/>
        </Relationships>"#;
    let set = parse_relationships(Some(&doc), rels_xml, &ResourceLimits::DEFAULT)
        .expect("internal backslash media target opens cleanly");
    let img = set.find_by_id(Some(&doc), "rId1").unwrap();
    assert_eq!(img.raw_target, "media/image1.png");
    assert_eq!(
        img.resolved_target.as_ref().map(PartId::as_str),
        Some("word/media/image1.png")
    );
    let ext = set.find_by_id(Some(&doc), "rId2").unwrap();
    assert_eq!(ext.target_mode, TargetMode::External);
    assert_eq!(ext.raw_target, r"\\fileserver\share\doc.pdf");

    for hostile in [r"..\..\secret.xml", r"\\srv\share\a.xml", r"C:\win.ini"] {
        let xml = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="{hostile}"/></Relationships>"#
        );
        assert!(
            matches!(
                parse_relationships(Some(&doc), xml.as_bytes(), &ResourceLimits::DEFAULT),
                Err(StoreError::BadPartName(_))
            ),
            "expected reject for hostile target `{hostile}`"
        );
    }
}
