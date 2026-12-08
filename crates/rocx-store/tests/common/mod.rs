#![allow(dead_code)]

use rocx_contracts::{ImportWarningKind, NodeId, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    CONTENT_TYPE_TEMPLATE_MAIN, NodeKind, OoxmlElement, OoxmlPackage, OoxmlPart,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, canonical_ooxml_fingerprint,
    canonical_ooxml_hash, diff_semantic_digests, semantic_digest, write_zip_deterministic,
};

pub const WML_NS: &str = rocx_store::WML_NS;
pub const OPC_CT_NS: &str = rocx_store::OPC_CONTENT_TYPES_NS;
pub const OPC_RELS_NS: &str = rocx_store::OPC_RELS_NS;
pub const RELS_NS: &str = rocx_store::RELS_NS;
pub const W14_NS: &str = rocx_store::W14_NS;
pub const W15_NS: &str = rocx_store::W15_NS;
pub const WP_NS: &str = rocx_store::WP_NS;
pub const DRAWINGML_NS: &str = rocx_store::DRAWINGML_NS;
pub const PIC_NS: &str = rocx_store::PIC_NS;
pub const OMML_NS: &str = rocx_store::OMML_NS;
pub const VML_NS: &str = rocx_store::VML_NS;

pub const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

pub const TINY_SVG_BYTES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="blue"/></svg>"#;

/// Verifies all six D9 round-trip losslessness and determinism invariants on `pkg`.
pub fn assert_d9_round_trip(pkg: &OoxmlPackage) -> OoxmlPackage {
    let bytes = pkg.to_bytes().expect("save package to bytes");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen saved package");

    let fatal_warning = warnings.iter().find(|w| {
        matches!(
            w.kind,
            ImportWarningKind::UnreadablePart | ImportWarningKind::Truncated
        )
    });
    assert!(
        fatal_warning.is_none(),
        "unexpected UnreadablePart/Truncated warning: {fatal_warning:?}"
    );

    assert_eq!(pkg.package_kind(), reopened.package_kind());
    assert_eq!(
        pkg.parts().keys().collect::<Vec<_>>(),
        reopened.parts().keys().collect::<Vec<_>>(),
        "modeled XML part key set changed across round-trip"
    );

    for (part_id, part) in pkg.parts() {
        let reopened_part = reopened
            .part(part_id)
            .expect("reopened package missing modeled XML part");
        assert_eq!(
            canonical_ooxml_hash(part),
            canonical_ooxml_hash(reopened_part),
            "canonical_ooxml_hash mismatch for {}",
            part_id.as_str()
        );
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part),
            "canonical_ooxml_fingerprint mismatch for {}",
            part_id.as_str()
        );
    }

    let digest_diffs = diff_semantic_digests(&semantic_digest(pkg), &semantic_digest(&reopened));
    assert!(
        digest_diffs.is_empty(),
        "semantic digest diffs across round-trip: {digest_diffs:?}"
    );

    assert_eq!(
        pkg.raw_parts().keys().collect::<Vec<_>>(),
        reopened.raw_parts().keys().collect::<Vec<_>>(),
        "raw part key set changed across round-trip"
    );
    for (part_id, raw_bytes) in pkg.raw_parts() {
        let reopened_bytes = reopened
            .raw_part(part_id)
            .expect("reopened package missing raw part");
        assert_eq!(
            raw_bytes.as_slice(),
            reopened_bytes,
            "raw part bytes drifted for {}",
            part_id.as_str()
        );
    }

    let bytes2 = reopened.to_bytes().expect("deterministic second save");
    assert_eq!(bytes2, bytes, "second save ZIP bytes must be deterministic");

    reopened
}

pub fn build_zip_from_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let owned: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(name, data)| ((*name).to_owned(), *data))
        .collect();
    write_zip_deterministic(&owned).expect("write deterministic zip")
}

pub fn default_styles_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="character" w:styleId="HighlightStyle"><w:name w:val="HighlightStyle"/><w:rPr><w:color w:val="1F4E79"/></w:rPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style></w:styles>"#
    )
}

pub fn default_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    )
}

pub fn build_standard_docx_bytes(
    doc_xml: &str,
    styles_xml: Option<&str>,
    settings_xml: Option<&str>,
    extra_overrides: &[(&str, &str)],
    extra_doc_rels: &[(&str, &str, &str, bool)],
    extra_entries: &[(&str, &[u8])],
) -> Vec<u8> {
    build_package_bytes(
        CONTENT_TYPE_DOCUMENT_MAIN,
        doc_xml,
        styles_xml,
        settings_xml,
        extra_overrides,
        extra_doc_rels,
        extra_entries,
    )
}

pub fn build_standard_dotx_bytes(doc_xml: &str) -> Vec<u8> {
    build_package_bytes(
        CONTENT_TYPE_TEMPLATE_MAIN,
        doc_xml,
        None,
        None,
        &[],
        &[],
        &[],
    )
}

fn build_package_bytes(
    main_ct: &str,
    doc_xml: &str,
    styles_xml: Option<&str>,
    settings_xml: Option<&str>,
    extra_overrides: &[(&str, &str)],
    extra_doc_rels: &[(&str, &str, &str, bool)],
    extra_entries: &[(&str, &[u8])],
) -> Vec<u8> {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CT_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Default Extension="bin" ContentType="application/octet-stream"/><Override PartName="/word/document.xml" ContentType="{main_ct}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    for (part_name, content_type) in extra_overrides {
        ct.push_str(&format!(
            r#"<Override PartName="{part_name}" ContentType="{content_type}"/>"#
        ));
    }
    ct.push_str("</Types>");

    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );

    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    for (id, rel_type, target, external) in extra_doc_rels {
        if *external {
            doc_rels.push_str(&format!(
                r#"<Relationship Id="{id}" Type="{rel_type}" Target="{target}" TargetMode="External"/>"#
            ));
        } else {
            doc_rels.push_str(&format!(
                r#"<Relationship Id="{id}" Type="{rel_type}" Target="{target}"/>"#
            ));
        }
    }
    doc_rels.push_str("</Relationships>");

    let styles = styles_xml
        .map(str::to_owned)
        .unwrap_or_else(default_styles_xml);
    let settings = settings_xml
        .map(str::to_owned)
        .unwrap_or_else(default_settings_xml);

    let mut owned: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles.into_bytes()),
        ("word/settings.xml".to_owned(), settings.into_bytes()),
    ];
    for (name, bytes) in extra_entries {
        owned.push(((*name).to_owned(), bytes.to_vec()));
    }

    let borrowed: Vec<(String, &[u8])> = owned
        .iter()
        .map(|(name, bytes)| (name.clone(), bytes.as_slice()))
        .collect();
    write_zip_deterministic(&borrowed).expect("write package zip")
}

pub fn open_docx(
    doc_xml: &str,
    styles_xml: Option<&str>,
    settings_xml: Option<&str>,
) -> OoxmlPackage {
    let bytes = build_standard_docx_bytes(doc_xml, styles_xml, settings_xml, &[], &[], &[]);
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open synthetic docx")
        .0
}

pub fn find_elements_by_kind(part: &OoxmlPart, kind: NodeKind) -> Vec<NodeId> {
    fn walk(elem: &OoxmlElement, kind: NodeKind, out: &mut Vec<NodeId>) {
        if elem.kind == kind {
            out.push(elem.id);
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, kind, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&part.root, kind, &mut out);
    out
}

pub fn find_wml_elements<'a>(elem: &'a OoxmlElement, local: &str, out: &mut Vec<&'a OoxmlElement>) {
    if elem.is_wml(local) {
        out.push(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            find_wml_elements(ce, local, out);
        }
    }
}

pub fn find_element_ref(elem: &OoxmlElement, id: NodeId) -> Option<&OoxmlElement> {
    if elem.id == id {
        return Some(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_element_ref(ce, id)
        {
            return Some(found);
        }
    }
    None
}
