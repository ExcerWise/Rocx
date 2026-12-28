use super::{
    compare_first_import_normalized, compare_roundtrip_normalized, compute_ordered_token_ratio,
    first_text_diff,
};

#[test]
fn ordered_ratio_catches_reordered_tokens_while_dice_is_high() {
    let a = "alpha beta gamma delta";
    let b = "delta gamma beta alpha";
    let cmp = compare_first_import_normalized(a, b);
    assert!((cmp.token_dice - 1.0).abs() < 1e-6);
    assert!(cmp.ordered_match_ratio < 0.5);
    assert!(!cmp.exact_match);
    assert!(cmp.first_diff_excerpt.is_some());
    assert!((compute_ordered_token_ratio(a, a) - 1.0).abs() < 1e-6);
}

#[test]
fn scanned_baseline_and_roundtrip_diff_work() {
    let scanned = compare_first_import_normalized("a", "");
    assert!(scanned.scanned_baseline);
    assert!((scanned.token_dice - 1.0).abs() < 1e-6);

    let rt_ok = compare_roundtrip_normalized("hello world", "hello world");
    assert!(rt_ok.exact_match);
    assert!(rt_ok.first_diff_excerpt.is_none());

    let rt_bad = compare_roundtrip_normalized("hello world", "hello brave world");
    assert!(!rt_bad.exact_match);
    assert!(first_text_diff("hello world", "hello brave world").is_some());
}

#[test]
fn strips_ufffc_markers_from_text_and_counts_separately() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
    };

    let make_pkg = |text: &str| {
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p></w:body></w:document>"#
        );
        let zip_bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_string(), ct.as_bytes()),
            ("_rels/.rels".to_string(), rels.as_bytes()),
            ("word/document.xml".to_string(), doc.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0
    };

    let p1 = make_pkg("alpha \u{FFFC}\u{FFFC} beta");
    let p2 = make_pkg("alpha \u{FFFC} beta");
    assert_eq!(super::package_object_marker_count(&p1), 2);
    assert_eq!(super::package_object_marker_count(&p2), 1);
    assert_eq!(super::normalized_package_text(&p1), "alpha beta");
    let cmp = super::compare_roundtrip_text(&p1, &p2);
    assert!(cmp.exact_match, "text must match once U+FFFC is stripped");
    assert!(!cmp.object_markers_match);
    assert_eq!(cmp.first_import_object_markers, 2);
    assert_eq!(cmp.reload_object_markers, 1);
}
