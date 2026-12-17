use rocx_contracts::ResourceLimits;

use super::{
    CONTENT_TYPE_KEYMAP_CUSTOMIZATIONS, REL_TYPE_KEYMAP_CUSTOMIZATIONS, StyleShortcutBinding,
    import_style_shortcuts_from_template, read_style_shortcuts, remove_style_shortcut,
    rename_style_shortcut, upsert_style_shortcut,
};
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS, WNE_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::package::OoxmlPackage;
use crate::templates::{convert_to_template, new_document_from_template};

#[test]
fn style_shortcuts_round_trip_preserve_unrelated_word_customizations_and_dotx() {
    let mut pkg = OoxmlPackage::new_blank();
    assert!(read_style_shortcuts(&pkg).is_empty());

    let touched = upsert_style_shortcut(&mut pkg, "Heading1", Some(0x0631))
        .expect("bind Ctrl+Alt+1 to Heading1");
    assert!(!touched.is_empty());
    pkg.validate_invariants().expect("valid package invariants");

    let shortcuts = read_style_shortcuts(&pkg);
    assert_eq!(
        shortcuts,
        vec![StyleShortcutBinding {
            style_id: "Heading1".to_owned(),
            kcm_primary: 0x0631,
        }]
    );

    // Round-trip through ZIP bytes (DOCX) and template (.dotx -> .docx).
    let bytes = pkg.to_bytes().expect("serialize docx");
    let (reloaded, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload docx");
    assert_eq!(read_style_shortcuts(&reloaded), shortcuts);

    let tpl = convert_to_template(&reloaded).expect("convert to dotx");
    assert_eq!(read_style_shortcuts(&tpl), shortcuts);
    let from_tpl = new_document_from_template(&tpl, None, false).expect("new doc from dotx");
    assert_eq!(read_style_shortcuts(&from_tpl), shortcuts);

    // Rename and remove clean up word/customizations.xml when empty.
    rename_style_shortcut(&mut pkg, "Heading1", "MyHeading").expect("rename");
    assert_eq!(
        read_style_shortcuts(&pkg),
        vec![StyleShortcutBinding {
            style_id: "MyHeading".to_owned(),
            kcm_primary: 0x0631,
        }]
    );
    remove_style_shortcut(&mut pkg, "MyHeading").expect("remove");
    assert!(read_style_shortcuts(&pkg).is_empty());
    pkg.validate_invariants().expect("valid after cleanup");
    assert!(
        pkg.part(&rocx_contracts::PartId::new("word/customizations.xml").unwrap())
            .is_none()
    );
}

#[test]
fn preserves_unrelated_macro_keymaps_and_toolbars_when_editing_style_shortcuts() {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/customizations.xml" ContentType="{CONTENT_TYPE_KEYMAP_CUSTOMIZATIONS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_KEYMAP_CUSTOMIZATIONS}" Target="customizations.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let cust = format!(
        r#"<wne:tcg xmlns:r="{RELS_NS}" xmlns:wne="{WNE_NS}">
                <wne:keymaps>
                    <wne:keymap wne:kcmPrimary="024D"><wne:macro wne:macroName="UserMacro"/></wne:keymap>
                    <wne:keymap wne:kcmPrimary="0632"><wne:fci wne:fciName="ApplyHeading2"/></wne:keymap>
                </wne:keymaps>
                <wne:keymapsBad><wne:keymap wne:kcmPrimary="024E"><wne:wch wne:val="65"/></wne:keymap></wne:keymapsBad>
                <wne:toolbars><wne:acdManifest/></wne:toolbars>
            </wne:tcg>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/customizations.xml".to_owned(), cust.as_bytes()),
    ])
    .unwrap();
    let (mut pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();

    assert_eq!(
        read_style_shortcuts(&pkg),
        vec![StyleShortcutBinding {
            style_id: "Heading2".to_owned(),
            kcm_primary: 0x0632,
        }]
    );

    upsert_style_shortcut(&mut pkg, "Quote", Some(0x0351)).expect("add Quote shortcut");
    remove_style_shortcut(&mut pkg, "Heading2").expect("remove Heading2 FCI shortcut");
    pkg.validate_invariants().expect("valid package");

    let xml = String::from_utf8(
        crate::serialize_ooxml_part(
            pkg.part(&rocx_contracts::PartId::new("word/customizations.xml").unwrap())
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(xml.contains("UserMacro"));
    assert!(xml.contains("keymapsBad"));
    assert!(xml.contains("toolbars"));
    assert!(!xml.contains("ApplyHeading2"));

    let mut dst = OoxmlPackage::new_blank();
    import_style_shortcuts_from_template(&mut dst, &pkg, false).expect("import shortcuts");
    assert_eq!(
        read_style_shortcuts(&dst),
        vec![StyleShortcutBinding {
            style_id: "Quote".to_owned(),
            kcm_primary: 0x0351,
        }]
    );
}
