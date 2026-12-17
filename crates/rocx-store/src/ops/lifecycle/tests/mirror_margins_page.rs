use super::*;

#[test]
fn mirror_margins_and_page_background_lifecycle_ops() {
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);

    // Clearing when absent is a valid no-op.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetPageBackground { color_hex: None },
            TransactionOptions::interactive(),
        )
        .expect("clear when absent");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(false),
            TransactionOptions::interactive(),
        )
        .expect("clear mirrorMargins when absent");

    // Setting mirror margins & background updates settings + document.xml cleanly.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(true),
            TransactionOptions::interactive(),
        )
        .expect("set mirror margins");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetPageBackground {
                color_hex: Some("aabbcc".to_owned()),
            },
            TransactionOptions::interactive(),
        )
        .expect("set background");

    let main_part = store.package().main_part();
    let bg = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))
        .expect("w:background");
    assert_eq!(bg.wml_attr("color"), Some("AABBCC"));
    let settings_part = store
        .package()
        .part(&settings_part_id(store.package()).expect("settings id"))
        .expect("settings part");
    assert!(
        settings_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("mirrorMargins"))
    );
    assert!(
        settings_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("displayBackgroundShape"))
    );

    // Clearing removes both w:background and w:displayBackgroundShape, plus mirrorMargins.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetPageBackground { color_hex: None },
            TransactionOptions::interactive(),
        )
        .expect("clear background");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(false),
            TransactionOptions::interactive(),
        )
        .expect("clear mirror margins");
    assert!(
        !store
            .package()
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("background"))
    );
    let settings_after = store
        .package()
        .part(&settings_part_id(store.package()).expect("settings id"))
        .expect("settings part");
    assert!(
        !settings_after
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("displayBackgroundShape") || e.is_wml("mirrorMargins"))
    );

    // Accepts #RGB/#RRGGBB shorthand (Issue 11) and rejects invalid hex on read-only or bad tokens.
    for bad in ["", "GGGGGG", "12345", "#12345G"] {
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetPageBackground {
                    color_hex: Some(bad.to_owned()),
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: crate::revision_view::DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(true),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    ));
}

#[test]
fn core_properties_and_drawing_decorative_roundtrip_and_undo() {
    use rocx_contracts::{DocumentCoreProperties, MAX_CORE_PROP_BYTES};

    // 1. Blank package starts with empty core properties; SetCoreProperties creates docProps/core.xml + rel + content type.
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    assert_eq!(
        crate::read_core_properties(store.package()),
        DocumentCoreProperties::default()
    );
    let initial_props = DocumentCoreProperties {
        title: Some("Annual Plan".to_owned()),
        subject: Some("Strategy".to_owned()),
        creator: Some("Ada Lovelace".to_owned()),
        keywords: Some("plan, 2026".to_owned()),
        description: Some("Executive overview".to_owned()),
        category: Some("Planning".to_owned()),
        last_modified_by: Some("Grace Hopper".to_owned()),
        created: Some("2026-11-25T10:00:00Z".to_owned()),
        modified: Some("2026-11-25T11:00:00Z".to_owned()),
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCoreProperties(initial_props.clone()),
            TransactionOptions::interactive(),
        )
        .expect("SetCoreProperties must succeed");
    store.package().validate_invariants().unwrap();
    assert_eq!(crate::read_core_properties(store.package()), initial_props);

    // Round-trip through ZIP serialization/deserialization.
    let zip_bytes = store.package().to_bytes().expect("serialize docx");
    let (reopened, _warnings) =
        OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("reopen docx");
    assert_eq!(crate::read_core_properties(&reopened), initial_props);

    // Rejects invalid XML control characters and > 4 KiB values atomically.
    for bad in [
        DocumentCoreProperties {
            title: Some("Bad\u{0000}Title".to_owned()),
            ..Default::default()
        },
        DocumentCoreProperties {
            description: Some("A".repeat(MAX_CORE_PROP_BYTES + 1)),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetCoreProperties(bad),
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
    assert_eq!(crate::read_core_properties(store.package()), initial_props);

    // Undo/redo restores prior absence/presence atomically.
    store.undo().expect("undo SetCoreProperties");
    store.package().validate_invariants().unwrap();
    assert_eq!(
        crate::read_core_properties(store.package()),
        DocumentCoreProperties::default()
    );
    store.redo().expect("redo SetCoreProperties");
    store.package().validate_invariants().unwrap();
    assert_eq!(crate::read_core_properties(store.package()), initial_props);

    // 2. Existing docProps/core.xml unknown elements are preserved & docProps/app.xml is summarized.
    let ct_with_props = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/docProps/core.xml" ContentType="{}"/><Override PartName="/docProps/app.xml" ContentType="{}"/></Types>"#,
        crate::CONTENT_TYPE_CORE_PROPERTIES,
        crate::CONTENT_TYPE_EXTENDED_PROPERTIES,
    );
    let root_rels_with_props = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/><Relationship Id="rId2" Type="{}" Target="docProps/core.xml"/><Relationship Id="rId3" Type="{}" Target="docProps/app.xml"/></Relationships>"#,
        crate::REL_TYPE_CORE_PROPERTIES,
        crate::REL_TYPE_EXTENDED_PROPERTIES,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let core_xml = format!(
        r#"<cp:coreProperties xmlns:cp="{}" xmlns:dc="{}" xmlns:dcterms="{}" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Old Title</dc:title><cp:revision>7</cp:revision><cp:contentStatus>Draft</cp:contentStatus></cp:coreProperties>"#,
        crate::CP_NS,
        crate::DC_NS,
        crate::DCTERMS_NS,
    );
    let app_xml = format!(
        r#"<Properties xmlns="{}"><Application>RocxTest</Application><AppVersion>15.0</AppVersion><Pages>3</Pages><Words>420</Words><Paragraphs>12</Paragraphs></Properties>"#,
        crate::APP_PROPS_NS,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip_props = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct_with_props.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels_with_props.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
        ("docProps/app.xml".to_owned(), app_xml.as_bytes()),
    ])
    .unwrap();
    let (props_pkg, _) = OoxmlPackage::from_bytes(&zip_props, &ResourceLimits::DEFAULT).unwrap();
    let app_summary = crate::read_app_properties_summary(&props_pkg);
    assert_eq!(app_summary.application.as_deref(), Some("RocxTest"));
    assert_eq!(app_summary.pages, Some(3));
    assert_eq!(app_summary.words, Some(420));
    assert_eq!(app_summary.paragraphs, Some(12));

    let mut props_store = TreePackageStore::new(props_pkg);
    props_store
        .apply_lifecycle_op(
            &LifecycleOp::SetCoreProperties(DocumentCoreProperties {
                title: Some("New Title".to_owned()),
                creator: Some("Author".to_owned()),
                ..Default::default()
            }),
            TransactionOptions::interactive(),
        )
        .unwrap();
    let core_part = props_store
        .package()
        .part(&PartId::new("docProps/core.xml").unwrap())
        .unwrap();
    let core_serialized = crate::serialize_ooxml_part(core_part).unwrap();
    let core_str = String::from_utf8(core_serialized).unwrap();
    assert!(core_str.contains("New Title"));
    assert!(core_str.contains("revision>7<"));
    assert!(core_str.contains("contentStatus>Draft<"));

    // 3. Drawing decorative flag round-trip & undo.
    let p0 = store.body().index().paragraphs()[0];
    let png = [
        0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let ins_change = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: png.to_vec(),
                name: "Banner".to_owned(),
                alt_text: Some("Banner".to_owned()),
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let drawing_id = ins_change.created_nodes[0];
    let before_drawing = crate::ops::find_element_in_part(store.package().main_part(), drawing_id)
        .expect("drawing exists");
    assert!(!crate::read_drawing_decorative(before_drawing));

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetDrawingMetadata {
                drawing_id,
                name: None,
                alt_text: None,
                title: None,
                hyperlink: None,
                decorative: Some(true),
            }],
            TransactionOptions::interactive(),
        )
        .expect("set decorative true");
    let after_drawing = crate::ops::find_element_in_part(store.package().main_part(), drawing_id)
        .expect("drawing exists");
    assert!(crate::read_drawing_decorative(after_drawing));
    let doc_xml_str =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(
        doc_xml_str
            .matches("{C183D7F6-B498-43B3-948B-1728B52AA6E4}")
            .count(),
        2
    );
    assert_eq!(doc_xml_str.matches("adec:decorative").count(), 2);

    // Reopen ZIP preserves decorative flag.
    let dec_bytes = store.package().to_bytes().unwrap();
    let (reopened_dec, _) = OoxmlPackage::from_bytes(&dec_bytes, &ResourceLimits::DEFAULT).unwrap();
    let reopened_idx = crate::PartIndex::build(reopened_dec.main_part());
    let reopened_drawing_id = reopened_idx.drawings()[0];
    let reopened_drawing =
        crate::ops::find_element_in_part(reopened_dec.main_part(), reopened_drawing_id).unwrap();
    assert!(crate::read_drawing_decorative(reopened_drawing));

    // Undo / redo decorative flag cleanly.
    store.undo().expect("undo decorative");
    let undone_drawing =
        crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(!crate::read_drawing_decorative(undone_drawing));
    store.redo().expect("redo decorative");
    let redone_drawing =
        crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(crate::read_drawing_decorative(redone_drawing));

    // Some(false) clears cleanly.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetDrawingMetadata {
                drawing_id,
                name: None,
                alt_text: None,
                title: None,
                hyperlink: None,
                decorative: Some(false),
            }],
            TransactionOptions::interactive(),
        )
        .expect("clear decorative");
    let cleared_drawing =
        crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
    assert!(!crate::read_drawing_decorative(cleared_drawing));
}

#[test]
fn paragraph_composer_compat_setting_roundtrips_and_undoes() {
    use rocx_contracts::ParagraphComposerMode;

    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::Greedy
    );

    let chg = store
        .apply_lifecycle_op(
            &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::MultiLine),
            TransactionOptions::interactive(),
        )
        .expect("set multiLine composer");
    assert_ne!(chg.from_revision, chg.to_revision);
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );
    crate::validate_package_invariants(store.package()).expect("valid package invariants");

    let settings_id = settings_part_id(store.package()).expect("settings part exists");
    let settings_xml = String::from_utf8(
        crate::serialize_ooxml_part(store.package().part(&settings_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(settings_xml.contains("w:compatSetting"));
    assert!(settings_xml.contains("rocxParagraphComposer"));
    assert!(settings_xml.contains(crate::ROCX_EXT_NS));
    assert!(settings_xml.contains("multiLine"));

    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        crate::read_paragraph_composer(&reopened),
        ParagraphComposerMode::MultiLine
    );

    store.undo().expect("undo composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::Greedy
    );
    store.redo().expect("redo composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::Greedy),
            TransactionOptions::interactive(),
        )
        .expect("set greedy composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::Greedy
    );
    crate::validate_package_invariants(store.package()).expect("valid greedy package");
}

#[test]
fn multilevel_restart_and_style_id_redefinition_deduplicates_list_styles() {
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    let mut paras = Vec::new();
    super::super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
    let p0 = paras[0].id;
    let p2 = paras[2].id;

    let mut spec1 = super::super::MultilevelListSpec::preset("legal").expect("legal preset");
    spec1.style_id = Some("NamedStyle".to_owned());
    spec1.name = Some("Named Style".to_owned());
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: spec1,
                apply_to_paragraphs: vec![p0, p2],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("define NamedStyle");

    // Restart p2 at 5 -> mints sibling <w:num> sharing abstractNumId.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p2,
                restart: true,
                start_value: 5,
            },
            TransactionOptions::interactive(),
        )
        .expect("restart NamedStyle at 5");

    let defs_after_restart = super::super::list_numbering_definitions(store.package());
    let named_count = defs_after_restart
        .iter()
        .filter(|d| d.style_id.as_deref() == Some("NamedStyle"))
        .count();
    assert_eq!(
        named_count, 1,
        "restart sibling must not duplicate styleId `NamedStyle`: {defs_after_restart:?}"
    );

    // Redefine NamedStyle with decimalOutline -> must update styleId cleanly with no stale <w:styleLink>.
    let mut spec2 =
        super::super::MultilevelListSpec::preset("decimalOutline").expect("decimalOutline");
    spec2.style_id = Some("NamedStyle".to_owned());
    spec2.name = Some("Named Style v2".to_owned());
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: spec2,
                apply_to_paragraphs: Vec::new(),
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("redefine NamedStyle");

    let defs_after_redef = super::super::list_numbering_definitions(store.package());
    let named_defs: Vec<_> = defs_after_redef
        .iter()
        .filter(|d| d.style_id.as_deref() == Some("NamedStyle"))
        .collect();
    assert_eq!(
        named_defs.len(),
        1,
        "redefining NamedStyle must yield exactly 1 definition with styleId `NamedStyle`: {defs_after_redef:?}"
    );
    assert_eq!(named_defs[0].name.as_deref(), Some("Named Style v2"));

    // Ensure stale <w:styleLink w:val="NamedStyle"/> was stripped from the older abstractNum.
    let num_part = super::super::find_numbering_part_ref(store.package()).expect("numbering.xml");
    let style_link_count = num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("abstractNum"))
        .filter(|e| {
            e.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("styleLink") && c.wml_attr("val") == Some("NamedStyle"))
        })
        .count();
    assert_eq!(style_link_count, 1);
}

#[test]
fn multilevel_list_validation_rejects_invalid_specs() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));
    let base_lvl = super::super::MultilevelListLevelSpec {
        ilvl: 0,
        start: 1,
        num_fmt: "decimal".to_owned(),
        custom_format: None,
        lvl_text: "%1.".to_owned(),
        lvl_jc: "left".to_owned(),
        suff: "tab".to_owned(),
        is_lgl: false,
        lvl_restart: None,
        linked_style_id: None,
        indent_left_twips: 720,
        hanging_twips: 360,
    };

    let run_def = |store: &mut TreePackageStore,
                   spec: super::super::MultilevelListSpec,
                   initial_level: u8| {
        store.apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec,
                apply_to_paragraphs: Vec::new(),
                initial_level,
            },
            TransactionOptions::interactive(),
        )
    };

    // 1. ilvl > 8
    let mut bad_ilvl = base_lvl.clone();
    bad_ilvl.ilvl = 9;
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_ilvl]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 2. unknown numFmt
    let mut bad_fmt = base_lvl.clone();
    bad_fmt.num_fmt = "bogusFmt".to_owned();
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_fmt]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 3. lvl_text > 64 chars
    let mut bad_text = base_lvl.clone();
    bad_text.lvl_text = "x".repeat(65);
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_text]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 4. negative indents
    let mut neg_left = base_lvl.clone();
    neg_left.indent_left_twips = -1;
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![neg_left]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    let mut neg_hang = base_lvl.clone();
    neg_hang.hanging_twips = -10;
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![neg_hang]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 5. duplicate ilvl
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![base_lvl.clone(), base_lvl.clone()]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 6. duplicate linked_style_id across levels
    let mut l0 = base_lvl.clone();
    l0.linked_style_id = Some("Heading1".to_owned());
    let mut l1 = base_lvl.clone();
    l1.ilvl = 1;
    l1.linked_style_id = Some("Heading1".to_owned());
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![l0, l1]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 7. initial_level > 8 and empty levels
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![base_lvl.clone()]
            },
            9
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: Vec::new()
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 8. custom_format on non-custom numFmt rejected
    let mut bad_custom = base_lvl;
    bad_custom.custom_format = Some("000".to_owned());
    assert!(matches!(
        run_def(
            &mut store,
            super::super::MultilevelListSpec {
                name: None,
                style_id: None,
                levels: vec![bad_custom]
            },
            0
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn multilevel_list_accepts_extended_st_number_formats_and_custom_format() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));
    let formats = [
        ("aiueo", None),
        ("hebrew1", None),
        ("arabicAlpha", None),
        ("russianLower", None),
        ("decimalFullWidth", None),
        ("taiwaneseCounting", None),
        ("bahtText", None),
        ("dollarText", None),
        ("custom", Some("000".to_owned())),
    ];
    let levels: Vec<super::super::MultilevelListLevelSpec> = formats
        .iter()
        .enumerate()
        .map(|(i, (fmt, custom))| super::super::MultilevelListLevelSpec {
            ilvl: i as u8,
            start: 1,
            num_fmt: (*fmt).to_owned(),
            custom_format: custom.clone(),
            lvl_text: format!("%{}.", i + 1),
            lvl_jc: "left".to_owned(),
            suff: "tab".to_owned(),
            is_lgl: false,
            lvl_restart: None,
            linked_style_id: None,
            indent_left_twips: 720 * (i as i32 + 1),
            hanging_twips: 360,
        })
        .collect();

    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::super::MultilevelListSpec {
                    name: Some("ExtendedFormats".to_owned()),
                    style_id: None,
                    levels,
                },
                apply_to_paragraphs: Vec::new(),
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("extended ST_NumberFormat values must be accepted");

    let defs = super::super::list_numbering_definitions(store.package());
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].levels.len(), 9);
    assert_eq!(defs[0].levels[0].num_fmt, "aiueo");
    assert_eq!(defs[0].levels[8].num_fmt, "custom");
    assert_eq!(defs[0].levels[8].custom_format.as_deref(), Some("000"));
}

#[test]
fn set_list_numbering_value_rejections_and_guards() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));
    let mut paras = Vec::new();
    super::super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
    let p0 = paras[0].id;
    let p2 = paras[2].id;

    // 1. Missing numbering.xml
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p0,
                restart: true,
                start_value: 1,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // Define list on p2 only (p0 is NOT in a list).
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                apply_to_paragraphs: vec![p2],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("define list on p2");

    // 2. Paragraph not in a list
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p0,
                restart: true,
                start_value: 2,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // 3. No preceding list to continue from
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p2,
                restart: false,
                start_value: 0,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // 4. Locked SDT wrapper rejects mutation on target paragraph
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent>
                    <w:p><w:r><w:t>Locked</w:t></w:r></w:p>
                </w:sdtContent></w:sdt>
                <w:p><w:r><w:t>Tracked</w:t></w:r><w:ins w:id="1" w:author="A"><w:r><w:t>Ins</w:t></w:r></w:ins></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0;
    let mut locked_store = TreePackageStore::new(pkg);
    let mut locked_paras = Vec::new();
    super::super::collect_paragraphs_in_order(
        &locked_store.package().main_part().root,
        &mut locked_paras,
    );
    let locked_p = locked_paras[0].id;
    let tracked_p = locked_paras[1].id;

    assert!(matches!(
        locked_store.apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                apply_to_paragraphs: vec![locked_p],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::ContentControlLocked)
    ));
    assert!(matches!(
        locked_store.apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: super::super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                apply_to_paragraphs: vec![tracked_p],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
}
