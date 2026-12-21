use rocx_contracts::{PartId, ResourceLimits};

use super::serialize_ooxml_part;
use crate::errors::{StoreError, WarningCollector};
use crate::namespaces::{MC_NS, W14_NS, WML_NS, XSI_NS};
use crate::oracle::canonical_ooxml_fingerprint;
use crate::tree::{OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText, build_ooxml_part};
use crate::xml::read_xml_bounded;

#[test]
fn serializes_controlled_prefixes_mc_qnames_xml_space_and_property_order() {
    let xml = format!(
        r#"<wml:document xmlns:wml="{WML_NS}" xmlns:m="{MC_NS}" xmlns:ext="{W14_NS}" xmlns:xi="{XSI_NS}" m:Ignorable="ext">
                <wml:body>
                    <wml:p>
                        <wml:pPr><wml:jc wml:val="center"/><wml:pStyle wml:val="Heading1"/></wml:pPr>
                        <wml:r><wml:t>  padded  </wml:t></wml:r>
                        <wml:r><wml:t xml:space="preserve">  kept  </wml:t></wml:r>
                        <wml:r><wml:t xml:space="preserve">tab	inside</wml:t></wml:r>
                        <wml:custom m:ProcessContent="ext:foo wml:bar" xi:type="ext:MyType"/>
                    </wml:p>
                </wml:body>
            </wml:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw xml");
    let mut warnings = WarningCollector::new(32);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .unwrap();

    let bytes = serialize_ooxml_part(&part).expect("serialize");
    let s = std::str::from_utf8(&bytes).expect("utf8");
    assert!(s.starts_with(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#));
    assert!(s.contains("<w:document"));
    assert!(s.contains(r#"mc:Ignorable="w14""#));
    assert!(s.contains(r#"mc:ProcessContent="w14:foo w:bar""#));
    assert!(s.contains(r#"xsi:type="w14:MyType""#));
    assert!(s.contains(r#"<w:t>padded</w:t>"#));
    assert!(s.contains(r#"<w:t xml:space="preserve">  kept  </w:t>"#));
    assert!(s.contains(r#"<w:t xml:space="preserve">tab	inside</w:t>"#));

    // Property order: pStyle precedes jc inside pPr.
    let style_pos = s.find("<w:pStyle").unwrap();
    let jc_pos = s.find("<w:jc").unwrap();
    assert!(style_pos < jc_pos);

    // Reopen and verify exact fingerprint match.
    let raw2 = read_xml_bounded(&bytes, &ResourceLimits::DEFAULT).expect("reopen xml");
    let part2 = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw2,
        &mut warnings,
    )
    .unwrap();
    assert_eq!(
        canonical_ooxml_fingerprint(&part),
        canonical_ooxml_fingerprint(&part2)
    );
}

#[test]
fn fails_closed_on_invalid_xml_chars_or_names() {
    use std::sync::Arc;

    use rocx_contracts::NodeId;

    use crate::namespaces::{PrefixTag, XmlNamespace};
    use crate::tree::NodeKind;

    let bad_text_part = OoxmlPart {
        part_id: PartId::new("word/document.xml").unwrap(),
        content_type: "application/xml".to_owned(),
        root: Arc::new(OoxmlElement {
            id: NodeId(1),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::None,
            namespace: XmlNamespace::None,
            local_name: Arc::from("root"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([OoxmlNode::Text(Arc::new(OoxmlText {
                id: NodeId(2),
                value: Box::from("bad\x00char"),
            }))]),
        }),
    };
    assert!(matches!(
        serialize_ooxml_part(&bad_text_part),
        Err(StoreError::InvalidXmlText(_))
    ));
}

#[test]
fn vml_attribute_order_preserved_with_roundtrip_fingerprint() {
    let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:v="urn:schemas-microsoft-com:vml"><w:body><w:p><w:r><w:pict><v:line id="_x0000_s1" style="position:absolute;left:0" from="204pt,13pt" to="204pt,38pt"/></w:pict></w:r></w:p></w:body></w:document>"#;
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw xml");
    let mut warnings = WarningCollector::new(32);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .unwrap();

    let bytes = serialize_ooxml_part(&part).expect("serialize");
    let s = std::str::from_utf8(&bytes).expect("utf8");
    let style_pos = s.find(r#"style="position:absolute;left:0""#).unwrap();
    let from_pos = s.find(r#"from="204pt,13pt""#).unwrap();
    let to_pos = s.find(r#"to="204pt,38pt""#).unwrap();
    assert!(style_pos < from_pos && from_pos < to_pos);

    let raw2 = read_xml_bounded(&bytes, &ResourceLimits::DEFAULT).expect("reopen xml");
    let part2 = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw2,
        &mut warnings,
    )
    .unwrap();
    assert_eq!(
        canonical_ooxml_fingerprint(&part),
        canonical_ooxml_fingerprint(&part2)
    );
}

#[test]
fn duplicate_attribute_rejected_and_authored_attribute_order_preserved() {
    use std::sync::Arc;

    use rocx_contracts::NodeId;

    use crate::namespaces::{PrefixTag, XmlNamespace};
    use crate::tree::{NodeKind, OoxmlAttribute};

    let dup_vml = OoxmlPart {
        part_id: PartId::new("word/document.xml").unwrap(),
        content_type: "application/xml".to_owned(),
        root: Arc::new(OoxmlElement {
            id: NodeId(1),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::V,
            namespace: XmlNamespace::Vml,
            local_name: Arc::from("line"),
            meta: None,
            attributes: Box::new([
                OoxmlAttribute {
                    namespace: XmlNamespace::None,
                    local_name: Arc::from("from"),
                    prefix: None,
                    value: Box::from("0,0"),
                },
                OoxmlAttribute {
                    namespace: XmlNamespace::None,
                    local_name: Arc::from("from"),
                    prefix: None,
                    value: Box::from("10,10"),
                },
            ]),
            children: Box::new([]),
        }),
    };
    assert!(matches!(
        serialize_ooxml_part(&dup_vml),
        Err(StoreError::Xml(_))
    ));

    let non_vml_xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p w:rsidP="001" w:rsidR="002" w:rsidRDefault="003"><w:pPr><w:ind w:firstLineChars="200" w:firstLine="420"/></w:pPr><w:r><w:rPr><w:rFonts w:hAnsi="Arial" w:eastAsia="SimSun" w:ascii="Arial"/></w:rPr><w:t>hi</w:t></w:r></w:p></w:body></w:document>"#;
    let raw = read_xml_bounded(non_vml_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw xml");
    let mut warnings = WarningCollector::new(32);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .unwrap();
    let bytes = serialize_ooxml_part(&part).expect("serialize");
    let s = std::str::from_utf8(&bytes).expect("utf8");
    let hansi_pos = s.find(r#"w:hAnsi="Arial""#).unwrap();
    let east_pos = s.find(r#"w:eastAsia="SimSun""#).unwrap();
    let ascii_pos = s.find(r#"w:ascii="Arial""#).unwrap();
    assert!(hansi_pos < east_pos && east_pos < ascii_pos);
    let flc_pos = s.find(r#"w:firstLineChars="200""#).unwrap();
    let fl_pos = s.find(r#"w:firstLine="420""#).unwrap();
    assert!(flc_pos < fl_pos);

    // ChartEx `<cx:lvl ptCount="5" formatCode="General">` must keep `ptCount` before `formatCode`.
    let chart_ex_xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex"><cx:chartData><cx:data id="0"><cx:numDim type="size"><cx:lvl ptCount="5" formatCode="General"/></cx:numDim></cx:data></cx:chartData></cx:chartSpace>"#;
    let raw_cx = read_xml_bounded(chart_ex_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("cx");
    let part_cx = build_ooxml_part(
        PartId::new("word/charts/chartEx1.xml").unwrap(),
        "application/xml",
        &raw_cx,
        &mut warnings,
    )
    .unwrap();
    let bytes_cx = serialize_ooxml_part(&part_cx).expect("serialize cx");
    let s_cx = std::str::from_utf8(&bytes_cx).expect("utf8 cx");
    let pt_pos = s_cx.find(r#"ptCount="5""#).unwrap();
    let fmt_pos = s_cx.find(r#"formatCode="General""#).unwrap();
    assert!(
        pt_pos < fmt_pos,
        "ChartEx cx:lvl must preserve ptCount before formatCode: {s_cx}"
    );
}

#[test]
fn strict_iso8601_date_normalization_covers_valid_and_invalid_inputs() {
    use super::normalize_iso8601_datetime;

    assert_eq!(
        normalize_iso8601_datetime("2026-03-15").as_deref(),
        Some("2026-03-15T00:00:00Z")
    );
    assert_eq!(
        normalize_iso8601_datetime("2026-03-15 14:05:09").as_deref(),
        Some("2026-03-15T14:05:09Z")
    );
    assert_eq!(
        normalize_iso8601_datetime("2026-03-15t08:30z").as_deref(),
        Some("2026-03-15T08:30:00Z")
    );
    assert_eq!(
        normalize_iso8601_datetime("2024-02-29T12:00:00.250+0200").as_deref(),
        Some("2024-02-29T12:00:00.250+02:00")
    );
    assert_eq!(normalize_iso8601_datetime("2025-02-29"), None);
    assert_eq!(normalize_iso8601_datetime("not-a-date"), None);
    for multibyte in [
        "2026-03-€a",
        "2026-03-15T12:€",
        "2026-03-15T12:34:€",
        "2026-03-15T12:30:00+€a",
        "2026-€-15",
        "€2026-03-15",
    ] {
        assert_eq!(normalize_iso8601_datetime(multibyte), None, "{multibyte}");
    }
}

#[test]
fn strict_serialization_maps_uris_normalizes_dates_and_drops_legacy_attrs_with_warnings() {
    use rocx_contracts::ImportWarningKind;

    use super::serialize_ooxml_part_with_conformance;
    use crate::namespaces::OoxmlConformance;

    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" mc:Ignorable="w14">
                <w:body>
                    <w:tbl>
                        <w:tblPr>
                            <w:tblLook w:val="04A0"/>
                        </w:tblPr>
                        <w:tr>
                            <w:trPr><w:cnfStyle w:val="100000001000"/></w:trPr>
                            <w:tc><w:p>
                                <w:ins w:id="1" w:author="Alice" w:date="2026-03-15 09:30:00">
                                    <w:r><w:t>Added</w:t></w:r>
                                </w:ins>
                                <w:sdt>
                                    <w:sdtPr><w:date w:fullDate="2026-04-01"/></w:sdtPr>
                                    <w:sdtContent><w:p/></w:sdtContent>
                                </w:sdt>
                            </w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw xml");
    let mut parse_warnings = WarningCollector::new(32);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut parse_warnings,
    )
    .unwrap();

    let (bytes, warnings) = serialize_ooxml_part_with_conformance(&part, OoxmlConformance::Strict)
        .expect("strict serialize");
    let s = std::str::from_utf8(&bytes).expect("utf8");
    assert!(s.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
    assert!(s.contains("http://purl.oclc.org/ooxml/officeDocument/relationships"));
    assert!(s.contains(MC_NS));
    assert!(s.contains(W14_NS));
    assert!(s.contains(r#"w:conformance="strict""#));
    assert!(s.contains(r#"w:date="2026-03-15T09:30:00Z""#));
    assert!(s.contains(r#"w:fullDate="2026-04-01T00:00:00Z""#));
    assert!(!s.contains(r#"w:val="04A0""#));
    assert!(!s.contains(r#"w:val="100000001000""#));
    assert!(s.contains(r#"w:firstRow="1""#));
    assert!(s.contains(r#"w:noVBand="1""#));
    assert!(s.contains(r#"w:firstRowLastColumn="1""#));
    assert_eq!(warnings.len(), 2);
    assert!(warnings.iter().all(|w| w.kind == ImportWarningKind::Loss));
}

#[test]
fn strict_serialization_handles_default_wml_namespace_and_core_props_dates() {
    use super::serialize_ooxml_part_with_conformance;
    use crate::namespaces::{DCTERMS_NS, OoxmlConformance};

    let mut parse_warnings = WarningCollector::new(32);
    let default_ns_xml = format!(r#"<document xmlns="{WML_NS}"><body/></document>"#);
    let default_raw =
        read_xml_bounded(default_ns_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let default_part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &default_raw,
        &mut parse_warnings,
    )
    .unwrap();
    let (default_bytes, default_warnings) =
        serialize_ooxml_part_with_conformance(&default_part, OoxmlConformance::Strict).unwrap();
    assert!(default_warnings.is_empty());
    let default_str = std::str::from_utf8(&default_bytes).unwrap();
    assert!(default_str.contains(r#"xmlns="http://purl.oclc.org/ooxml/wordprocessingml/main""#));
    assert!(default_str.contains(r#"xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main""#));
    assert!(default_str.contains(r#"w:conformance="strict""#));

    let core_xml = format!(
        r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}"><dcterms:created xsi:type="dcterms:W3CDTF">2026-05-01 10:15:00</dcterms:created></cp:coreProperties>"#
    );
    let core_raw = read_xml_bounded(core_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let core_part = build_ooxml_part(
        PartId::new("docProps/core.xml").unwrap(),
        "application/xml",
        &core_raw,
        &mut parse_warnings,
    )
    .unwrap();
    let (core_bytes, core_warnings) =
        serialize_ooxml_part_with_conformance(&core_part, OoxmlConformance::Strict).unwrap();
    assert!(core_warnings.is_empty());
    let core_str = std::str::from_utf8(&core_bytes).unwrap();
    assert!(core_str.contains(">2026-05-01T10:15:00Z</dcterms:created>"));
}

#[test]
fn strict_serialization_drops_legacy_protection_attrs_and_warns_on_invalid_dates() {
    use rocx_contracts::ImportWarningKind;

    use super::serialize_ooxml_part_with_conformance;
    use crate::namespaces::{CUSTOM_PROPS_NS, OoxmlConformance, VT_NS};

    let mut parse_warnings = WarningCollector::new(32);
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1" w:algorithmName="SHA-512" w:hashValue="xyz" w:cryptAlgorithmClass="hash" w:salt="123"/></w:settings>"#
    );
    let settings_raw = read_xml_bounded(settings_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let settings_part = build_ooxml_part(
        PartId::new("word/settings.xml").unwrap(),
        "application/xml",
        &settings_raw,
        &mut parse_warnings,
    )
    .unwrap();
    let (settings_bytes, settings_warnings) =
        serialize_ooxml_part_with_conformance(&settings_part, OoxmlConformance::Strict).unwrap();
    let settings_str = std::str::from_utf8(&settings_bytes).unwrap();
    assert!(settings_str.contains(r#"w:algorithmName="SHA-512""#));
    assert!(settings_str.contains(r#"w:hashValue="xyz""#));
    assert!(!settings_str.contains("cryptAlgorithmClass"));
    assert!(!settings_str.contains("w:salt="));
    assert_eq!(settings_warnings.len(), 2);
    assert!(
        settings_warnings
            .iter()
            .all(|w| w.kind == ImportWarningKind::Loss)
    );

    let bad_date_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:ins w:id="1" w:date="not-a-date"/><w:ins w:id="2" w:date="2026-03-€a"/></w:p></w:body></w:document>"#
    );
    let bad_raw = read_xml_bounded(bad_date_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let bad_part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &bad_raw,
        &mut parse_warnings,
    )
    .unwrap();
    let (bad_bytes, bad_warnings) =
        serialize_ooxml_part_with_conformance(&bad_part, OoxmlConformance::Strict).unwrap();
    let bad_str = std::str::from_utf8(&bad_bytes).unwrap();
    assert!(bad_str.contains(r#"w:date="not-a-date""#));
    assert!(bad_str.contains(r#"w:date="2026-03-€a""#));
    assert_eq!(bad_warnings.len(), 2);
    assert!(bad_warnings.iter().all(|w| w.message.contains("ISO 8601")));

    let custom_xml = format!(
        r#"<Properties xmlns="{CUSTOM_PROPS_NS}" xmlns:vt="{VT_NS}"><property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="2" name="ReviewedAt"><vt:filetime>2026-07-04 08:00:00</vt:filetime></property></Properties>"#
    );
    let custom_raw = read_xml_bounded(custom_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let custom_part = build_ooxml_part(
        PartId::new("docProps/custom.xml").unwrap(),
        "application/xml",
        &custom_raw,
        &mut parse_warnings,
    )
    .unwrap();
    let (custom_bytes, custom_warnings) =
        serialize_ooxml_part_with_conformance(&custom_part, OoxmlConformance::Strict).unwrap();
    assert!(custom_warnings.is_empty());
    let custom_str = std::str::from_utf8(&custom_bytes).unwrap();
    assert!(custom_str.contains("http://purl.oclc.org/ooxml/officeDocument/customProperties"));
    assert!(custom_str.contains("http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes"));
    assert!(custom_str.contains(">2026-07-04T08:00:00Z</vt:filetime>"));
}
