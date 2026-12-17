use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{OoxmlProperty, TreeDocOp, find_element_in_part};
use crate::package::OoxmlPackage;
use crate::store::TreeDocumentStore;
use crate::tree::OoxmlNode;

fn make_pkg(doc_xml: &str) -> OoxmlPackage {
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
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip fixture");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open fixture")
        .0
}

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

    let sorted = super::sort_property_children("rPr", rpr.children.to_vec());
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

fn verify_run_typography_guards(store: &mut TreeDocumentStore, p0: rocx_contracts::NodeId) {
    use rocx_contracts::{
        FontVariationCoord, MAX_VARIATION_AXES, OpenTypeFeatureSettings, OpenTypeLigatures,
    };
    assert!(matches!(
        store.transact([TreeDocOp::SetRunTypography {
            paragraph_id: p0,
            start: 0,
            end: 5,
            opentype: None,
            variations: None,
            char_scale_pct: Some(Some(601)),
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::SetRunTypography {
            paragraph_id: p0,
            start: 0,
            end: 5,
            opentype: None,
            variations: Some(vec![
                FontVariationCoord::new(*b"wght", 500.0).unwrap();
                MAX_VARIATION_AXES + 1
            ]),
            char_scale_pct: None,
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    let guarded_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:sdt>
      <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
      <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
    </w:sdt>
    <w:p><w:ins w:id="1" w:author="A"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
  </w:body>
</w:document>"#
    );
    let mut guarded = TreeDocumentStore::new(make_pkg(&guarded_xml));
    let locked_pid = guarded.index().paragraphs()[0];
    let rev_pid = guarded.index().paragraphs()[1];
    assert!(matches!(
        guarded.transact([TreeDocOp::SetRunTypography {
            paragraph_id: locked_pid,
            start: 0,
            end: 6,
            opentype: Some(OpenTypeFeatureSettings {
                ligatures: Some(OpenTypeLigatures::All),
                ..OpenTypeFeatureSettings::default()
            }),
            variations: None,
            char_scale_pct: None,
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::ContentControlLocked)
    ));
    assert!(matches!(
        guarded.transact([TreeDocOp::SetRunTypography {
            paragraph_id: rev_pid,
            start: 0,
            end: 7,
            opentype: Some(OpenTypeFeatureSettings {
                ligatures: Some(OpenTypeLigatures::Standard),
                ..OpenTypeFeatureSettings::default()
            }),
            variations: None,
            char_scale_pct: None,
            kerning_min_half_pt: None,
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
}

#[test]
fn drop_cap_split_update_and_remove_roundtrip_word_frame_pr_atomically() {
    use crate::{
        TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
        validate_package_invariants,
    };
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Lorem ipsum dolor</w:t></w:r></w:p>
    <w:p><w:r><w:t>e&#x0301;clair</w:t></w:r></w:p>
    <w:p><w:r><w:t>&#x1F469;&#x200D;&#x1F52C;Science</w:t></w:r></w:p>
    <w:p/>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
      <w:tr><w:tc><w:p/></w:tc></w:tr>
    </w:tbl>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let orig_paras = store.index().paragraphs().to_vec();
    let p_plain = orig_paras[0];
    let p_accent = orig_paras[1];
    let p_emoji = orig_paras[2];
    let p_empty = orig_paras[3];
    let p_cell_empty = orig_paras[4];

    // 1. Apply Dropped drop cap onto plain paragraph.
    let spec_drop = DropCapSpec {
        mode: DropCapMode::Dropped,
        lines: 3,
        distance_twips: 144,
        char_count: 1,
        font_family: Some("Georgia".to_owned()),
    };
    let change = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: spec_drop.clone(),
        }])
        .expect("apply drop cap on plain paragraph");
    assert_eq!(change.created_nodes.len(), 1);
    validate_package_invariants(store.package()).expect("valid package after apply");

    let frame_id = change.created_nodes[0];
    let paras_after = store.index().paragraphs().to_vec();
    assert_eq!(paras_after[0], frame_id);
    assert_eq!(paras_after[1], p_plain);

    let frame_el =
        find_element_in_part(store.package().main_part(), frame_id).expect("frame element");
    let body_el = find_element_in_part(store.package().main_part(), p_plain).expect("body element");
    assert_eq!(project_final_paragraph_text(frame_el), "L");
    assert_eq!(project_final_paragraph_text(body_el), "orem ipsum dolor");
    assert_eq!(read_drop_cap_spec(frame_el), Some(spec_drop.clone()));

    let xml_after =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(
        xml_after.contains(r#"w:dropCap="drop""#)
            && xml_after.contains(r#"w:lines="3""#)
            && xml_after.contains(r#"w:hSpace="144""#)
            && xml_after.contains(r#"w:wrap="around""#)
            && xml_after.contains(r#"w:vAnchor="text""#)
            && xml_after.contains(r#"w:hAnchor="text""#),
        "expected ECMA-376 framePr dropCap XML, got: {xml_after}"
    );

    // 2. Update char_count & mode on existing drop cap (targeting either frame or body).
    let spec_margin = DropCapSpec {
        mode: DropCapMode::InMargin,
        lines: 4,
        distance_twips: 72,
        char_count: 3,
        font_family: None,
    };
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: spec_margin.clone(),
        }])
        .expect("update drop cap to InMargin 3 chars");
    validate_package_invariants(store.package()).expect("valid package after update");

    let frame_updated =
        find_element_in_part(store.package().main_part(), frame_id).expect("updated frame");
    let body_updated =
        find_element_in_part(store.package().main_part(), p_plain).expect("updated body");
    assert_eq!(project_final_paragraph_text(frame_updated), "Lor");
    assert_eq!(project_final_paragraph_text(body_updated), "em ipsum dolor");
    assert_eq!(read_drop_cap_spec(frame_updated), Some(spec_margin.clone()));

    // 3. Remove drop cap atomically (merges runs back and deletes frame paragraph).
    let remove_change = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: frame_id,
            spec: DropCapSpec::default(),
        }])
        .expect("remove drop cap");
    assert_eq!(remove_change.deleted_nodes, vec![frame_id]);
    validate_package_invariants(store.package()).expect("valid package after remove");
    assert_eq!(store.index().paragraphs().len(), orig_paras.len());
    let restored =
        find_element_in_part(store.package().main_part(), p_plain).expect("restored body");
    assert_eq!(project_final_paragraph_text(restored), "Lorem ipsum dolor");

    // Undo remove restores the 3-char InMargin drop cap; undo update restores 1-char Dropped;
    // undo apply restores original; redo re-applies cleanly.
    assert!(store.undo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), frame_id).unwrap()
        ),
        "Lor"
    );
    assert!(store.redo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p_plain).unwrap()
        ),
        "Lorem ipsum dolor"
    );

    // 4. Multi-codepoint accented letter and ZWJ emoji grapheme cluster splitting.
    let ch_acc = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_accent,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 2,
                distance_twips: 0,
                char_count: 1,
                font_family: None,
            },
        }])
        .expect("accented grapheme drop cap");
    let f_acc = find_element_in_part(store.package().main_part(), ch_acc.created_nodes[0]).unwrap();
    let b_acc = find_element_in_part(store.package().main_part(), p_accent).unwrap();
    assert_eq!(project_final_paragraph_text(f_acc), "e\u{0301}");
    assert_eq!(project_final_paragraph_text(b_acc), "clair");

    let ch_em = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_emoji,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 2,
                distance_twips: 0,
                char_count: 1,
                font_family: None,
            },
        }])
        .expect("emoji grapheme drop cap");
    let f_em = find_element_in_part(store.package().main_part(), ch_em.created_nodes[0]).unwrap();
    let b_em = find_element_in_part(store.package().main_part(), p_emoji).unwrap();
    assert_eq!(
        project_final_paragraph_text(f_em),
        "\u{1F469}\u{200D}\u{1F52C}"
    );
    assert_eq!(project_final_paragraph_text(b_em), "Science");

    // 5. Reject empty body paragraph and empty table-cell paragraph cleanly.
    assert!(
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_empty,
                spec: spec_drop.clone(),
            }])
            .is_err()
    );
    assert!(
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_cell_empty,
                spec: spec_drop,
            }])
            .is_err()
    );
    validate_package_invariants(store.package()).expect("final package valid");
}

#[test]
fn drop_cap_rejects_locked_sdt_revisions_and_handles_standalone() {
    use crate::{
        TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
        validate_package_invariants,
    };
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
    <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
    <w:p><w:ins w:id="1" w:author="A"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let paras = store.index().paragraphs().to_vec();
    let p_short = paras[0];
    let p_locked = paras[1];
    let p_rev = paras[2];

    // Char count covering entire short paragraph converts in-place into standalone drop cap.
    let standalone_spec = DropCapSpec {
        mode: DropCapMode::Dropped,
        lines: 2,
        distance_twips: 72,
        char_count: 5,
        font_family: None,
    };
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_short,
            spec: standalone_spec.clone(),
        }])
        .expect("standalone drop cap");
    let p_short_el = find_element_in_part(store.package().main_part(), p_short).unwrap();
    assert_eq!(read_drop_cap_spec(p_short_el), Some(standalone_spec));

    // Reducing standalone char_count splits out a following body paragraph, then Mode::None clears.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_short,
            spec: DropCapSpec {
                mode: DropCapMode::InMargin,
                lines: 3,
                distance_twips: 0,
                char_count: 1,
                font_family: Some("Times New Roman".to_owned()),
            },
        }])
        .expect("split standalone drop cap");
    let split_paras = store.index().paragraphs().to_vec();
    assert_eq!(split_paras.len(), paras.len() + 1);
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_short,
            spec: DropCapSpec::default(),
        }])
        .expect("merge back standalone drop cap");
    assert_eq!(store.index().paragraphs().len(), paras.len());
    let restored = find_element_in_part(store.package().main_part(), split_paras[1]).unwrap();
    assert_eq!(project_final_paragraph_text(restored), "Hello");

    // Reject locked SDT and tracked changes.
    assert!(matches!(
        store.transact([TreeDocOp::SetDropCap {
            paragraph_id: p_locked,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                ..DropCapSpec::default()
            },
        }]),
        Err(StoreRejection::ContentControlLocked)
    ));
    assert!(matches!(
        store.transact([TreeDocOp::SetDropCap {
            paragraph_id: p_rev,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                ..DropCapSpec::default()
            },
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
    validate_package_invariants(store.package()).expect("final package valid");
}

#[test]
fn drop_cap_pairing_skips_range_and_proof_markers_between_frame_and_body() {
    use crate::{
        TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
        validate_package_invariants,
    };
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="0" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
      <w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/></w:rPr><w:t>L</w:t></w:r>
    </w:p>
    <w:bookmarkStart w:id="0" w:name="_GoBack"/>
    <w:bookmarkEnd w:id="0"/>
    <w:proofErr w:type="spellStart"/>
    <w:p><w:r><w:t>orem ipsum</w:t></w:r></w:p>
    <w:proofErr w:type="spellEnd"/>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let paras = store.index().paragraphs().to_vec();
    assert_eq!(paras.len(), 2);
    let frame_id = paras[0];
    let body_id = paras[1];

    // Update targeting body_id must pair across intervening markers (not create a 3rd para).
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: body_id,
            spec: DropCapSpec {
                mode: DropCapMode::InMargin,
                lines: 4,
                distance_twips: 72,
                char_count: 3,
                font_family: None,
            },
        }])
        .expect("update paired drop cap across markers");
    assert_eq!(store.index().paragraphs().len(), 2);
    let frame_el = find_element_in_part(store.package().main_part(), frame_id).unwrap();
    let body_el = find_element_in_part(store.package().main_part(), body_id).unwrap();
    assert_eq!(project_final_paragraph_text(frame_el), "Lor");
    assert_eq!(project_final_paragraph_text(body_el), "em ipsum");
    assert_eq!(
        read_drop_cap_spec(frame_el).map(|s| s.mode),
        Some(DropCapMode::InMargin)
    );

    // Removing targeting body_id must merge frame back into body and delete frame_id.
    let rm = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: body_id,
            spec: DropCapSpec::default(),
        }])
        .expect("remove paired drop cap across markers");
    assert_eq!(rm.deleted_nodes, vec![frame_id]);
    assert_eq!(store.index().paragraphs().len(), 1);
    let merged = find_element_in_part(store.package().main_part(), body_id).unwrap();
    assert_eq!(project_final_paragraph_text(merged), "Lorem ipsum");
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn drop_cap_shrink_and_remove_strip_frame_font_override_from_restored_body_chars() {
    use crate::{TreeDocumentStore, project_final_paragraph_text, validate_package_invariants};
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Lorem ipsum</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/></w:rPr><w:t>Calibri text</w:t></w:r></w:p>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let paras = store.index().paragraphs().to_vec();
    let p_plain = paras[0];
    let p_calibri = paras[1];

    let has_rfonts = |para: &crate::OoxmlElement, family: &str| -> bool {
        para.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .any(|r| {
                r.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.is_wml("rPr"))
                    .any(|rpr| {
                        rpr.children
                            .iter()
                            .filter_map(OoxmlNode::as_element)
                            .any(|rf| rf.is_wml("rFonts") && rf.wml_attr("ascii") == Some(family))
                    })
            })
    };

    // 1. 3-char Georgia drop cap on unstyled paragraph -> shrink to 1 char.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 3,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("apply 3-char Georgia drop cap");
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 1,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("shrink drop cap to 1 char");
    let body_after_shrink = find_element_in_part(store.package().main_part(), p_plain).unwrap();
    assert_eq!(
        project_final_paragraph_text(body_after_shrink),
        "orem ipsum"
    );
    assert!(
        !has_rfonts(body_after_shrink, "Georgia"),
        "restored body characters 'or' must not retain Georgia rFonts after shrinking drop cap"
    );

    // Removing drop cap must also strip Georgia from restored 'L'.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: DropCapSpec::default(),
        }])
        .expect("remove drop cap");
    let body_after_remove = find_element_in_part(store.package().main_part(), p_plain).unwrap();
    assert_eq!(
        project_final_paragraph_text(body_after_remove),
        "Lorem ipsum"
    );
    assert!(
        !has_rfonts(body_after_remove, "Georgia"),
        "restored 'L' must not retain Georgia rFonts after removing drop cap"
    );

    // 2. Paragraph whose normal body runs use Calibri -> Georgia drop cap -> shrink & remove restores Calibri.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_calibri,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 3,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("apply 3-char Georgia drop cap on Calibri para");
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_calibri,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 1,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("shrink Calibri drop cap to 1 char");
    let calibri_shrunk = find_element_in_part(store.package().main_part(), p_calibri).unwrap();
    assert!(!has_rfonts(calibri_shrunk, "Georgia"));
    assert!(has_rfonts(calibri_shrunk, "Calibri"));
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn clear_paragraph_mark_typography_strips_w14_and_font_vars_preserving_ppr() {
    use crate::namespaces::{MC_NS, ROCX_EXT_NS, W14_NS};
    use crate::{
        TreeDocumentStore, read_rpr_opentype, read_rpr_variations, validate_package_invariants,
    };
    use rocx_contracts::OpenTypeFeatureSettings;

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}" mc:Ignorable="w14 rocx">
  <w:body>
    <w:p>
      <w:pPr>
        <w:jc w:val="center"/>
        <w:rPr>
          <w:b/>
          <w:w w:val="120"/>
          <w14:ligatures w14:val="standard"/>
          <rocx:fontVars><rocx:axis tag="wght" val="650"/></rocx:fontVars>
        </w:rPr>
      </w:pPr>
    </w:p>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let p0 = store.index().paragraphs()[0];
    store
        .transact([
            TreeDocOp::SetParagraphMarkProperties {
                paragraph_id: p0,
                properties: Vec::new(),
            },
            TreeDocOp::ClearParagraphMarkTypography { paragraph_id: p0 },
        ])
        .expect("clear paragraph mark props and typography");
    let p0_el = find_element_in_part(store.package().main_part(), p0).unwrap();
    let ppr = p0_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .expect("pPr preserved for w:jc");
    assert!(
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("jc"))
    );
    let mark_rpr = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"));
    assert!(
        mark_rpr.is_none_or(|el| {
            read_rpr_opentype(el) == OpenTypeFeatureSettings::default()
                && read_rpr_variations(el).is_empty()
                && el.children.is_empty()
        }),
        "expected empty mark rPr stripped, got: {mark_rpr:?}"
    );
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn set_document_language_matches_per_paragraph_and_enforces_locks_and_scales_linearly() {
    use crate::{TreeDocumentStore, validate_package_invariants};

    let doc_head = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#
    );
    let xml = format!(
            "{doc_head}<w:body>
    <w:p><w:r><w:t>Hello</w:t></w:r><w:hyperlink r:id=\"rId1\"><w:r><w:t>Link</w:t></w:r></w:hyperlink></w:p>
    <w:p/>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:rPr><w:lang w:val=\"de-DE\" w:bidi=\"ar-SA\"/><w:noProof/></w:rPr><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body></w:document>"
        );
    let mut store_doc = TreeDocumentStore::new(make_pkg(&xml));
    let mut store_ref = TreeDocumentStore::new(make_pkg(&xml));

    let per_para_ops: Vec<TreeDocOp> = store_ref
        .index()
        .paragraphs()
        .iter()
        .filter_map(|&pid| {
            let p = find_element_in_part(store_ref.package().main_part(), pid)?;
            let len = crate::ops::text::paragraph_utf16_len(p);
            (len > 0).then(|| TreeDocOp::SetRunLanguage {
                paragraph_id: pid,
                start: 0,
                end: len,
                lang: Some(Some("en-GB".to_owned())),
                east_asia: None,
                bidi: Some(None),
                no_proof: Some(false),
            })
        })
        .collect();
    store_ref.transact(per_para_ops).expect("per-para ops");

    let change = store_doc
        .transact([TreeDocOp::SetDocumentLanguage {
            lang: Some(Some("en-GB".to_owned())),
            east_asia: None,
            bidi: Some(None),
            no_proof: Some(false),
        }])
        .expect("single-pass set document language");
    assert_eq!(change.dirty_nodes.len(), 2);
    assert_eq!(
        String::from_utf8(crate::serialize_ooxml_part(store_doc.package().main_part()).unwrap())
            .unwrap(),
        String::from_utf8(crate::serialize_ooxml_part(store_ref.package().main_part()).unwrap())
            .unwrap()
    );

    let locked_xml = format!(
            "{doc_head}<w:body>
    <w:sdt><w:sdtPr><w:lock w:val=\"sdtContentLocked\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
  </w:body></w:document>"
        );
    let mut locked_store = TreeDocumentStore::new(make_pkg(&locked_xml));
    assert!(matches!(
        locked_store.transact([TreeDocOp::SetDocumentLanguage {
            lang: Some(Some("en-GB".to_owned())),
            east_asia: None,
            bidi: None,
            no_proof: None,
        }]),
        Err(crate::StoreRejection::ContentControlLocked)
    ));

    let mut many_body = String::new();
    for idx in 0..2000 {
        many_body.push_str(&format!("<w:p><w:r><w:t>Paragraph {idx}</w:t></w:r></w:p>"));
    }
    let many_xml = format!("{doc_head}<w:body>{many_body}</w:body></w:document>");
    let mut many_store = TreeDocumentStore::new(make_pkg(&many_xml));
    let start = std::time::Instant::now();
    let bulk_change = many_store
        .transact([TreeDocOp::SetDocumentLanguage {
            lang: Some(Some("en-GB".to_owned())),
            east_asia: None,
            bidi: None,
            no_proof: None,
        }])
        .expect("bulk 2000 para set document language");
    assert_eq!(bulk_change.dirty_nodes.len(), 2000);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "expected linear SetDocumentLanguage on 2000 paragraphs, took {:?}",
        start.elapsed()
    );
    validate_package_invariants(many_store.package()).expect("valid 2000-para package");
}

#[test]
fn set_emphasis_mark_and_undo_preserve_schema_order() {
    use crate::validate_package_invariants;
    let doc_head = format!(r#"<w:document xmlns:w="{WML_NS}">"#);
    let xml = format!(
        "{doc_head}<w:body><w:p><w:r><w:rPr><w:b/><w:sz w:val=\"24\"/></w:rPr><w:t>漢字テスト</w:t></w:r></w:p></w:body></w:document>"
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let pid = store.index().paragraphs()[0];
    store
        .transact([TreeDocOp::SetEmphasisMark {
            paragraph_id: pid,
            start: 0,
            end: 2,
            mark: rocx_contracts::EmphasisMark::Dot,
        }])
        .expect("apply dot emphasis mark");
    let after_dot =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(after_dot.contains(r#"<w:em w:val="dot"/>"#));
    validate_package_invariants(store.package()).expect("valid after dot");

    store
        .transact([TreeDocOp::SetEmphasisMark {
            paragraph_id: pid,
            start: 0,
            end: 2,
            mark: rocx_contracts::EmphasisMark::UnderDot,
        }])
        .expect("replace with underDot");
    let after_under =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(after_under.contains(r#"<w:em w:val="underDot"/>"#));
    assert!(!after_under.contains(r#"w:val="dot""#));

    store
        .transact([TreeDocOp::SetEmphasisMark {
            paragraph_id: pid,
            start: 0,
            end: 2,
            mark: rocx_contracts::EmphasisMark::None,
        }])
        .expect("clear emphasis mark");
    let after_none =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!after_none.contains("<w:em"));
    validate_package_invariants(store.package()).expect("valid after none");

    assert!(store.undo().is_some());
    let undone_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(undone_xml.contains(r#"<w:em w:val="underDot"/>"#));
    assert!(store.redo().is_some());
    let redone_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!redone_xml.contains("<w:em"));
}

#[test]
fn insert_update_remove_ruby_and_undo_roundtrip() {
    use crate::{NodeKind, validate_package_invariants};
    let doc_head = format!(r#"<w:document xmlns:w="{WML_NS}">"#);
    let xml = format!(
        "{doc_head}<w:body><w:p><w:r><w:t>東京タワー</w:t></w:r></w:p></w:body></w:document>"
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let pid = store.index().paragraphs()[0];

    let change = store
        .transact([TreeDocOp::InsertRuby {
            paragraph_id: pid,
            start: 0,
            end: 2,
            spec: rocx_contracts::RubySpec {
                rt_text: "とうきょう".to_owned(),
                base_text: None,
                align: rocx_contracts::RubyAlign::DistributeSpace,
                hps: 10,
                hps_raise: 18,
                hps_base_text: 20,
                lid: "ja-JP".to_owned(),
            },
        }])
        .expect("insert ruby from selection");
    validate_package_invariants(store.package()).expect("valid after insert ruby");
    let inserted_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(inserted_xml.contains("<w:ruby>"));
    assert!(inserted_xml.contains("とうきょう"));
    assert!(inserted_xml.contains("東京"));
    let ruby_node_id = *change
        .created_nodes
        .iter()
        .find(|nid| {
            find_element_in_part(store.package().main_part(), **nid)
                .is_some_and(|e| e.kind == NodeKind::Ruby)
        })
        .expect("created ruby NodeId");

    store
        .transact([TreeDocOp::UpdateRuby {
            paragraph_id: pid,
            ruby_node_id,
            spec: rocx_contracts::RubySpec {
                rt_text: "トウキョウ".to_owned(),
                base_text: None,
                align: rocx_contracts::RubyAlign::Center,
                hps: 12,
                hps_raise: 20,
                hps_base_text: 22,
                lid: "ja-JP".to_owned(),
            },
        }])
        .expect("update ruby");
    validate_package_invariants(store.package()).expect("valid after update ruby");
    let updated_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(updated_xml.contains(r#"<w:rubyAlign w:val="center"/>"#));
    assert!(updated_xml.contains("トウキョウ"));
    assert!(updated_xml.contains("東京"));

    store
        .transact([TreeDocOp::RemoveRuby {
            paragraph_id: pid,
            ruby_node_id,
        }])
        .expect("remove ruby");
    validate_package_invariants(store.package()).expect("valid after remove ruby");
    let removed_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!removed_xml.contains("<w:ruby>"));
    assert!(removed_xml.contains("東京"));
    assert!(removed_xml.contains("タワー"));

    assert!(store.undo().is_some());
    let after_undo_remove =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(after_undo_remove.contains("<w:ruby>"));
    assert!(store.redo().is_some());
    let after_redo_remove =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!after_redo_remove.contains("<w:ruby>"));
}

#[test]
fn remove_ruby_with_surrounding_run_content_allocates_unique_node_ids() {
    use crate::{NodeKind, validate_package_invariants};
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>a</w:t><w:ruby><w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr><w:rt><w:r><w:t>rt</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase></w:ruby><w:t>b</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let pid = store.index().paragraphs()[0];
    let para = find_element_in_part(store.package().main_part(), pid).unwrap();
    let run = para.children[0].as_element().unwrap();
    let ruby_node_id = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Ruby)
        .expect("ruby element")
        .id;

    store
        .transact([TreeDocOp::RemoveRuby {
            paragraph_id: pid,
            ruby_node_id,
        }])
        .expect("remove ruby with surrounding run content must not duplicate NodeIds");
    validate_package_invariants(store.package()).expect("valid package after split unwrap");
    let after_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!after_xml.contains("<w:ruby>"));
    assert!(after_xml.contains(">a<"));
    assert!(after_xml.contains(">base<"));
    assert!(after_xml.contains(">b<"));
    assert_eq!(after_xml.matches("<w:b/>").count(), 2);

    assert!(store.undo().is_some());
    validate_package_invariants(store.package()).expect("valid after undo");
    assert!(store.redo().is_some());
    validate_package_invariants(store.package()).expect("valid after redo");
}
