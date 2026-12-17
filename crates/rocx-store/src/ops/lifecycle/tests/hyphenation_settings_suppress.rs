use super::*;

#[test]
fn hyphenation_settings_and_suppress_auto_hyphens_round_trip_and_undo() {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings, WordSpacingControl};

    use crate::OoxmlProperty;

    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    assert_eq!(
        crate::read_hyphenation_settings(store.package()),
        HyphenationSettings::default()
    );

    let custom = HyphenationSettings {
        auto_hyphenation: true,
        hyphenate_caps: false,
        hyphenation_zone_twips: 540,
        consecutive_hyphen_limit: 3,
        min_word_length: 6,
        min_leading_chars: 3,
        min_trailing_chars: 2,
        across_page_rule: HyphenationAcrossPageRule::MoveLine,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 85,
            desired_pct: 105,
            max_pct: 140,
        },
    };
    let chg = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(custom),
            TransactionOptions::interactive(),
        )
        .expect("set custom hyphenation settings");
    assert_ne!(chg.from_revision, chg.to_revision);
    assert_eq!(crate::read_hyphenation_settings(store.package()), custom);
    crate::validate_package_invariants(store.package()).expect("valid package invariants");

    let settings_id = settings_part_id(store.package()).expect("settings part exists");
    let settings_part = store.package().part(&settings_id).unwrap();
    let names: Vec<&str> = settings_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    let pos_auto = names
        .iter()
        .position(|&n| n == "autoHyphenation")
        .expect("autoHyphenation");
    let pos_limit = names
        .iter()
        .position(|&n| n == "consecutiveHyphenLimit")
        .expect("consecutiveHyphenLimit");
    let pos_zone = names
        .iter()
        .position(|&n| n == "hyphenationZone")
        .expect("hyphenationZone");
    let pos_caps = names
        .iter()
        .position(|&n| n == "doNotHyphenateCaps")
        .expect("doNotHyphenateCaps");
    let pos_compat = names.iter().position(|&n| n == "compat").expect("compat");
    assert!(pos_auto < pos_limit && pos_limit < pos_zone && pos_zone < pos_caps);
    assert!(pos_caps < pos_compat);

    let settings_xml =
        String::from_utf8(crate::serialize_ooxml_part(settings_part).unwrap()).unwrap();
    assert!(settings_xml.contains("rocxHyphenation"));
    assert!(settings_xml.contains("rocxWordSpacing"));

    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(crate::read_hyphenation_settings(&reopened), custom);

    // Restoring default clears hyphenation elements and all rocx* hyphenation/word-spacing compat settings.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
            TransactionOptions::interactive(),
        )
        .expect("restore default hyphenation settings");
    assert_eq!(
        crate::read_hyphenation_settings(store.package()),
        HyphenationSettings::default()
    );
    let restored_xml = String::from_utf8(
        crate::serialize_ooxml_part(store.package().part(&settings_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(!restored_xml.contains("autoHyphenation"));
    assert!(!restored_xml.contains("doNotHyphenateCaps"));
    assert!(!restored_xml.contains("hyphenationZone"));
    assert!(!restored_xml.contains("consecutiveHyphenLimit"));
    assert!(!restored_xml.contains("rocxHyphenation"));
    assert!(!restored_xml.contains("rocxWordSpacing"));
    crate::validate_package_invariants(store.package()).expect("valid restored invariants");

    // Paragraph-level suppressAutoHyphens round-trips in schema order and supports undo/redo.
    let mut paras = Vec::new();
    super::super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
    let p0 = paras[0].id;
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![
                    OoxmlProperty::flag("keepNext"),
                    OoxmlProperty::val("jc", "center"),
                ],
                suppress_line_numbers: None,
                suppress_auto_hyphens: Some(true),
            }],
            TransactionOptions::interactive(),
        )
        .expect("set suppressAutoHyphens");
    crate::validate_package_invariants(store.package()).expect("valid after suppressAutoHyphens");

    let p0_elem = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let (_, ppr) = crate::ops::find_ppr(p0_elem).expect("pPr present");
    let ppr_names: Vec<&str> = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    let pos_kn = ppr_names.iter().position(|&n| n == "keepNext").unwrap();
    let pos_sah = ppr_names
        .iter()
        .position(|&n| n == "suppressAutoHyphens")
        .unwrap();
    let pos_jc = ppr_names.iter().position(|&n| n == "jc").unwrap();
    assert!(pos_kn < pos_sah && pos_sah < pos_jc);

    store.undo().expect("undo suppressAutoHyphens");
    let p0_undone = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let has_sah_undone = crate::ops::find_ppr(p0_undone).is_some_and(|(_, p)| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("suppressAutoHyphens"))
    });
    assert!(!has_sah_undone);

    store.redo().expect("redo suppressAutoHyphens");
    let p0_redone = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let has_sah_redone = crate::ops::find_ppr(p0_redone).is_some_and(|(_, p)| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("suppressAutoHyphens"))
    });
    assert!(has_sah_redone);
}

#[test]
fn hyphenation_edge_cases_compat_preservation_clamping_and_style_override() {
    use rocx_contracts::{
        HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode, WordSpacingControl,
    };

    use crate::OoxmlProperty;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::revision_view::DocumentProtectionEdit;

    // 1) Default SetHyphenationSettings on clean doc is a no-op; unrelated compatSettings survive.
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    let noop = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
            TransactionOptions::interactive(),
        )
        .expect("default on clean doc is valid");
    assert_eq!(noop.from_revision, noop.to_revision);

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::MultiLine),
            TransactionOptions::interactive(),
        )
        .expect("set multiLine composer");
    let custom = HyphenationSettings {
        auto_hyphenation: true,
        hyphenate_caps: true,
        hyphenation_zone_twips: 360,
        consecutive_hyphen_limit: 0,
        min_word_length: 7,
        min_leading_chars: 2,
        min_trailing_chars: 3,
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 75,
            desired_pct: 100,
            max_pct: 150,
        },
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(custom),
            TransactionOptions::interactive(),
        )
        .expect("apply custom hyphenation");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );
    assert_eq!(crate::read_hyphenation_settings(store.package()), custom);

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
            TransactionOptions::interactive(),
        )
        .expect("restore default keeps paragraph composer");
    assert_eq!(
        crate::read_paragraph_composer(store.package()),
        ParagraphComposerMode::MultiLine
    );

    // 2) Invalid settings rejected; ReadOnly document protection rejects SetHyphenationSettings.
    let invalid = HyphenationSettings {
        hyphenation_zone_twips: 20_000,
        ..HyphenationSettings::default()
    };
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(invalid),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("protect doc");
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(custom),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    ));

    // 3) External XML clamping/sanitization and style-inherited suppressAutoHyphens override.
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
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="NoHyph">
                    <w:name w:val="NoHyph"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:suppressAutoHyphens/></w:pPr>
                </w:style>
            </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="NoHyph"/></w:pPr><w:r><w:t>P0</w:t></w:r></w:p>
                <w:p><w:pPr><w:suppressAutoHyphens/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
                <w:autoHyphenation/>
                <w:consecutiveHyphenLimit w:val="999"/>
                <w:hyphenationZone w:val="99999"/>
                <w:doNotHyphenateCaps w:val="0"/>
                <w:compat>
                    <w:compatSetting w:name="rocxHyphenationMinLeadingChars" w:uri="https://rocx.dev/ooxml/compat" w:val="10"/>
                    <w:compatSetting w:name="rocxHyphenationMinTrailingChars" w:uri="https://rocx.dev/ooxml/compat" w:val="10"/>
                    <w:compatSetting w:name="rocxHyphenationMinWordLength" w:uri="https://rocx.dev/ooxml/compat" w:val="4"/>
                    <w:compatSetting w:name="rocxHyphenationAcrossPageRule" w:uri="https://rocx.dev/ooxml/compat" w:val="move_line"/>
                    <w:compatSetting w:name="rocxWordSpacingEnabled" w:uri="https://rocx.dev/ooxml/compat" w:val="1"/>
                    <w:compatSetting w:name="rocxWordSpacingMinPct" w:uri="https://rocx.dev/ooxml/compat" w:val="95"/>
                    <w:compatSetting w:name="rocxWordSpacingDesiredPct" w:uri="https://rocx.dev/ooxml/compat" w:val="60"/>
                    <w:compatSetting w:name="rocxWordSpacingMaxPct" w:uri="https://rocx.dev/ooxml/compat" w:val="90"/>
                </w:compat>
            </w:settings>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip fixture");
    let (ext_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("pkg");
    let parsed = crate::read_hyphenation_settings(&ext_pkg);
    assert!(parsed.validate().is_ok());
    assert!(parsed.auto_hyphenation);
    assert!(parsed.hyphenate_caps);
    assert_eq!(parsed.consecutive_hyphen_limit, 50);
    assert_eq!(parsed.hyphenation_zone_twips, 14_400);
    assert_eq!(parsed.min_leading_chars, 10);
    assert_eq!(parsed.min_trailing_chars, 10);
    assert_eq!(parsed.min_word_length, 20);
    assert_eq!(parsed.across_page_rule, HyphenationAcrossPageRule::MoveLine);
    assert!(parsed.word_spacing.enabled);
    assert_eq!(parsed.word_spacing.min_pct, 95);
    assert_eq!(parsed.word_spacing.desired_pct, 95);
    assert_eq!(parsed.word_spacing.max_pct, 100);

    let mut ext_store = TreePackageStore::new(ext_pkg);
    let paras = ext_store.body().index().paragraphs().to_vec();
    ext_store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[0],
                    properties: vec![OoxmlProperty::val("pStyle", "NoHyph")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(false),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[1],
                    properties: Vec::new(),
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(false),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("override suppressAutoHyphens");

    let sah_attr = |s: &TreePackageStore, pid| -> Option<Option<String>> {
        let el = crate::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
        let (_, ppr) = crate::ops::find_ppr(el)?;
        let sah = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("suppressAutoHyphens"))?;
        Some(sah.wml_attr("val").map(str::to_owned))
    };
    assert_eq!(sah_attr(&ext_store, paras[0]), Some(Some("0".to_owned())));
    assert_eq!(sah_attr(&ext_store, paras[1]), None);

    // None preserves existing w:val="0" on paras[0].
    ext_store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: paras[0],
                properties: vec![
                    OoxmlProperty::val("pStyle", "NoHyph"),
                    OoxmlProperty::val("jc", "left"),
                ],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("preserve suppressAutoHyphens");
    assert_eq!(sah_attr(&ext_store, paras[0]), Some(Some("0".to_owned())));
    crate::validate_package_invariants(ext_store.package()).expect("valid package");
}

#[test]
fn normalize_hex_rgb6_accepts_hash_and_shorthand_rgb() {
    assert_eq!(
        super::super::normalize_hex_rgb6("test", "#ff00aa").unwrap(),
        "FF00AA"
    );
    assert_eq!(
        super::super::normalize_hex_rgb6("test", "123456").unwrap(),
        "123456"
    );
    assert_eq!(
        super::super::normalize_hex_rgb6("test", "#f0a").unwrap(),
        "FF00AA"
    );
    assert!(super::super::normalize_hex_rgb6("test", "#12").is_err());
    assert!(super::super::normalize_hex_rgb6("test", "zzzzzz").is_err());
}

#[test]
fn default_tab_stop_roundtrips_and_validates_bounds() {
    let pkg = OoxmlPackage::new_blank();
    let mut store = TreePackageStore::new(pkg);
    assert_eq!(
        super::super::read_default_tab_stop_twips(store.package()),
        Some(720)
    );

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDefaultTabStop { twips: 540 },
            TransactionOptions::interactive(),
        )
        .expect("set valid default tab stop");
    assert_eq!(
        super::super::read_default_tab_stop_twips(store.package()),
        Some(540)
    );
    crate::validate_package_invariants(store.package()).expect("valid pkg");

    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetDefaultTabStop { twips: 0 },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn custom_properties_roundtrip_validation_and_undo() {
    use rocx_contracts::{CustomPropertyType, DocumentCustomProperty};

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    assert!(super::super::read_custom_properties(store.package()).is_empty());

    let props = vec![
        DocumentCustomProperty {
            name: "Department".to_owned(),
            prop_type: CustomPropertyType::Text,
            value: "Engineering".to_owned(),
        },
        DocumentCustomProperty {
            name: "Revision".to_owned(),
            prop_type: CustomPropertyType::Number,
            value: "12".to_owned(),
        },
        DocumentCustomProperty {
            name: "Weight".to_owned(),
            prop_type: CustomPropertyType::Number,
            value: "3.5".to_owned(),
        },
        DocumentCustomProperty {
            name: "Published".to_owned(),
            prop_type: CustomPropertyType::Boolean,
            value: "true".to_owned(),
        },
        DocumentCustomProperty {
            name: "TargetDate".to_owned(),
            prop_type: CustomPropertyType::Date,
            value: "2026-04-12T00:00:00Z".to_owned(),
        },
    ];
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(props.clone()),
            TransactionOptions::interactive(),
        )
        .expect("set custom properties");
    assert_eq!(super::super::read_custom_properties(store.package()), props);
    crate::validate_package_invariants(store.package()).expect("valid package");

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(vec![props[0].clone()]),
            TransactionOptions::interactive(),
        )
        .expect("shrink custom properties");
    assert_eq!(
        super::super::read_custom_properties(store.package()).len(),
        1
    );
    let _ = store.undo().expect("undo");
    assert_eq!(super::super::read_custom_properties(store.package()), props);

    let bad_dup = vec![
        DocumentCustomProperty {
            name: "Key".to_owned(),
            prop_type: CustomPropertyType::Text,
            value: "1".to_owned(),
        },
        DocumentCustomProperty {
            name: "key".to_owned(),
            prop_type: CustomPropertyType::Text,
            value: "2".to_owned(),
        },
    ];
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(bad_dup),
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn set_mail_merge_settings_supports_undo_and_redo() {
    let pkg = two_section_pkg(false, false);
    let mut store = TreePackageStore::new(pkg);
    assert!(crate::read_mail_merge_settings(store.package()).is_none());

    let mm = crate::MailMergeSettings {
        main_document_type: crate::MailMergeMainDocType::MailingLabels,
        data_type: crate::MailMergeDataType::TextFile,
        query: Some("SELECT * FROM contacts.csv".to_owned()),
        ..Default::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetMailMergeSettings(Some(Box::new(mm.clone()))),
            TransactionOptions::interactive(),
        )
        .expect("apply SetMailMergeSettings");
    assert_eq!(
        crate::read_mail_merge_settings(store.package()),
        Some(mm.clone())
    );

    let _ = store.undo().expect("undo SetMailMergeSettings");
    assert!(crate::read_mail_merge_settings(store.package()).is_none());

    let _ = store.redo().expect("redo SetMailMergeSettings");
    assert_eq!(crate::read_mail_merge_settings(store.package()), Some(mm));
}

#[test]
fn recompute_app_properties_updates_counts_and_never_emits_mit() {
    let mut pkg = OoxmlPackage::new_blank();
    let mut doc_store = crate::TreeDocumentStore::new(pkg);
    let p0 = doc_store.index().paragraphs()[0];
    doc_store
        .transact([
            crate::TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Hello world from Rocx".to_owned(),
            },
            crate::TreeDocOp::SplitParagraph {
                paragraph_id: p0,
                offset: 11,
                tail_style_id: None,
            },
        ])
        .expect("insert text");
    pkg = doc_store.snapshot();

    let summary =
        super::super::recompute_app_properties(&mut pkg, Some(2), None).expect("recompute");
    assert_eq!(summary.application.as_deref(), Some("Rocx"));
    assert!(!summary.application.as_deref().unwrap_or("").contains("MIT"));
    assert!(summary.app_version.is_some());
    assert_eq!(summary.pages, Some(2));
    assert_eq!(summary.words, Some(4));
    assert_eq!(summary.characters, Some(18));
    assert_eq!(summary.characters_with_spaces, Some(21));
    assert_eq!(summary.paragraphs, Some(2));
    assert!(summary.lines.unwrap_or(0) >= 2);

    let bytes = pkg.to_bytes().expect("serialize");
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    assert_eq!(
        super::super::read_app_properties_summary(&reloaded),
        summary
    );
}

#[test]
fn web_settings_read_write_round_trip_with_divs_and_flags() {
    let mut pkg = OoxmlPackage::new_blank();
    assert!(super::super::read_web_settings(&pkg).is_none());

    let spec = super::super::WebSettingsSpec {
        divs: vec![super::super::WebDivSpec {
            id: "1001".to_owned(),
            block_quote: true,
            body_div: false,
            mar_left_twips: Some(720),
            mar_right_twips: Some(720),
            mar_top_twips: Some(120),
            mar_bottom_twips: Some(120),
            children: vec![super::super::WebDivSpec {
                id: "1002".to_owned(),
                body_div: true,
                ..Default::default()
            }],
        }],
        encoding: Some("utf-8".to_owned()),
        optimize_for_browser: true,
        allow_png: true,
        pixels_per_inch: Some(96),
        target_screen_sz: Some("1024x768".to_owned()),
        ..Default::default()
    };
    super::super::write_web_settings(&mut pkg, &spec).expect("write webSettings");
    assert_eq!(super::super::read_web_settings(&pkg), Some(spec.clone()));

    let bytes = pkg.to_bytes().expect("serialize");
    let (mut reloaded, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    assert_eq!(
        super::super::read_web_settings(&reloaded),
        Some(spec.clone())
    );

    // Inject an unknown trailing extension element and verify managed children remain ahead of it.
    let ws_id = PartId::new("word/webSettings.xml").unwrap();
    let ws_part = reloaded.part(&ws_id).unwrap().clone();
    let builder = crate::ops::WmlBuilder::for_part(&ws_part);
    let mut alloc = crate::tree::NodeIdAllocator::from_part(&ws_part);
    let mut ws_children = ws_part.root.children.to_vec();
    ws_children.push(crate::tree::OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "customExtStub",
        Vec::new(),
        Vec::new(),
    )));
    crate::package_edit::ensure_part(
        &mut reloaded,
        crate::tree::OoxmlPart {
            part_id: ws_id.clone(),
            content_type: ws_part.content_type.clone(),
            root: ws_part.root.with_children(ws_children),
        },
    )
    .unwrap();
    super::super::write_web_settings(&mut reloaded, &spec).expect("rewrite webSettings");
    let after = reloaded.part(&ws_id).unwrap();
    let last_local = after
        .root
        .children
        .last()
        .and_then(crate::tree::OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref());
    assert_eq!(last_local, Some("customExtStub"));
}
