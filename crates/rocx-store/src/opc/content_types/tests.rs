use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};

use super::{
    CONTENT_TYPE_DOCUMENT_MACRO_MAIN, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_TEMPLATE_MACRO_MAIN,
    CONTENT_TYPE_TEMPLATE_MAIN, PackageKind, is_conventional_mime, is_modeled_xml_content_type,
    is_modeled_xml_part, is_valid_mime, parse_content_types,
};
use crate::errors::{PackageInvariantCode, StoreError, WarningCollector};

#[test]
fn macro_package_kinds_and_helpers_preserve_macro_and_template_semantics() {
    assert_eq!(
        PackageKind::from_content_type(CONTENT_TYPE_DOCUMENT_MACRO_MAIN),
        Some(PackageKind::MacroDocument)
    );
    assert_eq!(
        PackageKind::from_content_type(CONTENT_TYPE_TEMPLATE_MACRO_MAIN),
        Some(PackageKind::MacroTemplate)
    );
    assert_eq!(
        PackageKind::MacroDocument.main_content_type(),
        CONTENT_TYPE_DOCUMENT_MACRO_MAIN
    );
    assert_eq!(
        PackageKind::MacroTemplate.main_content_type(),
        CONTENT_TYPE_TEMPLATE_MACRO_MAIN
    );
    assert!(PackageKind::Template.is_template());
    assert!(PackageKind::MacroTemplate.is_template());
    assert!(!PackageKind::Document.is_template());
    assert!(!PackageKind::MacroDocument.is_template());
    assert!(PackageKind::Document.is_document());
    assert!(PackageKind::MacroDocument.is_document());
    assert!(PackageKind::MacroDocument.is_macro_enabled());
    assert!(PackageKind::MacroTemplate.is_macro_enabled());
    assert!(!PackageKind::Document.is_macro_enabled());
    assert!(!PackageKind::Template.is_macro_enabled());
    assert_eq!(
        PackageKind::MacroDocument.as_macro_free(),
        PackageKind::Document
    );
    assert_eq!(
        PackageKind::MacroTemplate.as_macro_free(),
        PackageKind::Template
    );
    assert_eq!(
        PackageKind::MacroDocument.as_template(),
        PackageKind::MacroTemplate
    );
    assert_eq!(
        PackageKind::MacroTemplate.as_document(),
        PackageKind::MacroDocument
    );
}

#[test]
fn distinguishes_docx_vs_dotx_and_classifies_modeled_xml_content_types() {
    assert_eq!(
        PackageKind::from_content_type(CONTENT_TYPE_DOCUMENT_MAIN),
        Some(PackageKind::Document)
    );
    assert_eq!(
        PackageKind::from_content_type(CONTENT_TYPE_TEMPLATE_MAIN),
        Some(PackageKind::Template)
    );
    assert!(is_modeled_xml_content_type(CONTENT_TYPE_DOCUMENT_MAIN));
    assert!(is_modeled_xml_content_type("application/xml"));
    assert!(!is_modeled_xml_content_type("image/svg+xml"));
    assert!(!is_modeled_xml_content_type("[Content_Types].xml"));
    assert!(!is_modeled_xml_part(
        "[Content_Types].xml",
        "application/xml"
    ));
    assert!(!is_modeled_xml_content_type("image/.svg+xml"));

    let xml = format!(
        "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
             <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
             <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
             <Override PartName=\"/word/document.xml\" ContentType=\"{CONTENT_TYPE_TEMPLATE_MAIN}\"/>\
             </Types>"
    );
    let mut warnings = WarningCollector::new(100);
    let idx = parse_content_types(xml.as_bytes(), &ResourceLimits::DEFAULT, &mut warnings)
        .expect("parse content types");
    assert!(warnings.is_empty());
    assert_eq!(
        idx.resolve("word/document.xml"),
        Some(CONTENT_TYPE_TEMPLATE_MAIN)
    );
    assert_eq!(
        idx.resolve("word/DOCUMENT.XML"),
        Some(CONTENT_TYPE_TEMPLATE_MAIN)
    );
    assert_eq!(
        idx.resolve("_rels/.rels"),
        Some("application/vnd.openxmlformats-package.relationships+xml")
    );
}

#[test]
fn validates_mime_warns_on_non_required_unconventional_and_fails_on_required_parts() {
    assert!(is_valid_mime("application/xml; charset=utf-8"));
    assert!(is_valid_mime("image/.jpg"));
    assert!(!is_conventional_mime("image/.jpg"));
    assert!(!is_valid_mime("a/b;"));
    assert!(!is_valid_mime("text"));

    // Non-linear whitespace ReDoS guard: must return cleanly and fast.
    let crafted = format!("a/b;{}", " ".repeat(20_000));
    assert!(!is_valid_mime(&crafted));

    let xml = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            <Default Extension="jpg" ContentType="image/.jpg"/>
            <Default Extension="bad" ContentType="not-a-mime"/>
            <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
            <Override PartName="/word/styles.xml" ContentType="broken/"/>
        </Types>"#;
    let mut warnings = WarningCollector::new(100);
    let idx = parse_content_types(xml.as_bytes(), &ResourceLimits::DEFAULT, &mut warnings)
        .expect("tolerant parse");
    let list = warnings.into_warnings();
    assert_eq!(list.len(), 3);
    assert!(
        list.iter()
            .all(|w| w.kind == ImportWarningKind::UnreadablePart)
    );

    let main = PartId::new("word/document.xml").unwrap();
    let rels = PartId::new("_rels/.rels").unwrap();
    let pic = PartId::new("word/media/photo.jpg").unwrap();
    let styles = PartId::new("word/styles.xml").unwrap();

    // Non-required unconventional image part is allowed after warning.
    assert!(
        idx.validate_required_parts(&main, std::slice::from_ref(&rels), &[])
            .is_ok()
    );
    assert_eq!(idx.resolve(pic.as_str()), Some("image/.jpg"));

    // Required XML target governed by broken MIME fails closed.
    assert!(matches!(
        idx.validate_required_parts(&main, std::slice::from_ref(&rels), &[styles]),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            ..
        })
    ));

    // Required part with no matching Default or Override fails closed.
    let minimal_xml = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
        </Types>"#;
    let mut minimal_warnings = WarningCollector::new(10);
    let minimal_idx = parse_content_types(
        minimal_xml.as_bytes(),
        &ResourceLimits::DEFAULT,
        &mut minimal_warnings,
    )
    .expect("parse minimal content types");
    assert!(matches!(
        minimal_idx.validate_required_parts(&main, std::slice::from_ref(&rels), &[]),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            ..
        })
    ));
    let no_ext_target = PartId::new("word/customNoExt").unwrap();
    assert!(matches!(
        minimal_idx.validate_required_parts(&main, &[], &[no_ext_target]),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            ..
        })
    ));
}

#[test]
fn rejects_conflicting_defaults_and_overrides() {
    let conflicting = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="xml" ContentType="application/xml"/>
            <Default Extension="XML" ContentType="text/xml"/>
        </Types>"#;
    let mut warnings = WarningCollector::new(10);
    assert!(matches!(
        parse_content_types(
            conflicting.as_bytes(),
            &ResourceLimits::DEFAULT,
            &mut warnings
        ),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            ..
        })
    ));
}

#[test]
fn remove_override_clears_and_reports_ignored_invalid_mime_overrides() {
    let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            <Default Extension="xml" ContentType="application/xml"/>
            <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
            <Override PartName="/customXml/item1.bin" ContentType="notamime"/>
        </Types>"#;
    let mut warnings = WarningCollector::new(10);
    let mut idx =
        parse_content_types(ct.as_bytes(), &ResourceLimits::DEFAULT, &mut warnings).unwrap();
    assert!(!warnings.into_warnings().is_empty());
    assert_eq!(idx.resolve("customXml/item1.bin"), None);
    assert!(idx.remove_override("customXml/item1.bin"));
    assert!(!idx.remove_override("customXml/item1.bin"));
    assert!(
        !idx.overrides()
            .iter()
            .any(|o| o.part_name.eq_ignore_ascii_case("/customXml/item1.bin"))
    );
}
