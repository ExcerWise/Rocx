use super::*;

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
