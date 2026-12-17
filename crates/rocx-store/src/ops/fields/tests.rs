use std::collections::BTreeMap;

use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::fields::{EquationInput, PageFieldKind, TocEntry, is_allowed_field_instruction};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

fn pkg_from_doc_xml(doc_xml: &str) -> OoxmlPackage {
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
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style></w:styles>"#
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

fn assert_d9_parity(pkg: &OoxmlPackage) {
    let saved = pkg.to_bytes().expect("serialize");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    for (part_id, part) in pkg.parts() {
        let reopened_part = reopened.part(part_id).expect("part survives reopen");
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part),
            "canonical fingerprint mismatch for `{}`",
            part_id.as_str()
        );
    }

    let d1 = semantic_digest(pkg);
    let d2 = semantic_digest(&reopened);
    let diffs = diff_semantic_digests(&d1, &d2);
    assert!(diffs.is_empty(), "semantic digest mismatch: {diffs:?}");
}

fn has_element_named(root: &OoxmlElement, ns: XmlNamespace, local: &str) -> bool {
    if root.namespace == ns && root.local_name.as_ref() == local {
        return true;
    }
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| has_element_named(ce, ns.clone(), local))
}

fn collect_fld_chars<'a>(elem: &'a OoxmlElement, out: &mut Vec<&'a OoxmlElement>) {
    if elem.kind == NodeKind::FldChar {
        out.push(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_fld_chars(ce, out);
        }
    }
}

#[test]
fn field_ops_allow_safe_fields_and_block_executable_dde_and_include_instructions() {
    assert!(is_allowed_field_instruction("PAGE"));
    assert!(is_allowed_field_instruction(" NUMPAGES \\* MERGEFORMAT "));
    assert!(is_allowed_field_instruction("SECTIONPAGES"));
    assert!(is_allowed_field_instruction(r#"TOC \o "1-3" \h \z \u"#));
    assert!(is_allowed_field_instruction("SEQ Figure \\* ARABIC"));
    assert!(is_allowed_field_instruction(
        r#"HYPERLINK "https://example.com""#
    ));

    for blocked in [
        "DDEAUTO cmd /c calc",
        r"INCLUDETEXT C:\secret.txt",
        "INCLUDEPICTURE https://evil",
        "  dde  excel sheet1 R1C1",
        "link Word.Document.12 foo",
        "embed Package foo",
        "import C:\\foo.txt",
        "macrobutton DoEvil Click",
        r#"HYPERLINK "javascript:alert(1)""#,
        "",
        "PAGE\nDDEAUTO",
    ] {
        assert!(
            !is_allowed_field_instruction(blocked),
            "expected `{blocked}` to be rejected"
        );
    }

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="1" w:name="intro"/><w:r><w:t>Intro</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                    <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                    <w:p><w:fldSimple w:instr=" DATE "><w:r><w:t>old-date</w:t></w:r></w:fldSimple></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p_intro = store.index().paragraphs()[0];
    let p_body = store.index().paragraphs()[1];
    let p_simple = store.index().paragraphs()[2];

    // Unsafe instructions fail closed in transact.
    for bad in [
        "DDEAUTO cmd /c calc",
        r"INCLUDETEXT C:\secret.txt",
        "INCLUDEPICTURE https://evil",
        "  dde  foo",
        "link obj",
        "embed obj",
        "import foo",
        "macrobutton RunMe",
    ] {
        assert!(matches!(
            store.transact([TreeDocOp::InsertComplexField {
                paragraph_id: p_body,
                offset: 0,
                instruction: bad.to_owned(),
                result: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    // Safe fields succeed: InsertPageField + InsertComplexField(NUMPAGES) + SEQ.
    let c1 = store
        .transact([TreeDocOp::InsertPageField {
            paragraph_id: p_body,
            offset: 0,
            kind: PageFieldKind::Page,
            placeholder: Some("1".to_owned()),
        }])
        .expect("insert PAGE field");
    let page_fld_id = c1.created_nodes[0];

    let c2 = store
        .transact([TreeDocOp::InsertComplexField {
            paragraph_id: p_body,
            offset: 1,
            instruction: "NUMPAGES".to_owned(),
            result: Some("2".to_owned()),
        }])
        .expect("insert NUMPAGES field");
    let numpages_fld_id = c2.created_nodes[0];

    let c_seq = store
        .transact([TreeDocOp::InsertComplexField {
            paragraph_id: p_body,
            offset: 11,
            instruction: "SEQ Figure".to_owned(),
            result: Some("0".to_owned()),
        }])
        .expect("insert SEQ field");
    let seq_id = c_seq.created_nodes[0];

    store
        .transact([
            TreeDocOp::SetFieldResult {
                field_start_id: page_fld_id,
                result: "4".to_owned(),
            },
            TreeDocOp::SetFieldResult {
                field_start_id: numpages_fld_id,
                result: "10".to_owned(),
            },
        ])
        .expect("SetFieldResult");

    // Also SetFieldResult on existing w:fldSimple.
    let simple_id = find_element_in_part(store.package().main_part(), p_simple)
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    store
        .transact([TreeDocOp::SetFieldResult {
            field_start_id: simple_id,
            result: "2026-11-20".to_owned(),
        }])
        .expect("SetFieldResult on fldSimple");

    let mut overrides = BTreeMap::new();
    overrides.insert("PAGE".to_owned(), "5".to_owned());
    overrides.insert("NUMPAGES".to_owned(), "12".to_owned());
    store
        .transact([TreeDocOp::RefreshFieldResults { overrides }])
        .expect("RefreshFieldResults");

    let body_text = project_final_paragraph_text(
        find_element_in_part(store.package().main_part(), p_body).unwrap(),
    );
    assert!(body_text.contains('5'));
    assert!(body_text.contains("12"));
    assert!(body_text.ends_with('1')); // SEQ refreshed from 0 -> 1
    let _ = seq_id;

    // InsertToc, ReplaceTocResult, RewriteTocPageNumbers, RemoveToc.
    let toc_change = store
        .transact([TreeDocOp::InsertToc {
            anchor_block_id: p_intro,
            insert_after: true,
            heading_max_level: 3,
            entries: vec![TocEntry {
                title: "Intro".to_owned(),
                page_number: "1".to_owned(),
                bookmark: Some("intro".to_owned()),
                level: 1,
            }],
        }])
        .expect("InsertToc");
    let toc_id = toc_change.created_nodes[0];

    store
        .transact([TreeDocOp::ReplaceTocResult {
            toc_id,
            entries: vec![
                TocEntry {
                    title: "Intro".to_owned(),
                    page_number: "2".to_owned(),
                    bookmark: Some("intro".to_owned()),
                    level: 1,
                },
                TocEntry {
                    title: "Details".to_owned(),
                    page_number: "7".to_owned(),
                    bookmark: None,
                    level: 2,
                },
            ],
        }])
        .expect("ReplaceTocResult");

    let mut page_numbers = BTreeMap::new();
    page_numbers.insert("intro".to_owned(), "3".to_owned());
    page_numbers.insert("Details".to_owned(), "9".to_owned());
    store
        .transact([TreeDocOp::RewriteTocPageNumbers {
            toc_id,
            page_numbers,
        }])
        .expect("RewriteTocPageNumbers");

    let toc_elem = find_element_in_part(store.package().main_part(), toc_id).unwrap();
    assert!(has_element_named(toc_elem, XmlNamespace::Wml, "sdtContent"));
    let mut toc_flds = Vec::new();
    collect_fld_chars(toc_elem, &mut toc_flds);
    assert!(toc_flds.len() >= 3);

    // InsertEquation (OmmlXml and LinearText) + RemoveEquation.
    let eq1_c = store
            .transact([TreeDocOp::InsertEquation {
                paragraph_id: p_body,
                offset: 0,
                equation: EquationInput::OmmlXml(format!(
                    r#"<m:oMathPara xmlns:m="{OMML_NS}"><m:oMath><m:r><m:t>E=mc^2</m:t></m:r></m:oMath></m:oMathPara>"#
                )),
            }])
            .expect("InsertEquation OmmlXml");
    let eq1_id = eq1_c.created_nodes[0];

    let eq2_c = store
        .transact([TreeDocOp::InsertEquation {
            paragraph_id: p_body,
            offset: 0,
            equation: EquationInput::LinearText("a^2 + b^2 = c^2".to_owned()),
        }])
        .expect("InsertEquation LinearText");
    let eq2_id = eq2_c.created_nodes[0];

    assert!(has_element_named(
        &store.package().main_part().root,
        XmlNamespace::Omml,
        "oMathPara"
    ));
    assert_d9_parity(store.package());

    store
        .transact([
            TreeDocOp::RemoveEquation {
                equation_id: eq2_id,
            },
            TreeDocOp::RemoveToc { toc_id },
        ])
        .expect("remove equation and TOC");
    assert!(find_element_in_part(store.package().main_part(), toc_id).is_none());
    assert!(find_element_in_part(store.package().main_part(), eq1_id).is_some());
    assert_d9_parity(store.package());

    // Malformed / XXE equation XML rejected.
    assert!(matches!(
        store.transact([TreeDocOp::InsertEquation {
            paragraph_id: p_body,
            offset: 0,
            equation: EquationInput::OmmlXml(r#"<!DOCTYPE foo><m:oMath/>"#.to_owned()),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn legacy_form_fields_update_and_validate_bounds_with_undo_redo_and_d9() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="chk1"/><w:enabled/><w:checkBox><w:sizeAuto/><w:default w:val="0"/><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMCHECKBOX </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="dd1"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="Alpha"/><w:listEntry w:val="Beta"/><w:listEntry w:val="Gamma"/></w:ddList></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMDROPDOWN </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>Alpha</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="txt1"/><w:enabled/><w:textInput><w:default w:val="Hi"/><w:maxLength w:val="5"/></w:textInput></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMTEXT </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>Hi</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let mut fld_chars = Vec::new();
    collect_fld_chars(&store.package().main_part().root, &mut fld_chars);
    let begin_ids: Vec<_> = fld_chars
        .into_iter()
        .filter(|e| e.wml_attr("fldCharType") == Some("begin"))
        .map(|e| e.id)
        .collect();
    assert_eq!(begin_ids.len(), 3);
    let (chk_id, dd_id, txt_id) = (begin_ids[0], begin_ids[1], begin_ids[2]);

    store
        .transact([
            TreeDocOp::SetLegacyCheckbox {
                fld_char_id: chk_id,
                checked: true,
            },
            TreeDocOp::SetLegacyDropdown {
                fld_char_id: dd_id,
                selected_index: 2,
            },
            TreeDocOp::SetTextFormFieldDefault {
                fld_char_id: txt_id,
                default_text: "Hello".to_owned(),
            },
        ])
        .expect("update legacy form fields");

    // Out-of-bounds dropdown and over-maxLength text rejected.
    assert_eq!(
        store.transact([TreeDocOp::SetLegacyDropdown {
            fld_char_id: dd_id,
            selected_index: 3,
        }]),
        Err(StoreRejection::OutOfBounds)
    );
    assert!(matches!(
        store.transact([TreeDocOp::SetTextFormFieldDefault {
            fld_char_id: txt_id,
            default_text: "TooLong".to_owned(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    let p_dd = store.index().paragraphs()[1];
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p_dd).unwrap()
        ),
        "Gamma"
    );
    assert_d9_parity(store.package());

    assert!(store.undo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p_dd).unwrap()
        ),
        "Alpha"
    );
    assert!(store.redo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p_dd).unwrap()
        ),
        "Gamma"
    );
}

#[test]
fn field_insertion_guards_surrogate_and_complex_field_boundaries() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>A😀B</w:t></w:r></w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>12</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let p1 = store.index().paragraphs()[1];

    assert_eq!(
        store.transact([TreeDocOp::InsertPageField {
            paragraph_id: p0,
            offset: 2,
            kind: PageFieldKind::Page,
            placeholder: None,
        }]),
        Err(StoreRejection::SplitsSurrogatePair)
    );
    // Inside complex field between "1" and "2" rejected.
    assert!(matches!(
        store.transact([TreeDocOp::InsertPageField {
            paragraph_id: p1,
            offset: 1,
            kind: PageFieldKind::NumPages,
            placeholder: None,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
    // Inserting right after the field result (offset 2) lands AFTER fldChar end.
    store
        .transact([TreeDocOp::InsertPageField {
            paragraph_id: p1,
            offset: 2,
            kind: PageFieldKind::NumPages,
            placeholder: Some("5".to_owned()),
        }])
        .expect("insert after fldChar end");
    assert_d9_parity(store.package());
}

#[test]
fn refresh_field_results_advances_accurately_after_shrinking_and_expanding_fields() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>old</w:t></w:r>
                        <w:r><w:t>-</w:t></w:r>
                        <w:r><w:t>page</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:t xml:space="preserve"> / </w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> SEQ Fig </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>0</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:t xml:space="preserve"> / </w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> AUTHOR </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>a</w:t></w:r>
                        <w:r><w:t>b</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> NUMPAGES </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>99</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> DATE </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:t xml:space="preserve"> </w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> SEQ Fig </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>0</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let p1 = store.index().paragraphs()[1];

    let mut overrides = BTreeMap::new();
    overrides.insert("PAGE".to_owned(), "7".to_owned());
    overrides.insert("AUTHOR".to_owned(), String::new());
    overrides.insert("NUMPAGES".to_owned(), "12".to_owned());
    overrides.insert("DATE".to_owned(), "2026-11-20".to_owned());

    store
        .transact([TreeDocOp::RefreshFieldResults { overrides }])
        .expect("RefreshFieldResults updates shrinking and expanding sibling fields");

    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p0).unwrap()
        ),
        "7 / 1 / 12"
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p1).unwrap()
        ),
        "2026-11-20 2"
    );
    assert_d9_parity(store.package());
}

#[test]
fn legacy_form_fields_propagate_tracked_changes_and_locked_sdt_in_result_span() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="dd_ins"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="Alpha"/><w:listEntry w:val="Beta"/></w:ddList></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMDROPDOWN </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:ins w:id="1" w:author="Ed" w:date="2026-11-20T00:00:00Z"><w:r><w:t>Alpha</w:t></w:r></w:ins>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="txt_ins"/><w:enabled/><w:textInput><w:default w:val="Init"/></w:textInput></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMTEXT </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:ins w:id="2" w:author="Ed" w:date="2026-11-20T00:00:00Z"><w:r><w:t>Init</w:t></w:r></w:ins>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="dd_sdt"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="Alpha"/><w:listEntry w:val="Beta"/></w:ddList></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMDROPDOWN </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:sdt><w:sdtPr><w:id w:val="1"/><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:r><w:t>Alpha</w:t></w:r></w:sdtContent></w:sdt>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="txt_sdt"/><w:enabled/><w:textInput><w:default w:val="Init"/></w:textInput></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMTEXT </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:sdt><w:sdtPr><w:id w:val="2"/><w:dataBinding w:xpath="/x" w:storeItemID="{{00000000-0000-0000-0000-000000000000}}"/></w:sdtPr><w:sdtContent><w:r><w:t>Init</w:t></w:r></w:sdtContent></w:sdt>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="dd_nosep"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="Alpha"/><w:listEntry w:val="Beta"/></w:ddList></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMDROPDOWN </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="txt_nosep"/><w:enabled/><w:textInput><w:default w:val="Init"/></w:textInput></w:ffData></w:fldChar></w:r>
                        <w:r><w:instrText xml:space="preserve"> FORMTEXT </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let mut fld_chars = Vec::new();
    collect_fld_chars(&store.package().main_part().root, &mut fld_chars);
    let begin_ids: Vec<_> = fld_chars
        .into_iter()
        .filter(|e| e.wml_attr("fldCharType") == Some("begin"))
        .map(|e| e.id)
        .collect();
    assert_eq!(begin_ids.len(), 6);

    let before_pkg = store.package().clone();
    let before_rev = store.revision();

    assert_eq!(
        store.transact([TreeDocOp::SetLegacyDropdown {
            fld_char_id: begin_ids[0],
            selected_index: 1,
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );
    assert_eq!(store.package(), &before_pkg);
    assert_eq!(store.revision(), before_rev);

    assert_eq!(
        store.transact([TreeDocOp::SetTextFormFieldDefault {
            fld_char_id: begin_ids[1],
            default_text: "Next".to_owned(),
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );
    assert_eq!(store.package(), &before_pkg);
    assert_eq!(store.revision(), before_rev);

    assert_eq!(
        store.transact([TreeDocOp::SetLegacyDropdown {
            fld_char_id: begin_ids[2],
            selected_index: 1,
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    assert_eq!(store.package(), &before_pkg);
    assert_eq!(store.revision(), before_rev);

    assert_eq!(
        store.transact([TreeDocOp::SetTextFormFieldDefault {
            fld_char_id: begin_ids[3],
            default_text: "Next".to_owned(),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    assert_eq!(store.package(), &before_pkg);
    assert_eq!(store.revision(), before_rev);

    // Missing `separate` skips result rewriting cleanly while updating <w:ffData>.
    store
        .transact([
            TreeDocOp::SetLegacyDropdown {
                fld_char_id: begin_ids[4],
                selected_index: 1,
            },
            TreeDocOp::SetTextFormFieldDefault {
                fld_char_id: begin_ids[5],
                default_text: "Updated".to_owned(),
            },
        ])
        .expect("missing separate skips result rewrite cleanly");
    assert_d9_parity(store.package());
}

#[test]
fn m17_field_allowlist_and_subdoc_node_classification() {
    use rocx_contracts::PartId;

    use crate::errors::WarningCollector;
    use crate::namespaces::RELS_NS;
    use crate::tree::build_ooxml_part;
    use crate::xml::read_xml_bounded;

    for allowed in [
        r#"TC "Chapter 1" \f C \l 1"#,
        r#"XE "Rust""#,
        r#"INDEX \c "2" \z "1033""#,
        r"CITATION Smith2024 \l 1033",
        "BIBLIOGRAPHY",
        "=SUM(ABOVE)",
    ] {
        assert!(
            is_allowed_field_instruction(allowed),
            "expected `{allowed}` to be allowed"
        );
    }

    for rejected in [
        r"INCLUDETEXT C:\secret.txt",
        r"RD C:\sub.docx",
        "DDEAUTO cmd /c calc",
        "DATABASE \\d foo",
        "=DDEAUTO()",
    ] {
        assert!(
            !is_allowed_field_instruction(rejected),
            "expected `{rejected}` to be rejected"
        );
    }

    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:subDoc r:id="rId5"/><w:p/></w:body></w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut warnings = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");
    let body = part.root.children[0].as_element().expect("body");
    assert_eq!(body.kind, NodeKind::Body);
    let subdoc = body.children[0].as_element().expect("subDoc");
    assert_eq!(subdoc.kind, NodeKind::SubDoc);
}

fn assert_formula_allowlist_and_formatting(deep_parens: &str) {
    use crate::table_formula::{
        FormulaError, MAX_FORMULA_LEN, MAX_FORMULA_NODES, format_formula_number,
        is_allowed_formula_instruction,
    };

    assert_eq!(FormulaError::Syntax.to_string(), "!Syntax Error");
    assert_eq!(FormulaError::ZeroDivide.to_string(), "!Zero Divide");
    assert_eq!(FormulaError::CircularRef.to_string(), "!Circular Ref");
    assert_eq!(FormulaError::OutOfRange.to_string(), "!Out of Range");
    assert_eq!(FormulaError::LimitExceeded.to_string(), "!Limit Exceeded");

    assert!(is_allowed_formula_instruction("=SUM(ABOVE)"));
    assert!(is_allowed_formula_instruction(
        r#" =sum(left) \# "$#,##0.00" "#
    ));
    assert!(!is_allowed_formula_instruction("=DDEAUTO()"));
    assert!(!is_allowed_formula_instruction("=SUM(ABOVE"));
    assert!(!is_allowed_formula_instruction("="));
    assert!(!is_allowed_formula_instruction(&format!(
        "={}",
        "1+".repeat(MAX_FORMULA_LEN)
    )));
    assert!(!is_allowed_formula_instruction(deep_parens));
    let many_nodes = format!("={}", vec!["1"; MAX_FORMULA_NODES + 2].join("+"));
    assert!(!is_allowed_formula_instruction(&many_nodes));

    assert_eq!(format_formula_number(-0.0, None), "0");
    assert_eq!(format_formula_number(1234.5, Some("#,##0.00")), "1,234.50");
    assert_eq!(
        format_formula_number(1234.5, Some("$#,##0.00")),
        "$1,234.50"
    );
    assert_eq!(format_formula_number(0.256, Some("0%")), "26%");
}

fn collect_tbl_cells(tbl_elem: &OoxmlElement) -> Vec<rocx_contracts::NodeId> {
    let mut cell_ids = Vec::new();
    for child in &tbl_elem.children {
        if let Some(tr) = child.as_element().filter(|e| e.is_wml("tr")) {
            for tc in &tr.children {
                if let Some(cell) = tc.as_element().filter(|e| e.is_wml("tc")) {
                    cell_ids.push(cell.id);
                }
            }
        }
    }
    cell_ids
}

fn first_cell_para_text(store: &TreeDocumentStore, cell_id: rocx_contracts::NodeId) -> String {
    let p = find_element_in_part(store.package().main_part(), cell_id)
        .unwrap()
        .children
        .iter()
        .find_map(|n| n.as_element().filter(|e| e.kind == NodeKind::Paragraph))
        .unwrap();
    project_final_paragraph_text(p)
}

#[test]
fn table_formula_evaluates_functions_ranges_cycles_and_adversarial_inputs() {
    use crate::package_edit::validate_package_invariants;
    use crate::table_formula::{
        MAX_FORMULA_DEPTH, evaluate_table_cell_formula, extract_table_formula_grid,
    };

    let deep_parens = format!(
        "={}{}{}",
        "(".repeat(MAX_FORMULA_DEPTH + 1),
        "1",
        ")".repeat(MAX_FORMULA_DEPTH + 1)
    );
    assert_formula_allowlist_and_formatting(&deep_parens);

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblGrid>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                        </w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Q1</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Q2</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Notes</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>$20.50</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p/></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>30</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>40</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr="=B2+C2"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                            <w:tc><w:p><w:r><w:t>50</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>text</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>Total</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p/></w:tc>
                            <w:tc><w:p/></w:tc>
                            <w:tc><w:p/></w:tc>
                        </w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let tbl_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    let grid = extract_table_formula_grid(tbl_elem);
    let cell_ids = collect_tbl_cells(tbl_elem);

    for (r, c, formula, fmt, expected) in [
        (4, 1, "=SUM(ABOVE)", None, "40"),
        (2, 2, "=SUM(LEFT)", None, "30"),
        (4, 2, "=SUM(ABOVE)", Some("#,##0.00"), "110.50"),
        (4, 3, "=AVERAGE(B1:C2)", None, "15.25"),
        (4, 3, "=COUNT(A1:D2)", None, "2"),
        (4, 3, "=MIN(A1:D2)", None, "10"),
        (4, 3, "=MAX(A1:D2)", None, "20.5"),
        (4, 3, "=PRODUCT(B2:C2)", None, "205"),
        (
            4,
            3,
            "=ABS(-7.5) + ROUND(2.345, 2) + INT(-2.1) + MOD(10, 3) + SIGN(-5)",
            None,
            "6.85",
        ),
        (
            4,
            3,
            "=IF(AND(B2=10, OR(C2<>0, NOT(FALSE))), DEFINED(D3), 1/0)",
            None,
            "1",
        ),
        (4, 3, "=IF(D2=0, 1/0, 9)", None, "!Zero Divide"),
        (4, 3, "=Z99", None, "!Out of Range"),
        (4, 3, deep_parens.as_str(), None, "!Limit Exceeded"),
        (2, 3, "=D3", None, "!Circular Ref"),
    ] {
        assert_eq!(
            evaluate_table_cell_formula(&grid, r, c, formula, fmt),
            expected,
            "formula `{formula}` at ({r}, {c})"
        );
    }

    store
        .transact([TreeDocOp::SetTableCellFormula {
            cell_id: cell_ids[16],
            formula: "=SUM(ABOVE)".to_owned(),
            number_format: Some("$#,##0.00".to_owned()),
        }])
        .expect("SetTableCellFormula");
    assert_eq!(first_cell_para_text(&store, cell_ids[16]), "$110.50");

    store
        .transact([
            TreeDocOp::SetTableCellFormula {
                cell_id: cell_ids[7],
                formula: "=D3".to_owned(),
                number_format: None,
            },
            TreeDocOp::SetTableCellFormula {
                cell_id: cell_ids[10],
                formula: "=D2".to_owned(),
                number_format: None,
            },
            TreeDocOp::RefreshTableFormulas { table_id: tbl_id },
        ])
        .expect("cycle formula transaction");
    assert_eq!(first_cell_para_text(&store, cell_ids[7]), "!Circular Ref");
    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn table_formula_refresh_handles_packed_complex_prefix_fields() {
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblGrid>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                            <w:gridCol w:w="2000"/>
                        </w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>25</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>99</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>DATE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>2026-01-01</w:t><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="=B1"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>=A1</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>10</w:t><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="=C1"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>DATE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>2026-01-01</w:t><w:fldChar w:fldCharType="end"/><w:fldChar w:fldCharType="begin"/><w:instrText>=B1</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>0</w:t><w:fldChar w:fldCharType="end"/></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>DATE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>2026-01-01</w:t><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr="=A1"><w:r><w:t>10</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let body = store.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    let tbl_id = body.children[0].as_element().expect("tbl0").id;
    let unchanged_tbl_id = body.children[1].as_element().expect("tbl1").id;
    let cell_ids = collect_tbl_cells(body.children[0].as_element().expect("tbl0"));

    let no_op = store
        .transact([TreeDocOp::RefreshTableFormulas {
            table_id: unchanged_tbl_id,
        }])
        .expect("refresh unchanged table");
    assert!(
        no_op.dirty_nodes.is_empty(),
        "unchanged packed field paragraph should not mutate"
    );

    store
        .transact([TreeDocOp::RefreshTableFormulas { table_id: tbl_id }])
        .expect("refresh formula table");
    assert_eq!(first_cell_para_text(&store, cell_ids[3]), "2026-01-0125");
    assert_eq!(first_cell_para_text(&store, cell_ids[4]), "1099");
    assert_eq!(first_cell_para_text(&store, cell_ids[5]), "2026-01-0125");

    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn table_formula_set_replaces_existing_inline_picture_switch() {
    use crate::package_edit::validate_package_invariants;
    use crate::table_formula::collect_formula_fields_in_cell;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc></w:tr>
                        <w:tr><w:tc><w:p><w:r><w:t>20.50</w:t></w:r></w:p></w:tc></w:tr>
                        <w:tr><w:tc><w:p/></w:tc></w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let tbl = store.package().main_part().root.children[0]
        .as_element()
        .expect("body")
        .children[0]
        .as_element()
        .expect("tbl");
    let tbl_id = tbl.id;
    let cell_ids = collect_tbl_cells(tbl);

    let malformed = store.transact([TreeDocOp::SetTableCellFormula {
        cell_id: cell_ids[2],
        formula: r"=SUM(ABOVE) \#".to_owned(),
        number_format: Some("$#,##0.00".to_owned()),
    }]);
    assert!(
        matches!(malformed, Err(StoreRejection::InvalidArgs(_))),
        "expected malformed switch to be rejected, got {malformed:?}"
    );

    store
        .transact([TreeDocOp::SetTableCellFormula {
            cell_id: cell_ids[2],
            formula: r#"=SUM(ABOVE) \# "0""#.to_owned(),
            number_format: Some("$#,##0.00".to_owned()),
        }])
        .expect("SetTableCellFormula with inline switch and explicit number_format");
    assert_eq!(first_cell_para_text(&store, cell_ids[2]), "$30.50");

    let cell_elem = find_element_in_part(store.package().main_part(), cell_ids[2]).expect("tc");
    let fields = collect_formula_fields_in_cell(cell_elem);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].1, r#"=SUM(ABOVE) \# "$#,##0.00""#);

    store
        .transact([TreeDocOp::RefreshTableFormulas { table_id: tbl_id }])
        .expect("RefreshTableFormulas");
    assert_eq!(first_cell_para_text(&store, cell_ids[2]), "$30.50");

    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn captions_table_of_figures_and_cross_references_settle_across_pages() {
    use crate::ops::fields::CaptionPosition;
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Figure Anchor</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Table Anchor</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let paras = store.index().paragraphs().to_vec();
    let fig_anchor = paras[0];
    let tbl_anchor = paras[1];

    let s1 = store
        .transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: fig_anchor,
            label: "Figure".to_owned(),
            text: "System Architecture".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: Some(1),
            bookmark_name: Some("_RefFig1".to_owned()),
        }])
        .expect("InsertCaption below");
    assert_eq!(s1.created_nodes.len(), 1);

    let s2 = store
        .transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: tbl_anchor,
            label: "Table".to_owned(),
            text: "Latency Summary".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Above,
            include_chapter_level: None,
            bookmark_name: Some("_RefTbl1".to_owned()),
        }])
        .expect("InsertCaption above");
    assert_eq!(s2.created_nodes.len(), 1);

    store
        .transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: None,
            label: "Figure".to_owned(),
            include_label_and_number: true,
            entries: vec![TocEntry {
                title: "Figure 1-1: System Architecture".to_owned(),
                page_number: "1".to_owned(),
                bookmark: Some("_RefFig1".to_owned()),
                level: 1,
            }],
        }])
        .expect("InsertTableOfFigures");

    store
        .transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: Some(fig_anchor),
            label: "Table".to_owned(),
            include_label_and_number: false,
            entries: vec![TocEntry {
                title: "Latency Summary".to_owned(),
                page_number: "2".to_owned(),
                bookmark: Some("_RefTbl1".to_owned()),
                level: 1,
            }],
        }])
        .expect("InsertTableOfFigures without label/number");

    let xml = String::from_utf8(
        crate::serialize_ooxml_part(store.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml.contains(r#"w:pStyle w:val="Caption""#));
    assert!(xml.contains(r#"SEQ Figure \* ARABIC"#));
    assert!(xml.contains(r#"STYLEREF 1 \s"#));
    assert!(xml.contains(r#"TOC \h \z \c &quot;Figure&quot;"#));
    assert!(xml.contains(r#"TOC \h \z \a &quot;Table&quot;"#));
    assert!(xml.contains(r#"w:pStyle w:val="TableOfFigures""#));

    validate_package_invariants(store.package()).expect("valid package invariants");
    assert_d9_parity(store.package());
}

#[test]
fn caption_and_tof_validation_undo_redo_and_readonly_protection() {
    use crate::ops::fields::CaptionPosition;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Anchor</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let anchor = store.index().paragraphs()[0];
    let initial_pkg = store.package().clone();

    // Reject empty label, quote/backslash in label, and out-of-range chapter level.
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "   ".to_owned(),
            text: "Bad".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: r#"Fig"ure"#.to_owned(),
            text: "Bad".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "Figure".to_owned(),
            text: "Bad".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: Some(10),
            bookmark_name: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: None,
            label: r"Bad\Label".to_owned(),
            include_label_and_number: true,
            entries: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(store.package(), &initial_pkg);

    // Insert caption + duplicate bookmark rejection + undo/redo symmetry.
    store
        .transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "Figure".to_owned(),
            text: "Undo Check".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: Some("_RefDup".to_owned()),
        }])
        .expect("insert caption");
    assert!(matches!(
        store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: anchor,
            label: "Figure".to_owned(),
            text: "Dup".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: Some("_RefDup".to_owned()),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(store.index().paragraphs().len(), 2);

    let after_cap = store.package().clone();
    store
        .transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: Some(anchor),
            label: "Figure".to_owned(),
            include_label_and_number: true,
            entries: Vec::new(),
        }])
        .expect("insert TOF");
    store.undo().expect("undo TOF");
    assert_eq!(store.package(), &after_cap);
    store.undo().expect("undo caption");
    assert_eq!(store.package(), &initial_pkg);
    store.redo().expect("redo caption");
    assert_eq!(store.package(), &after_cap);

    // Enforce DocumentProtectionEdit::ReadOnly on both ops.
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
    let ro_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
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
        ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
    ])
    .expect("zip");
    let ro_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open readonly")
        .0;
    let mut ro_store = TreeDocumentStore::new(ro_pkg);
    let ro_anchor = ro_store.index().paragraphs()[0];
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertCaption {
            anchor_paragraph_id: ro_anchor,
            label: "Figure".to_owned(),
            text: "Blocked".to_owned(),
            separator: ": ".to_owned(),
            position: CaptionPosition::Below,
            include_chapter_level: None,
            bookmark_name: None,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id: None,
            label: "Figure".to_owned(),
            include_label_and_number: true,
            entries: Vec::new(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );
}

#[test]
fn tc_xe_and_index_ops_round_trip_and_undo_atomically() {
    use crate::ops::fields::{CompiledIndexParagraph, IndexEntrySpec};
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body text</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let initial_pkg = store.package().clone();

    store
        .transact([
            TreeDocOp::InsertTcEntry {
                paragraph_id: p0,
                offset: 4,
                text: "Chapter \"1\"".to_owned(),
                level: 2,
                identifier: Some("C".to_owned()),
            },
            TreeDocOp::InsertXeEntry {
                paragraph_id: p0,
                offset: 9,
                spec: IndexEntrySpec {
                    main_entry: "Ratio: 1 \"A\"".to_owned(),
                    sub_entry: Some("Sub".to_owned()),
                    cross_ref: Some("See \"Other\"".to_owned()),
                    range_bookmark: None,
                    bold: true,
                    italic: true,
                },
            },
        ])
        .expect("insert TC and XE");

    let idx_res = store
        .transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: Some(p0),
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: None,
            separator: None,
            paragraphs: vec![
                CompiledIndexParagraph {
                    text: "R".to_owned(),
                    style_id: "IndexHeading".to_owned(),
                    is_heading: true,
                },
                CompiledIndexParagraph {
                    text: "Ratio: 1 \"A\", 1".to_owned(),
                    style_id: "Index1".to_owned(),
                    is_heading: false,
                },
            ],
        }])
        .expect("insert index");
    let index_id = idx_res.created_nodes[0];

    store
        .transact([TreeDocOp::ReplaceIndexResult {
            index_id,
            paragraphs: vec![CompiledIndexParagraph {
                text: "Ratio: 1 \"A\", 2".to_owned(),
                style_id: "Index1".to_owned(),
                is_heading: false,
            }],
        }])
        .expect("replace index");

    validate_package_invariants(store.package()).expect("valid package");
    let bytes = store.package().to_bytes().unwrap();
    assert!(!bytes.is_empty());

    store
        .transact([TreeDocOp::RemoveIndex { index_id }])
        .expect("remove index");

    store.undo().expect("undo remove");
    store.undo().expect("undo replace");
    store.undo().expect("undo insert index");
    store.undo().expect("undo insert tc+xe");
    assert_eq!(store.package(), &initial_pkg);
}

#[test]
fn index_and_tc_ops_enforce_protection_locked_sdts_revisions_and_arg_bounds() {
    use crate::ops::fields::{CompiledIndexParagraph, IndexEntrySpec};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Editable</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="1"/><w:lock w:val="contentLocked"/></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:ins w:id="2" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let paras = store.index().paragraphs().to_vec();
    let editable_p = paras[0];
    let locked_p = paras[1];
    let tracked_p = paras[2];

    // Out-of-bounds args -> InvalidArgs.
    assert!(matches!(
        store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: editable_p,
            offset: 0,
            text: "Title".to_owned(),
            level: 0,
            identifier: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: editable_p,
            offset: 0,
            text: "Title".to_owned(),
            level: 10,
            identifier: None,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: editable_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "  ".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 5,
            heading_letter: true,
            run_in: false,
            entry_type: None,
            separator: None,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: Some("  ".to_owned()),
            separator: None,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: Some("\\x".to_owned()),
            separator: None,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // Locked SDT content rejection.
    assert_eq!(
        store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: locked_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "Term".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    assert_eq!(
        store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: locked_p,
            offset: 0,
            text: "Locked TC".to_owned(),
            level: 1,
            identifier: None,
        }]),
        Err(StoreRejection::ContentControlLocked)
    );

    // Tracked-changes paragraph rejection.
    assert_eq!(
        store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: tracked_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "Term".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    );

    // ReadOnly documentProtection rejects all 5 Index/TC/XE ops.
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
    let ro_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    let doc_with_idx = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Editable</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="9"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c "2" \h "A" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let ro_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_with_idx.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
    ])
    .unwrap();
    let ro_pkg = OoxmlPackage::from_bytes(&ro_bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut ro_store = TreeDocumentStore::new(ro_pkg);
    let ro_p = ro_store.index().paragraphs()[0];
    let ro_sdt = ro_store
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("sdt"))
        .unwrap()
        .id;

    assert_eq!(
        ro_store.transact([TreeDocOp::InsertTcEntry {
            paragraph_id: ro_p,
            offset: 0,
            text: "Blocked".to_owned(),
            level: 1,
            identifier: None,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertXeEntry {
            paragraph_id: ro_p,
            offset: 0,
            spec: IndexEntrySpec {
                main_entry: "Blocked".to_owned(),
                sub_entry: None,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::InsertIndex {
            insert_after_paragraph_id: None,
            columns: 2,
            heading_letter: true,
            run_in: false,
            entry_type: None,
            separator: None,
            paragraphs: vec![CompiledIndexParagraph {
                text: "A".to_owned(),
                style_id: "IndexHeading".to_owned(),
                is_heading: true,
            }],
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::ReplaceIndexResult {
            index_id: ro_sdt,
            paragraphs: Vec::new(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        ro_store.transact([TreeDocOp::RemoveIndex { index_id: ro_sdt }]),
        Err(StoreRejection::DocumentProtected)
    );
}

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

fn assert_latex_constructs_and_bounds() {
    use crate::latex_omml::{
        LatexError, MAX_LATEX_DEPTH, MAX_LATEX_LEN, MAX_LATEX_NODES, latex_to_omml, omml_to_latex,
    };
    use crate::tree::NodeIdAllocator;

    let mut alloc = NodeIdAllocator::from_part(
        pkg_from_doc_xml(&format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#
        ))
        .main_part(),
    );

    let constructs = [
        r"\frac{a}{b}",
        r"\dfrac{x+1}{y-1}",
        r"\tfrac{1}{2}",
        r"\binom{n}{k}",
        r"\sqrt{x}",
        r"\sqrt[3]{x}",
        r"x^2 + x_i + x_i^2 + {}_a^b X",
        r"\int_0^\infty f(x) dx + \sum_{i=1}^n i^2",
        r"\prod_{k=1}^m a_k + \coprod_{j} b_j + \iint D + \iiint V + \oint C + \bigcup_i A_i + \bigcap_i B_i",
        r"\left( \frac{a}{b} \right) + \left[ x \right] + \left\{ y \right\} + \left| z \right| + \left. w \right.",
        r"\begin{matrix} 1 & 2 \\ 3 & 4 \end{matrix}",
        r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
        r"\begin{bmatrix} 1 & 0 \\ 0 & 1 \end{bmatrix} + \begin{Bmatrix} x \\ y \end{Bmatrix} + \begin{vmatrix} a & b \\ c & d \end{vmatrix} + \begin{Vmatrix} u \\ v \end{Vmatrix}",
        r"\begin{cases} x^2 & x \geq 0 \\ -x & x < 0 \end{cases}",
        r"\begin{aligned} a &= b + c \\ d &= e \end{aligned}",
        r"\hat{x} + \tilde{y} + \bar{z} + \vec{v} + \dot{q} + \ddot{q} + \overline{ab} + \underline{cd} + \overbrace{x+y}^{n} + \underbrace{a+b}_{k}",
        r"\sin(x) + \cos(x) + \tan(x) + \cot(x) + \sec(x) + \csc(x) + \log(x) + \ln(x) + \exp(x) + \lim_{x \to 0} x + \max(a,b) + \min(a,b) + \sup S + \inf S + \det(A) + \gcd(a,b)",
        r"\text{where } x \in \mathbb{R} \text{ and } \mathcal{L}(\mathbf{v}) = \mathrm{d} \mathit{f}",
        r"\alpha + \beta + \gamma + \delta + \epsilon + \zeta + \eta + \theta + \iota + \kappa + \lambda + \mu + \nu + \xi + \pi + \rho + \sigma + \tau + \upsilon + \phi + \chi + \psi + \omega + \Gamma + \Delta + \Theta + \Lambda + \Xi + \Pi + \Sigma + \Upsilon + \Phi + \Psi + \Omega",
        r"a \pm b \mp c \times d \div e \cdot f \leq g \geq h \neq i \approx j \equiv k \sim l \subset m \subseteq n \in \mathbb{R} \notin \emptyset \forall \exists \nabla \partial \infty \to \mapsto \Rightarrow \Leftrightarrow",
    ];

    for (idx, src) in constructs.iter().enumerate() {
        let display = idx % 2 == 1;
        let omml = latex_to_omml(src, display, &mut alloc)
            .unwrap_or_else(|e| panic!("failed to parse `{src}`: {e:?}"));
        assert_eq!(omml.namespace, XmlNamespace::Omml);
        assert_eq!(
            omml.local_name.as_ref(),
            if display { "oMathPara" } else { "oMath" }
        );
        let round_trip = omml_to_latex(&omml);
        assert!(
            !round_trip.trim().is_empty(),
            "empty round-trip for `{src}`"
        );
        let reparsed = latex_to_omml(&round_trip, display, &mut alloc)
            .unwrap_or_else(|e| panic!("failed to re-parse `{round_trip}` from `{src}`: {e:?}"));
        assert_eq!(
            omml_to_latex(&reparsed),
            round_trip,
            "idempotent LaTeX round-trip failed for `{src}`"
        );
    }

    let binom_omml = latex_to_omml(r"\binom{n}{k}", false, &mut alloc).expect("binom");
    assert!(has_element_named(&binom_omml, XmlNamespace::Omml, "d"));
    assert!(has_element_named(&binom_omml, XmlNamespace::Omml, "f"));
    assert_eq!(omml_to_latex(&binom_omml), r"\binom{n}{k}");

    assert_eq!(MAX_LATEX_LEN, 4_096);
    assert_eq!(MAX_LATEX_DEPTH, 32);
    assert_eq!(MAX_LATEX_NODES, 1_024);

    let too_long = "x".repeat(MAX_LATEX_LEN + 1);
    let err_len: LatexError = latex_to_omml(&too_long, false, &mut alloc).unwrap_err();
    assert!(!err_len.message.is_empty());

    let too_deep = format!("{}x{}", "{".repeat(35), "}".repeat(35));
    assert!(latex_to_omml(&too_deep, false, &mut alloc).is_err());

    let too_many_nodes = "{a}".repeat(MAX_LATEX_NODES + 20);
    assert!(latex_to_omml(&too_many_nodes, false, &mut alloc).is_err());

    assert!(latex_to_omml(r"\begin{matrix} a & b", false, &mut alloc).is_err());
    assert!(latex_to_omml(r"\frac{a}{", false, &mut alloc).is_err());
    assert!(latex_to_omml(r"\left( a + b", false, &mut alloc).is_err());
}

fn pkg_with_protection_mode(doc_xml: &str, edit_mode: &str) -> OoxmlPackage {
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
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="{edit_mode}" w:enforcement="1"/></w:settings>"#
    );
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
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn assert_update_equation_protections() {
    let sdt_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
                        <w:sdtContent><w:p><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let mut sdt_store = TreeDocumentStore::new(pkg_from_doc_xml(&sdt_doc));
    let locked_eq_id = sdt_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[1]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        sdt_store.transact([TreeDocOp::UpdateEquation {
            equation_id: locked_eq_id,
            equation: EquationInput::Latex {
                source: "y".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::ContentControlLocked)
    ));

    let prot_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
                <w:body>
                    <w:p><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></w:p>
                    <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                    <w:p><m:oMath><m:r><m:t>y</m:t></m:r></m:oMath></w:p>
                    <w:sectPr><w:formProt w:val="0"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let mut forms_store = TreeDocumentStore::new(pkg_with_protection_mode(&prot_doc, "forms"));
    let body = forms_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let sec1_eq = body.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .id;
    let sec2_eq = body.children[2].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        forms_store.transact([TreeDocOp::UpdateEquation {
            equation_id: sec1_eq,
            equation: EquationInput::Latex {
                source: "z".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::DocumentProtected)
    ));
    forms_store
        .transact([TreeDocOp::UpdateEquation {
            equation_id: sec2_eq,
            equation: EquationInput::Latex {
                source: "z^2".to_owned(),
                display: false,
            },
        }])
        .expect("UpdateEquation allowed in unprotected section under Forms");

    let mut ro_store = TreeDocumentStore::new(pkg_with_protection_mode(&prot_doc, "readOnly"));
    let ro_eq = ro_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        ro_store.transact([TreeDocOp::UpdateEquation {
            equation_id: ro_eq,
            equation: EquationInput::Latex {
                source: "w".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::DocumentProtected)
    ));

    let mut tc_store =
        TreeDocumentStore::new(pkg_with_protection_mode(&prot_doc, "trackedChanges"));
    let tc_eq = tc_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        tc_store.transact([TreeDocOp::UpdateEquation {
            equation_id: tc_eq,
            equation: EquationInput::Latex {
                source: "w".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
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

fn assert_inner_omath_promotion_update() {
    use crate::latex_omml::omml_to_latex;
    use crate::store::TransactionOptions;
    use crate::tree::validate_part;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
                <w:body>
                    <w:p><m:oMathPara><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></m:oMathPara></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let p_el = find_element_in_part(store.package().main_part(), p0).expect("p0");
    let para_eq = p_el.children[0].as_element().expect("oMathPara");
    let inner_eq = para_eq.children[0].as_element().expect("inner oMath");
    assert_eq!(para_eq.local_name.as_ref(), "oMathPara");
    assert_eq!(inner_eq.local_name.as_ref(), "oMath");
    let para_eq_id = para_eq.id;
    let inner_id = inner_eq.id;

    let res = store
        .transact_with(TransactionOptions::interactive(), |tx| {
            tx.apply(&TreeDocOp::UpdateEquation {
                equation_id: inner_id,
                equation: EquationInput::Latex {
                    source: r"\frac{1}{2}".to_owned(),
                    display: true,
                },
            })
        })
        .expect("promote inner oMath");
    assert!(res.dirty_nodes.contains(&para_eq_id));
    assert!(res.deleted_nodes.contains(&inner_id));
    assert!(find_element_in_part(store.package().main_part(), inner_id).is_none());

    let surviving =
        find_element_in_part(store.package().main_part(), para_eq_id).expect("oMathPara");
    assert_eq!(surviving.local_name.as_ref(), "oMathPara");
    assert_eq!(omml_to_latex(surviving), r"\frac{1}{2}");
    validate_part(store.package().main_part()).expect("valid after promotion");
    assert_d9_parity(store.package());

    store.undo().expect("undo promotion");
    assert!(find_element_in_part(store.package().main_part(), inner_id).is_some());

    store.redo().expect("redo promotion");
    assert!(find_element_in_part(store.package().main_part(), inner_id).is_none());
    let redone =
        find_element_in_part(store.package().main_part(), para_eq_id).expect("redone oMathPara");
    assert_eq!(omml_to_latex(redone), r"\frac{1}{2}");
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
    use super::DISALLOWED_FIELD_KEYWORDS;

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
    use super::read_doc_variables;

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
    use super::{LegacyFormFieldKind, LegacyFormFieldSpec};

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
