use std::sync::Arc;

use super::{
    DRAWINGML_NS, MC_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, PIC_NS, PrefixTag, RELS_NS,
    ROCX_EXT_NS, VML_NS, W14_NS, W14_RPR_TYPOGRAPHY_SEQUENCE, W15_NS, WML_NS, WP_NS, WPS_NS,
    XML_NS, XMLNS_NS, XSI_NS, XmlNamespace, property_order_rank,
};

#[test]
fn resolves_standard_namespaces_and_prefixes() {
    for uri in [
        WML_NS,
        XML_NS,
        XMLNS_NS,
        MC_NS,
        XSI_NS,
        W14_NS,
        W15_NS,
        DRAWINGML_NS,
        WP_NS,
        PIC_NS,
        RELS_NS,
        WPS_NS,
        VML_NS,
        OMML_NS,
        OPC_RELS_NS,
        OPC_CONTENT_TYPES_NS,
    ] {
        let ns = XmlNamespace::from_uri(uri);
        assert_eq!(ns.as_str(), uri);
        assert_eq!(ns.to_string(), uri);
    }

    assert_eq!(XmlNamespace::from_uri(""), XmlNamespace::None);
    assert_eq!(XmlNamespace::from_uri("").as_str(), "");
    let custom = XmlNamespace::from_uri("urn:example:custom");
    assert_eq!(custom.as_str(), "urn:example:custom");

    assert_eq!(PrefixTag::from_prefix(None), (PrefixTag::None, None));
    assert_eq!(PrefixTag::from_prefix(Some("")), (PrefixTag::None, None));
    assert_eq!(PrefixTag::from_prefix(Some("w")), (PrefixTag::W, None));
    assert_eq!(PrefixTag::W.as_str(), Some("w"));
    assert_eq!(PrefixTag::None.as_str(), None);
    assert_eq!(PrefixTag::Custom.as_str(), None);
    assert_eq!(
        PrefixTag::from_prefix(Some("custom")),
        (PrefixTag::Custom, Some(Arc::from("custom")))
    );

    let json = serde_json::to_string(&custom).expect("serialize");
    let back: XmlNamespace = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, custom);
}

#[test]
#[cfg(target_pointer_width = "64")]
fn xml_namespace_and_prefix_tag_stay_within_size_budget() {
    assert!(std::mem::size_of::<XmlNamespace>() <= 16);
    assert_eq!(std::mem::size_of::<PrefixTag>(), 1);
}

#[test]
fn resolves_ecma376_property_order_ranks() {
    assert!(
        property_order_rank("pPr", &XmlNamespace::Wml, "pStyle")
            < property_order_rank("pPr", &XmlNamespace::Wml, "jc")
    );
    assert!(
        property_order_rank("pPr", &XmlNamespace::Wml, "rPr")
            < property_order_rank("pPr", &XmlNamespace::Wml, "sectPr")
    );
    assert!(
        property_order_rank("pPr", &XmlNamespace::Wml, "sectPr")
            < property_order_rank("pPr", &XmlNamespace::Wml, "pPrChange")
    );
    assert!(
        property_order_rank("rPr", &XmlNamespace::Wml, "ins")
            < property_order_rank("rPr", &XmlNamespace::Wml, "b")
    );
    assert!(
        property_order_rank("rPr", &XmlNamespace::Wml, "oMath")
            < property_order_rank("rPr", &XmlNamespace::Wml, "rPrChange")
    );
    // Unmodeled non-WML extensions stay unranked (`None`).
    assert_eq!(
        property_order_rank("rPr", &XmlNamespace::W15, "unknownExt"),
        None
    );
    assert_eq!(
        property_order_rank("rPr", &XmlNamespace::W14, "unmodeled"),
        None
    );
    assert_eq!(
        property_order_rank("unknown", &XmlNamespace::Wml, "b"),
        None
    );

    assert_eq!(ROCX_EXT_NS, "https://github.com/Hefaistos68/rocx");
    let omath_rank = property_order_rank("rPr", &XmlNamespace::Wml, "oMath").unwrap();
    let rpr_change_rank = property_order_rank("rPr", &XmlNamespace::Wml, "rPrChange").unwrap();
    let w14_ranks: Vec<usize> = W14_RPR_TYPOGRAPHY_SEQUENCE
        .iter()
        .map(|name| property_order_rank("rPr", &XmlNamespace::W14, name).unwrap())
        .collect();
    assert_eq!(w14_ranks.len(), 12);
    assert!(w14_ranks.windows(2).all(|w| w[0] < w[1]));
    assert!(omath_rank < w14_ranks[0]);
    assert!(w14_ranks[w14_ranks.len() - 1] < rpr_change_rank);
    assert!(
        property_order_rank("rPr", &XmlNamespace::W14, "textOutline").unwrap()
            < property_order_rank("rPr", &XmlNamespace::W14, "ligatures").unwrap()
    );

    for container in ["tblCellMar", "tcMar", "tblBorders", "tcBorders"] {
        assert!(
            property_order_rank(container, &XmlNamespace::Wml, "top").unwrap()
                < property_order_rank(container, &XmlNamespace::Wml, "left").unwrap()
        );
        assert!(
            property_order_rank(container, &XmlNamespace::Wml, "start").unwrap()
                < property_order_rank(container, &XmlNamespace::Wml, "bottom").unwrap()
        );
        assert!(
            property_order_rank(container, &XmlNamespace::Wml, "right").unwrap()
                < property_order_rank(container, &XmlNamespace::Wml, "end").unwrap()
        );
    }
    assert!(
        property_order_rank("tblBorders", &XmlNamespace::Wml, "insideH").unwrap()
            < property_order_rank("tblBorders", &XmlNamespace::Wml, "insideV").unwrap()
    );
    assert!(
        property_order_rank("tcBorders", &XmlNamespace::Wml, "tl2br").unwrap()
            < property_order_rank("tcBorders", &XmlNamespace::Wml, "tr2bl").unwrap()
    );
}

#[test]
fn maps_strict_ooxml_namespaces_to_transitional() {
    use super::transitional_namespace_uri;

    assert_eq!(
        transitional_namespace_uri("http://purl.oclc.org/ooxml/wordprocessingml/main"),
        Some(WML_NS)
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/wordprocessingml/main"),
        XmlNamespace::Wml
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/relationships"),
        XmlNamespace::Rels
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/math"),
        XmlNamespace::Omml
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/main"),
        XmlNamespace::DrawingMl
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing"),
        XmlNamespace::Wp
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/picture"),
        XmlNamespace::Pic
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/diagram"),
        XmlNamespace::from_uri(super::DGM_NS)
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/extendedProperties"),
        XmlNamespace::from_uri(super::APP_PROPS_NS)
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/bibliography"),
        XmlNamespace::from_uri(super::BIB_NS)
    );
    assert_eq!(
        XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/customXml"),
        XmlNamespace::from_uri(super::DS_NS)
    );
    assert_eq!(transitional_namespace_uri(WML_NS), None);
    assert_eq!(transitional_namespace_uri("urn:example:custom"), None);
}

#[test]
fn maps_transitional_namespaces_to_strict_and_detects_strict_uris() {
    use super::{
        MC_NS, OoxmlConformance, STRICT_TO_TRANSITIONAL_NS, TRANSITIONAL_TO_STRICT_NS,
        is_strict_namespace_uri, namespace_uri_for_conformance, strict_namespace_uri,
        transitional_namespace_uri,
    };

    assert_eq!(
        STRICT_TO_TRANSITIONAL_NS.len(),
        TRANSITIONAL_TO_STRICT_NS.len()
    );
    for &(strict, transitional) in STRICT_TO_TRANSITIONAL_NS {
        assert_eq!(transitional_namespace_uri(strict), Some(transitional));
        assert_eq!(strict_namespace_uri(transitional), Some(strict));
        assert!(is_strict_namespace_uri(strict));
        assert!(!is_strict_namespace_uri(transitional));
        assert_eq!(
            namespace_uri_for_conformance(transitional, OoxmlConformance::Strict),
            strict
        );
        assert_eq!(
            namespace_uri_for_conformance(strict, OoxmlConformance::Transitional),
            transitional
        );
    }

    // Part 3 MCE and MS extensions keep identical URIs across Strict and Transitional.
    assert_eq!(strict_namespace_uri(MC_NS), None);
    assert_eq!(
        namespace_uri_for_conformance(MC_NS, OoxmlConformance::Strict),
        MC_NS
    );
    assert_eq!(
        namespace_uri_for_conformance(W14_NS, OoxmlConformance::Strict),
        W14_NS
    );
    assert!(is_strict_namespace_uri(
        "http://purl.oclc.org/ooxml/spreadsheetml/main"
    ));
    assert!(!is_strict_namespace_uri("urn:example:custom"));
    assert_eq!(OoxmlConformance::default(), OoxmlConformance::Transitional);
}
