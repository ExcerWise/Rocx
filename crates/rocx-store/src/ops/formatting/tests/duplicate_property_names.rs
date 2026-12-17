use super::*;

#[test]
fn rejects_duplicate_property_names_and_coalesces_explicit_additive_rtl() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:rtl/></w:rPr><w:t>Shalom</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&doc));
    let p0 = store.index().paragraphs()[0];
    let rev0 = store.revision();

    // Duplicate local_name in SetRunProperties rejected cleanly with InvalidArgs.
    let dup_run = store.transact([TreeDocOp::SetRunProperties {
        paragraph_id: p0,
        start: 0,
        end: 6,
        properties: vec![OoxmlProperty::flag("b"), OoxmlProperty::val("b", "0")],
    }]);
    assert!(matches!(dup_run, Err(StoreRejection::InvalidArgs(_))));

    // Duplicate additive property name ("rtl") also rejected cleanly.
    let dup_rtl = store.transact([TreeDocOp::SetRunProperties {
        paragraph_id: p0,
        start: 0,
        end: 6,
        properties: vec![OoxmlProperty::flag("rtl"), OoxmlProperty::flag("rtl")],
    }]);
    assert!(matches!(dup_rtl, Err(StoreRejection::InvalidArgs(_))));

    // Duplicate local_name in SetParagraphProperties and SetParagraphMarkProperties rejected cleanly.
    let dup_ppr = store.transact([TreeDocOp::SetParagraphProperties {
        paragraph_id: p0,
        properties: vec![
            OoxmlProperty::val("jc", "left"),
            OoxmlProperty::val("jc", "right"),
        ],
        suppress_line_numbers: None,
        suppress_auto_hyphens: None,
    }]);
    assert!(matches!(dup_ppr, Err(StoreRejection::InvalidArgs(_))));

    let dup_mark = store.transact([TreeDocOp::SetParagraphMarkProperties {
        paragraph_id: p0,
        properties: vec![
            OoxmlProperty::val("sz", "20"),
            OoxmlProperty::val("sz", "24"),
        ],
    }]);
    assert!(matches!(dup_mark, Err(StoreRejection::InvalidArgs(_))));

    assert_eq!(store.revision(), rev0);
    assert!(!store.can_undo());

    // SetRunProperties with [flag("rtl")] on a run already carrying <w:rtl/> emits exactly one <w:rtl/>.
    store
        .transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 0,
            end: 6,
            properties: vec![OoxmlProperty::flag("rtl")],
        }])
        .expect("explicit rtl on existing rtl succeeds");

    let p0_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
    let run_elem = p0_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap();
    let rpr_elem = run_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    let rtl_count = rpr_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("rtl"))
        .count();
    assert_eq!(rtl_count, 1, "expected exactly one <w:rtl/> element");
}

#[test]
fn formats_default_ns_properties_and_unlocked_inline_sdt_and_dir_wrappers() {
    // 1) Mutating an existing element in default-xmlns WML passes delta validation and D9.
    let default_ns_doc = format!(
        r#"<document xmlns="{WML_NS}"><body><p><pPr><jc val="left"/></pPr><r><rPr><sz val="20"/></rPr><t>Default</t></r></p></body></document>"#
    );
    let mut ns_store = TreeDocumentStore::new(make_pkg(&default_ns_doc));
    let p_ns = ns_store.index().paragraphs()[0];
    ns_store
        .transact([
            TreeDocOp::SetParagraphProperties {
                paragraph_id: p_ns,
                properties: vec![OoxmlProperty::val("jc", "center")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            },
            TreeDocOp::SetRunProperties {
                paragraph_id: p_ns,
                start: 0,
                end: 7,
                properties: vec![OoxmlProperty::val("sz", "28"), OoxmlProperty::flag("b")],
            },
        ])
        .expect("default-ns property edits must succeed delta validation");

    // 2) SetRunProperties descends into unlocked inline w:sdt and w:dir wrappers.
    let wrapped_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>Tag</w:t></w:r></w:sdtContent></w:sdt>
                <w:dir w:val="ltr"><w:r><w:t>Dir</w:t></w:r></w:dir>
            </w:p></w:body></w:document>"#
    );
    let mut wrap_store = TreeDocumentStore::new(make_pkg(&wrapped_doc));
    let p_wrap = wrap_store.index().paragraphs()[0];
    wrap_store
        .transact([TreeDocOp::SetRunProperties {
            paragraph_id: p_wrap,
            start: 1,
            end: 5,
            properties: vec![OoxmlProperty::flag("b")],
        }])
        .expect("SetRunProperties inside unlocked w:sdt + w:dir succeeds");
    let p_elem = find_element_in_part(wrap_store.package().main_part(), p_wrap).unwrap();
    let sdt = p_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sdt"))
        .unwrap();
    let sdt_content = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sdtContent"))
        .unwrap();
    assert_eq!(
        sdt_content.children.len(),
        2,
        "w:sdtContent run must split at offset 1"
    );
}

#[test]
fn set_run_language_updates_clears_sorts_schema_order_and_preserves_across_set_run_properties() {
    use crate::namespaces::property_order_rank;
    use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
    use crate::revision_view::project_final_paragraph_text;
    use crate::store::ImpactClass;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hello world</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&doc));
    let p0 = store.index().paragraphs()[0];

    // 1) Set w:lang (val, eastAsia, bidi) + w:noProof on [6, 11) ("world")
    let change = store
        .transact([TreeDocOp::SetRunLanguage {
            paragraph_id: p0,
            start: 6,
            end: 11,
            lang: Some(Some("de-DE".to_owned())),
            east_asia: Some(Some("ja-JP".to_owned())),
            bidi: Some(Some("ar-SA".to_owned())),
            no_proof: Some(true),
        }])
        .expect("set run language");
    assert_eq!(change.impact, ImpactClass::ParagraphLocal);

    let p_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
    assert_eq!(project_final_paragraph_text(p_elem), "Hello world");
    let runs: Vec<_> = p_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("r"))
        .collect();
    assert_eq!(runs.len(), 2);

    let rpr1 = runs[1]
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    let names1: Vec<&str> = rpr1
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    assert_eq!(names1, vec!["b", "noProof", "lang"]);
    // Verify CT_RPr ascending order
    let ranks: Vec<usize> = names1
        .iter()
        .map(|n| property_order_rank("rPr", &crate::namespaces::XmlNamespace::Wml, n).unwrap())
        .collect();
    assert!(ranks.windows(2).all(|w| w[0] < w[1]));

    let lang_elem = rpr1
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("lang"))
        .unwrap();
    assert_eq!(lang_elem.wml_attr("val"), Some("de-DE"));
    assert_eq!(lang_elem.wml_attr("eastAsia"), Some("ja-JP"));
    assert_eq!(lang_elem.wml_attr("bidi"), Some("ar-SA"));

    // 2) SetRunProperties on [6, 11) preserves both w:lang and w:noProof
    store
        .transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 6,
            end: 11,
            properties: vec![OoxmlProperty::flag("i")],
        }])
        .expect("SetRunProperties preserves w:lang and w:noProof");
    let p_after_rpr = find_element_in_part(store.package().main_part(), p0).unwrap();
    let r1_after = p_after_rpr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("r"))
        .nth(1)
        .unwrap();
    let rpr1_after = r1_after
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    let names_after: Vec<&str> = rpr1_after
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    assert_eq!(names_after, vec!["i", "noProof", "lang"]);

    // 3) Partial clear keeps remaining attr, full clear removes <w:lang> and <w:noProof/> cleanly
    store
        .transact([TreeDocOp::SetRunLanguage {
            paragraph_id: p0,
            start: 6,
            end: 11,
            lang: Some(None),
            east_asia: None,
            bidi: Some(None),
            no_proof: Some(false),
        }])
        .expect("partial clear keeps eastAsia");
    let p_partial = find_element_in_part(store.package().main_part(), p0).unwrap();
    let r1_partial = p_partial
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("r"))
        .nth(1)
        .unwrap();
    let rpr_partial = r1_partial
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert!(
        rpr_partial
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .all(|e| !e.is_wml("noProof"))
    );
    let lang_partial = rpr_partial
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("lang"))
        .unwrap();
    assert_eq!(lang_partial.wml_attr("val"), None);
    assert_eq!(lang_partial.wml_attr("eastAsia"), Some("ja-JP"));
    assert_eq!(lang_partial.wml_attr("bidi"), None);

    store
        .transact([TreeDocOp::SetRunLanguage {
            paragraph_id: p0,
            start: 6,
            end: 11,
            lang: None,
            east_asia: Some(None),
            bidi: None,
            no_proof: None,
        }])
        .expect("full clear removes <w:lang>");
    let p_cleared = find_element_in_part(store.package().main_part(), p0).unwrap();
    let r1_cleared = p_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("r"))
        .nth(1)
        .unwrap();
    let rpr_cleared = r1_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert!(
        rpr_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .all(|e| !e.is_wml("lang"))
    );

    // 4) Validation & D9 roundtrip
    assert!(matches!(
        store.transact([TreeDocOp::SetRunLanguage {
            paragraph_id: p0,
            start: 3,
            end: 3,
            lang: Some(Some("en-US".to_owned())),
            east_asia: None,
            bidi: None,
            no_proof: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::SetRunLanguage {
            paragraph_id: p0,
            start: 0,
            end: 5,
            lang: Some(Some("\0".to_owned())),
            east_asia: None,
            bidi: None,
            no_proof: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn r6_set_run_properties_accepts_and_preserves_rstyle_and_tab_alignment_num() {
    use crate::ops::{TabAlignment, TabLeader, TabStopWrite};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Styled</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&doc));
    let p0 = store.index().paragraphs()[0];

    store
        .transact([
            TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 6,
                properties: vec![OoxmlProperty::val("rStyle", "Emphasis")],
            },
            TreeDocOp::SetParagraphMarkProperties {
                paragraph_id: p0,
                properties: vec![OoxmlProperty::val("rStyle", "Emphasis")],
            },
            TreeDocOp::SetParagraphTabStops {
                paragraph_id: p0,
                stops: vec![TabStopWrite {
                    position_twips: 1440,
                    alignment: TabAlignment::Num,
                    leader: TabLeader::None,
                }],
                in_force_positions_twips: Vec::new(),
            },
        ])
        .expect("R6 rStyle and TabAlignment::Num must be accepted");

    // Omitting rStyle in a follow-up SetRunProperties must still preserve existing rStyle.
    store
        .transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 0,
            end: 6,
            properties: vec![OoxmlProperty::flag("b")],
        }])
        .expect("follow-up bold preserves rStyle");

    let xml = String::from_utf8(
        crate::serialize::serialize_ooxml_part(store.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(xml.contains(r#"<w:rStyle w:val="Emphasis"/>"#));
    assert!(xml.contains(r#"<w:b/>"#));
    assert!(xml.contains(r#"<w:tab w:pos="1440" w:val="num"/>"#));
}

#[test]
fn w14_rpr_children_sort_before_rpr_change_deterministically() {
    use crate::namespaces::{W14_NS, XmlNamespace};

    let doc = format!(
        concat!(
            r#"<w:document xmlns:w="{wml}" xmlns:w14="{w14}"><w:body><w:p><w:r><w:rPr>"#,
            r#"<w:rPrChange w:id="1" w:author="Ada"/>"#,
            r#"<w14:stylisticSets/>"#,
            r#"<w:sz w:val="24"/>"#,
            r#"<w14:numForm w14:val="oldStyle"/>"#,
            r#"<w:b/>"#,
            r#"<w14:ligatures w14:val="standardContextual"/>"#,
            r#"<w:rFonts w:ascii="Georgia"/>"#,
            r#"<w14:cntxtAlts w14:val="1"/>"#,
            r#"<w14:numSpacing w14:val="tabular"/>"#,
            r#"<w14:shadow/>"#,
            r#"<w14:unmodeled/>"#,
            r#"</w:rPr><w:t>Typo</w:t></w:r></w:p></w:body></w:document>"#
        ),
        wml = WML_NS,
        w14 = W14_NS,
    );
    let store = TreeDocumentStore::new(make_pkg(&doc));
    let p0 = store.index().paragraphs()[0];
    let p_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
    let rpr = p_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();

    let sorted = super::super::sort_property_children("rPr", rpr.children.to_vec());
    let names: Vec<(&str, &str)> = sorted
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| {
            let ns = if e.namespace == XmlNamespace::Wml {
                "w"
            } else if e.namespace == XmlNamespace::W14 {
                "w14"
            } else {
                "other"
            };
            (ns, e.local_name.as_ref())
        })
        .collect();

    assert_eq!(
        names,
        vec![
            ("w", "rFonts"),
            ("w", "b"),
            ("w", "sz"),
            ("w14", "shadow"),
            ("w14", "ligatures"),
            ("w14", "numForm"),
            ("w14", "numSpacing"),
            ("w14", "stylisticSets"),
            ("w14", "cntxtAlts"),
            ("w14", "unmodeled"),
            ("w", "rPrChange"),
        ]
    );
}

#[test]
fn run_typography_w14_and_variable_axes_roundtrip_undo_and_validate() {
    use rocx_contracts::{
        FontVariationCoord, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
        OpenTypeNumSpacing,
    };

    use crate::namespaces::{MC_NS, ROCX_EXT_NS, W14_NS, XmlNamespace};
    use crate::package_edit::validate_package_invariants;
    use crate::{read_rpr_opentype, read_rpr_variations};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Typography sample</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&doc));
    let p0 = store.index().paragraphs()[0];

    let target_ot = OpenTypeFeatureSettings {
        ligatures: Some(OpenTypeLigatures::StandardContextual),
        num_form: OpenTypeNumForm::OldStyle,
        num_spacing: OpenTypeNumSpacing::Tabular,
        contextual_alternates: Some(true),
        stylistic_sets: (1 << 0) | (1 << 3) | (1 << 19),
    };
    let target_vars = vec![
        FontVariationCoord::new(*b"wght", 650.0).unwrap(),
        FontVariationCoord::new(*b"wdth", 92.5).unwrap(),
    ];

    store
        .transact([TreeDocOp::SetRunTypography {
            paragraph_id: p0,
            start: 0,
            end: 10,
            opentype: Some(target_ot),
            variations: Some(target_vars.clone()),
            char_scale_pct: Some(Some(125)),
            kerning_min_half_pt: Some(Some(24)),
        }])
        .expect("SetRunTypography succeeds");

    validate_package_invariants(store.package()).expect("valid package after SetRunTypography");
    let root = &store.package().main_part().root;
    assert!(
        root.namespace_bindings()
            .iter()
            .any(|b| b.namespace == XmlNamespace::W14)
    );
    assert!(
        root.namespace_bindings()
            .iter()
            .any(|b| b.namespace.as_str() == ROCX_EXT_NS)
    );
    assert!(root.attr(&XmlNamespace::Mc, "Ignorable").is_some());

    let xml = String::from_utf8(
        crate::serialize::serialize_ooxml_part(store.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(xml.contains(W14_NS), "{xml}");
    assert!(xml.contains(ROCX_EXT_NS), "{xml}");
    assert!(xml.contains(MC_NS), "{xml}");
    assert!(xml.contains(r#"<w:w w:val="125"/>"#), "{xml}");
    assert!(xml.contains(r#"<w:kern w:val="24"/>"#), "{xml}");
    assert!(
        xml.contains(r#"<w14:ligatures w14:val="standardContextual"/>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w14:numForm w14:val="oldStyle"/>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w14:numSpacing w14:val="tabular"/>"#),
        "{xml}"
    );
    assert!(xml.contains(r#"<w14:cntxtAlts w14:val="1"/>"#), "{xml}");
    assert!(
        xml.contains(r#"<w14:styleSet w14:id="1" w14:val="on"/>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w14:styleSet w14:id="4" w14:val="on"/>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w14:styleSet w14:id="20" w14:val="on"/>"#),
        "{xml}"
    );
    assert!(xml.contains(r#"<rocx:fontVars><rocx:axis tag="wght" val="650"/><rocx:axis tag="wdth" val="92.5"/></rocx:fontVars>"#), "{xml}");

    // Save/reopen round-trip and read helpers.
    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    validate_package_invariants(&reopened).expect("reopened valid");
    let p_reopened = find_element_in_part(reopened.main_part(), p0).unwrap();
    let r0_rpr = p_reopened
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert_eq!(read_rpr_opentype(r0_rpr), target_ot);
    assert_eq!(read_rpr_variations(r0_rpr), target_vars);

    // Undo & Redo atomically.
    assert!(store.undo().is_some());
    validate_package_invariants(store.package()).expect("valid after undo");
    let p_undone = find_element_in_part(store.package().main_part(), p0).unwrap();
    let has_rpr_undone = p_undone
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("rPr"));
    assert!(!has_rpr_undone);

    assert!(store.redo().is_some());
    validate_package_invariants(store.package()).expect("valid after redo");
    let p_redone = find_element_in_part(store.package().main_part(), p0).unwrap();
    let r0_rpr_redone = p_redone
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert_eq!(read_rpr_opentype(r0_rpr_redone), target_ot);
    assert_eq!(read_rpr_variations(r0_rpr_redone), target_vars);

    // Clear back to defaults cleanly.
    store
        .transact([TreeDocOp::SetRunTypography {
            paragraph_id: p0,
            start: 0,
            end: 10,
            opentype: Some(OpenTypeFeatureSettings::default()),
            variations: Some(Vec::new()),
            char_scale_pct: Some(None),
            kerning_min_half_pt: Some(None),
        }])
        .expect("clear typography");
    let p_cleared = find_element_in_part(store.package().main_part(), p0).unwrap();
    let r0_cleared = p_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap();
    assert!(
        r0_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .all(|e| !e.is_wml("rPr"))
    );

    // Validation guards, SDT content locks, and revision markup rejection.
    verify_run_typography_guards(&mut store, p0);
}
