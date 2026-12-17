use super::*;

#[test]
fn insert_index_persists_escaped_entry_type_and_non_default_separator() {
    use crate::serialize::serialize_ooxml_part;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];

    store
        .transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: Some(p0),
            columns: 3,
            heading_letter: false,
            run_in: true,
            entry_type: Some(r#"A"B\C"#.to_owned()),
            separator: Some(r#" :: "\"#.to_owned()),
            paragraphs: Vec::new(),
        }])
        .expect("insert index with escaped switches");

    let xml_custom =
        String::from_utf8(serialize_ooxml_part(store.package().main_part()).unwrap()).unwrap();
    assert!(
        xml_custom.contains(
            r#"INDEX \c &quot;3&quot; \r \f &quot;A\&quot;B\\C&quot; \e &quot; :: \&quot;\\&quot;"#
        ),
        "expected escaped \\f and \\e in XML, got: {xml_custom}"
    );

    // Default separator ", " omits \e switch.
    store
        .transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: Some(p0),
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: None,
            separator: Some(", ".to_owned()),
            paragraphs: Vec::new(),
        }])
        .expect("insert index with default separator");
    let xml_default =
        String::from_utf8(serialize_ooxml_part(store.package().main_part()).unwrap()).unwrap();
    assert!(
        xml_default.contains(r#"INDEX \c &quot;2&quot; \h &quot;A&quot; "#),
        "default separator must not emit \\e, got: {xml_default}"
    );
}

#[test]
fn insert_citation_ignores_deleted_or_unknown_tags_for_ieee_index() {
    use crate::bibliography::{BibAuthor, BibSource, BibSourceType};
    use crate::store::{LifecycleOp, TransactionOptions, TreePackageStore};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:fldSimple w:instr=" CITATION DeletedTag \l 1033 "><w:r><w:t>[1]</w:t></w:r></w:fldSimple>
                        <w:r><w:t xml:space="preserve"> after stale </w:t></w:r>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreePackageStore::new(pkg_from_doc_xml(&doc));
    let src_a = BibSource {
        tag: "ValidA".to_owned(),
        source_type: BibSourceType::Book,
        title: "First Valid".to_owned(),
        authors: vec![BibAuthor {
            first: "Alice".to_owned(),
            middle: String::new(),
            last: "Valid".to_owned(),
            corporate: None,
        }],
        year: "2023".to_owned(),
        ..BibSource::default()
    };
    let src_b = BibSource {
        tag: "ValidB".to_owned(),
        source_type: BibSourceType::Book,
        title: "Second Valid".to_owned(),
        authors: vec![BibAuthor {
            first: "Bob".to_owned(),
            middle: String::new(),
            last: "Second".to_owned(),
            corporate: None,
        }],
        year: "2024".to_owned(),
        ..BibSource::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::UpsertBibSource { source: src_a },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::UpsertBibSource { source: src_b },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCitationStyle {
                style: rocx_contracts::CitationStyle::Ieee,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let p0 = store.body().index().paragraphs()[0];
    let offset_end = project_final_paragraph_text(
        find_element_in_part(store.package().main_part(), p0).unwrap(),
    )
    .encode_utf16()
    .count();
    store
        .transact_story(
            crate::StoryScope::Body,
            [TreeDocOp::InsertCitation {
                paragraph_id: p0,
                offset: offset_end,
                tag: "ValidA".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert ValidA");
    let after_a = project_final_paragraph_text(
        find_element_in_part(store.package().main_part(), p0).unwrap(),
    );
    assert!(
        after_a.ends_with("[1]"),
        "ValidA must settle to [1] ignoring DeletedTag, got: {after_a}"
    );

    let offset_b = after_a.encode_utf16().count();
    store
        .transact_story(
            crate::StoryScope::Body,
            [TreeDocOp::InsertCitation {
                paragraph_id: p0,
                offset: offset_b,
                tag: "ValidB".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert ValidB");
    let after_b = project_final_paragraph_text(
        find_element_in_part(store.package().main_part(), p0).unwrap(),
    );
    assert!(
        after_b.ends_with("[2]"),
        "ValidB must settle to [2] ignoring DeletedTag, got: {after_b}"
    );
}

#[test]
fn insert_citation_parses_switch_before_tag_and_scans_all_parts_for_ieee() {
    use rocx_contracts::PartId;

    use crate::bibliography::{BibAuthor, BibSource, BibSourceType};
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, REL_TYPE_FOOTNOTES, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::store::{LifecycleOp, NoteKind, StoryScope, TransactionOptions, TreePackageStore};

    // Main body has switch-before-tag `CITATION \l 1033 Alpha19` plus split instrText
    // `CITATION \p "12-15" \l 1033 \t Beta20`; footnote inserts `Gamma21` and must get [3].
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:fldSimple w:instr=" CITATION \l 1033 Alpha19 "><w:r><w:t>[1]</w:t></w:r></w:fldSimple>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> CITATION \p &quot;12-15&quot; \l 1033 </w:instrText></w:r>
                        <w:r><w:instrText xml:space="preserve"> \t Beta20 </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>[2]</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:t xml:space="preserve">Note </w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut store = TreePackageStore::new(pkg);

    for (tag, last, year) in [
        ("Alpha19", "Alpha", "2019"),
        ("Beta20", "Beta", "2020"),
        ("Gamma21", "Gamma", "2021"),
    ] {
        let source = BibSource {
            tag: tag.to_owned(),
            source_type: BibSourceType::Book,
            title: format!("{tag} Title"),
            authors: vec![BibAuthor {
                first: "A".to_owned(),
                middle: String::new(),
                last: last.to_owned(),
                corporate: None,
            }],
            year: year.to_owned(),
            ..BibSource::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::UpsertBibSource { source },
                TransactionOptions::interactive(),
            )
            .unwrap();
    }
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCitationStyle {
                style: rocx_contracts::CitationStyle::Ieee,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let fn_scope = StoryScope::NotesPart {
        note_kind: NoteKind::Footnote,
    };
    let fn_p = store
        .package()
        .part(&PartId::new("word/footnotes.xml").unwrap())
        .unwrap()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("footnote") && e.wml_attr("id") == Some("1"))
        .flat_map(|e| e.children.iter().filter_map(OoxmlNode::as_element))
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;

    store
        .transact_story(
            fn_scope,
            [TreeDocOp::InsertCitation {
                paragraph_id: fn_p,
                offset: 5,
                tag: "Gamma21".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert Gamma21 in footnote");
    let fn_part = store
        .package()
        .part(&PartId::new("word/footnotes.xml").unwrap())
        .unwrap();
    let fn_text = project_final_paragraph_text(find_element_in_part(fn_part, fn_p).unwrap());
    assert_eq!(fn_text, "Note [3]");
}

#[test]
fn latex_omml_round_trip_covers_constructs_and_rejects_adversarial_inputs() {
    use crate::latex_omml::omml_to_latex;
    use crate::store::TransactionOptions;
    use crate::tree::validate_part;

    assert_latex_constructs_and_bounds();

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
                <w:body>
                    <w:p><w:r><w:t xml:space="preserve">Eq: </w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];

    let ins = store
        .transact([TreeDocOp::InsertEquation {
            paragraph_id: p0,
            offset: 4,
            equation: EquationInput::Latex {
                source: r"\frac{a}{b}".to_owned(),
                display: false,
            },
        }])
        .expect("InsertEquation Latex");
    let eq_id = ins.created_nodes[0];
    validate_part(store.package().main_part()).expect("valid after insert");
    assert_d9_parity(store.package());

    store
        .transact_with(TransactionOptions::interactive(), |tx| {
            tx.apply(&TreeDocOp::UpdateEquation {
                equation_id: eq_id,
                equation: EquationInput::Latex {
                    source: r"\int_0^\infty e^{-x} dx".to_owned(),
                    display: true,
                },
            })
        })
        .expect("UpdateEquation Latex");
    let updated_eq = find_element_in_part(store.package().main_part(), eq_id).expect("eq kept id");
    assert_eq!(updated_eq.local_name.as_ref(), "oMathPara");
    assert!(omml_to_latex(updated_eq).contains(r"\int"));
    assert_d9_parity(store.package());

    store.undo().expect("undo UpdateEquation");
    let undone_eq = find_element_in_part(store.package().main_part(), eq_id).expect("eq undone");
    assert_eq!(undone_eq.local_name.as_ref(), "oMath");
    assert_eq!(omml_to_latex(undone_eq), r"\frac{a}{b}");

    store.redo().expect("redo UpdateEquation");
    let redone_eq = find_element_in_part(store.package().main_part(), eq_id).expect("eq redone");
    assert_eq!(redone_eq.local_name.as_ref(), "oMathPara");

    assert_update_equation_protections();
    assert_inner_omath_promotion_update();
}

#[test]
fn linear_equation_supports_display_omath_para_round_trip() {
    use crate::tree::validate_part;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}"><w:body><w:p/></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let pid = store.index().paragraphs()[0];
    store
        .transact([TreeDocOp::InsertEquation {
            paragraph_id: pid,
            offset: 0,
            equation: EquationInput::Linear {
                text: "E = mc^2".to_owned(),
                display: true,
            },
        }])
        .expect("insert linear display equation");
    let p_el = find_element_in_part(store.package().main_part(), pid).expect("p elem");
    let eq = p_el.children[0].as_element().expect("eq elem");
    let eq_id = eq.id;
    assert_eq!(eq.local_name.as_ref(), "oMathPara");
    validate_part(store.package().main_part()).expect("valid linear display equation");

    store
        .transact([TreeDocOp::UpdateEquation {
            equation_id: eq_id,
            equation: EquationInput::Linear {
                text: "a + b".to_owned(),
                display: false,
            },
        }])
        .expect("downgrade to inline linear equation");
    let inline_eq = find_element_in_part(store.package().main_part(), eq_id).expect("inline eq");
    assert_eq!(inline_eq.local_name.as_ref(), "oMath");
    validate_part(store.package().main_part()).expect("valid inline linear equation");
}

#[test]
fn task_5_1_safe_keywords_allowed_and_disallowed_keywords_blocked() {
    use super::super::DISALLOWED_FIELD_KEYWORDS;

    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let pid = store.index().paragraphs()[0];

    let new_safe_instrs = [
        "IF 1 = 1 \"Yes\" \"No\"",
        "COMPARE 2 > 1",
        "SET Flag \"Ok\"",
        "DOCVARIABLE ProjectCode",
        "QUOTE \"hello\"",
        "NUMWORDS",
        "NUMCHARS",
        "EDITTIME",
        "REVNUM",
        "FILESIZE \\k",
        "TEMPLATE \\p",
        "PRINTDATE \\@ \"yyyy-MM-dd\"",
        "USERNAME",
        "USERINITIALS",
        "USERADDRESS",
        "TA \\l \"Roe v. Wade\" \\c 1",
        "TOA \\c 1 \\h \\p",
        "LISTNUM LegalDefault \\l 2 \\s 1",
        "AUTONUM",
        "AUTONUMLGL \\e",
        "AUTONUMOUT",
        "SYMBOL 65 \\f \"Symbol\" \\s 12 \\a",
        "EQ \\f(1,2)",
        "DISPLAYBARCODE \"https://example.com\" QR",
        "BARCODE \"123456\" CODE128",
    ];
    for instr in new_safe_instrs {
        store
            .transact([TreeDocOp::InsertComplexField {
                paragraph_id: pid,
                offset: 0,
                instruction: instr.to_owned(),
                result: Some("x".to_owned()),
            }])
            .unwrap_or_else(|e| panic!("expected safe field {instr:?} to be allowed, got {e:?}"));
    }

    for blocked in DISALLOWED_FIELD_KEYWORDS {
        let err = store.transact([TreeDocOp::InsertComplexField {
            paragraph_id: pid,
            offset: 0,
            instruction: format!("{blocked} payload"),
            result: None,
        }]);
        assert!(
            matches!(err, Err(StoreRejection::InvalidArgs(_))),
            "disallowed keyword {blocked} must be rejected, got {err:?}"
        );
    }
}

#[test]
fn doc_variables_round_trip_via_store_op_and_undo_redo() {
    use super::super::read_doc_variables;

    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    assert!(read_doc_variables(store.package()).is_empty());

    store
        .transact([TreeDocOp::SetDocVariable {
            name: "Client".to_owned(),
            value: Some("Northwind".to_owned()),
        }])
        .expect("set Client docVar");
    assert_eq!(
        read_doc_variables(store.package())
            .get("Client")
            .map(String::as_str),
        Some("Northwind")
    );

    store
        .transact([TreeDocOp::SetDocVariable {
            name: "Client".to_owned(),
            value: Some("Contoso".to_owned()),
        }])
        .expect("update Client docVar");
    assert_eq!(
        read_doc_variables(store.package())
            .get("Client")
            .map(String::as_str),
        Some("Contoso")
    );

    store
        .transact([TreeDocOp::SetDocVariable {
            name: "Client".to_owned(),
            value: None,
        }])
        .expect("delete Client docVar");
    assert!(!read_doc_variables(store.package()).contains_key("Client"));
    assert_d9_parity(store.package());

    store.undo().expect("undo delete");
    assert_eq!(
        read_doc_variables(store.package())
            .get("Client")
            .map(String::as_str),
        Some("Contoso")
    );
    store.redo().expect("redo delete");
    assert!(!read_doc_variables(store.package()).contains_key("Client"));

    assert!(matches!(
        store.transact([TreeDocOp::SetDocVariable {
            name: "   ".to_owned(),
            value: Some("x".to_owned()),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn insert_legacy_form_fields_round_trip_and_macros_remain_inert() {
    use super::super::{LegacyFormFieldKind, LegacyFormFieldSpec};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Start</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let pid = crate::ops::section::find_body(store.package().main_part())
        .unwrap()
        .children
        .iter()
        .filter_map(crate::tree::OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;

    store
        .transact([
            TreeDocOp::InsertLegacyFormField {
                paragraph_id: pid,
                offset: 5,
                spec: LegacyFormFieldSpec {
                    name: Some("FullName".to_owned()),
                    enabled: true,
                    calc_on_exit: true,
                    help_text: Some("Enter full name".to_owned()),
                    status_text: Some("Full name".to_owned()),
                    kind: LegacyFormFieldKind::TextInput {
                        default_text: Some("Jane Doe".to_owned()),
                        max_length: Some(40),
                        format: Some("TitleCase".to_owned()),
                        text_type: Some("regular".to_owned()),
                    },
                },
            },
            TreeDocOp::InsertLegacyFormField {
                paragraph_id: pid,
                offset: 13,
                spec: LegacyFormFieldSpec {
                    name: Some("Agreed".to_owned()),
                    enabled: true,
                    calc_on_exit: false,
                    help_text: None,
                    status_text: None,
                    kind: LegacyFormFieldKind::CheckBox {
                        checked: true,
                        size_half_pt: Some(24),
                    },
                },
            },
            TreeDocOp::InsertLegacyFormField {
                paragraph_id: pid,
                offset: 13,
                spec: LegacyFormFieldSpec {
                    name: Some("Region".to_owned()),
                    enabled: false,
                    calc_on_exit: false,
                    help_text: None,
                    status_text: None,
                    kind: LegacyFormFieldKind::DropDown {
                        entries: vec!["EMEA".to_owned(), "APAC".to_owned()],
                        selected_index: 1,
                    },
                },
            },
        ])
        .expect("insert 3 legacy form fields");

    let xml = String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
        .unwrap();
    assert!(xml.contains("FORMTEXT"));
    assert!(xml.contains("FORMCHECKBOX"));
    assert!(xml.contains("FORMDROPDOWN"));
    assert!(xml.contains("FullName"));
    assert!(xml.contains("Jane Doe"));
    assert!(xml.contains("EMEA"));
    assert!(xml.contains("APAC"));
    // Security: entryMacro/exitMacro must never be emitted.
    assert!(!xml.contains("entryMacro"));
    assert!(!xml.contains("exitMacro"));
    assert_d9_parity(store.package());

    store.undo().expect("undo all 3 legacy fields");
    let after_undo =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!after_undo.contains("FORMTEXT"));
    store.redo().expect("redo legacy fields");
    let after_redo =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(after_redo.contains("FORMDROPDOWN"));

    // Invalid max_length = 0 must be rejected cleanly.
    assert!(matches!(
        store.transact([TreeDocOp::InsertLegacyFormField {
            paragraph_id: pid,
            offset: 0,
            spec: LegacyFormFieldSpec {
                name: None,
                enabled: true,
                calc_on_exit: false,
                help_text: None,
                status_text: None,
                kind: LegacyFormFieldKind::TextInput {
                    default_text: None,
                    max_length: Some(0),
                    format: None,
                    text_type: None,
                },
            },
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
}
