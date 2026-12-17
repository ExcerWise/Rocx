use super::*;

#[test]
fn sdt_and_legacy_form_ops_enforce_locks_and_forms_protection() {
    let unlocked_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Hello Plain</w:t></w:r></w:p>
                <w:p><w:r><w:t>Rich Control</w:t></w:r></w:p>
                <w:p><w:r><w:t>Controls</w:t></w:r></w:p>
                <w:p><w:r><w:t>Date</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &unlocked_settings));
    let p0 = store.index().paragraphs()[0];
    let p1 = store.index().paragraphs()[1];
    let p2 = store.index().paragraphs()[2];
    let p3 = store.index().paragraphs()[3];

    // 1) Insert all 5 kinds of ContentControls.
    let plain_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p0,
            range: Some((0, 11)),
            kind: ContentControlKind::PlainText,
            alias: Some("Greeting".to_owned()),
            tag: Some("greet".to_owned()),
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert plain SDT")
        .created_nodes[0];

    let rich_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p1,
            range: Some((0, 12)),
            kind: ContentControlKind::RichText,
            alias: Some("Rich".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert rich SDT")
        .created_nodes[0];

    let chk_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p2,
            range: Some((0, 0)),
            kind: ContentControlKind::Checkbox { checked: false },
            alias: Some("Agree".to_owned()),
            tag: Some("chk".to_owned()),
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert checkbox SDT")
        .created_nodes[0];

    let dd_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p2,
            range: Some((1, 1)),
            kind: ContentControlKind::Dropdown {
                items: vec![
                    ContentControlListItem {
                        display_text: "One".to_owned(),
                        value: "1".to_owned(),
                    },
                    ContentControlListItem {
                        display_text: "Two".to_owned(),
                        value: "2".to_owned(),
                    },
                ],
                combo_box: false,
            },
            alias: Some("Choice".to_owned()),
            tag: Some("dd".to_owned()),
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert dropdown SDT")
        .created_nodes[0];

    let date_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p3,
            range: Some((0, 4)),
            kind: ContentControlKind::Date {
                format: Some("yyyy-MM-dd".to_owned()),
                locale: Some("en-US".to_owned()),
            },
            alias: Some("Due".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert date SDT")
        .created_nodes[0];

    // 2) Update values on each kind.
    store
        .transact([
            TreeDocOp::SetContentControlValue {
                sdt_id: plain_id,
                value: ContentControlValue::Text("Updated Plain".to_owned()),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: rich_id,
                value: ContentControlValue::Text("Updated Rich".to_owned()),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: chk_id,
                value: ContentControlValue::Checkbox(true),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: dd_id,
                value: ContentControlValue::ListValue("2".to_owned()),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: date_id,
                value: ContentControlValue::Date {
                    full_date: Some("2026-11-20T00:00:00Z".to_owned()),
                    display_text: "2026-11-20".to_owned(),
                },
            },
        ])
        .expect("set content control values");

    // Invalid dropdown item rejected.
    assert!(matches!(
        store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: dd_id,
            value: ContentControlValue::ListValue("99".to_owned()),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 3) Verify lock rules: ContentLocked vs SdtLocked vs SdtContentLocked.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: plain_id,
            alias: Some(Some("LockedContent".to_owned())),
            tag: Some(None),
            lock: Some(ContentControlLock::ContentLocked),
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("lock ContentLocked");
    assert_eq!(
        store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: plain_id,
            value: ContentControlValue::Text("Nope".to_owned()),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );

    // SdtLocked blocks RemoveContentControl, allows SetContentControlValue.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: plain_id,
            alias: None,
            tag: None,
            lock: Some(ContentControlLock::SdtLocked),
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("switch to SdtLocked");
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: plain_id,
            value: ContentControlValue::Text("EditableUnderSdtLock".to_owned()),
        }])
        .expect("SetContentControlValue works under SdtLocked");
    assert_eq!(
        store.transact([TreeDocOp::RemoveContentControl {
            sdt_id: plain_id,
            keep_content: false,
        }]),
        Err(StoreRejection::ContentControlLocked)
    );

    // SdtContentLocked blocks BOTH.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: plain_id,
            alias: None,
            tag: None,
            lock: Some(ContentControlLock::SdtContentLocked),
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("switch to SdtContentLocked");
    assert_eq!(
        store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: plain_id,
            value: ContentControlValue::Text("Blocked".to_owned()),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    assert_eq!(
        store.transact([TreeDocOp::RemoveContentControl {
            sdt_id: plain_id,
            keep_content: true,
        }]),
        Err(StoreRejection::ContentControlLocked)
    );

    // ContentLocked allows RemoveContentControl; Unlock works too.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: rich_id,
            alias: None,
            tag: None,
            lock: Some(ContentControlLock::ContentLocked),
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("set rich ContentLocked");
    store
        .transact([TreeDocOp::RemoveContentControl {
            sdt_id: rich_id,
            keep_content: true,
        }])
        .expect("RemoveContentControl permitted when only ContentLocked");
    assert!(find_element_in_part(store.package().main_part(), rich_id).is_none());
    assert_d9_parity(store.package());

    // 4) Document protection w:edit="forms" w:enforcement="1":
    let forms_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let forms_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
                <w:body>
                    <w:p><w:r><w:t>BodyText </w:t></w:r>
                        <w:sdt><w:sdtPr><w:id w:val="101"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>FillMe</w:t></w:r></w:sdtContent></w:sdt>
                        <w:sdt><w:sdtPr><w:id w:val="102"/><w:lock w:val="contentLocked"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>Locked</w:t></w:r></w:sdtContent></w:sdt>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="c"/><w:enabled/><w:checkBox><w:default w:val="0"/><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="d"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="A"/><w:listEntry w:val="B"/></w:ddList></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMDROPDOWN </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>A</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="t"/><w:enabled/><w:textInput><w:default w:val="Init"/></w:textInput></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMTEXT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Init</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>EndProtected</w:t></w:r></w:p>
                    <w:p><w:r><w:t>OpenSection</w:t></w:r></w:p>
                    <w:sectPr><w:formProt w:val="0"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let mut protected_store =
        TreeDocumentStore::new(pkg_with_settings(&forms_doc, &forms_settings));
    let p_sec1 = protected_store.index().paragraphs()[0];
    let p_sec2 = protected_store.index().paragraphs()[2];
    let unlocked_sdt = protected_store.index().content_controls()[0];
    let locked_sdt = protected_store.index().content_controls()[1];
    let mut fld_begins = Vec::new();
    collect_fld_begins(&protected_store.package().main_part().root, &mut fld_begins);
    assert_eq!(fld_begins.len(), 3);

    // Ordinary edit rejected in protected section.
    assert_eq!(
        protected_store.transact([TreeDocOp::InsertText {
            paragraph_id: p_sec1,
            offset: 0,
            text: "Denied".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    // Structural SDT change also rejected in protected section.
    assert_eq!(
        protected_store.transact([TreeDocOp::RemoveContentControl {
            sdt_id: unlocked_sdt,
            keep_content: false,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    // Locked SDT value update returns ContentControlLocked even in forms mode.
    assert_eq!(
        protected_store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: locked_sdt,
            value: ContentControlValue::Text("Nope".to_owned()),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );
    // Legacy forms + unlocked SetContentControlValue succeed!
    protected_store
        .transact([
            TreeDocOp::SetLegacyCheckbox {
                fld_char_id: fld_begins[0],
                checked: true,
            },
            TreeDocOp::SetLegacyDropdown {
                fld_char_id: fld_begins[1],
                selected_index: 1,
            },
            TreeDocOp::SetTextFormFieldDefault {
                fld_char_id: fld_begins[2],
                default_text: "Filled".to_owned(),
            },
            TreeDocOp::SetContentControlValue {
                sdt_id: unlocked_sdt,
                value: ContentControlValue::Text("Done".to_owned()),
            },
        ])
        .expect("forms-mode allowed edits succeed");

    // Unprotected section with <w:formProt w:val="0"/> permits normal edits too.
    protected_store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p_sec2,
            offset: 0,
            text: "Allowed ".to_owned(),
        }])
        .expect("section with formProt=0 allows edits");
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(protected_store.package().main_part(), p_sec2).unwrap()
        ),
        "Allowed OpenSection"
    );
    assert_d9_parity(protected_store.package());
}

#[test]
fn sdt_block_mode_unwrapping_block_required_and_schema_ordering() {
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>First</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let p0 = store.index().paragraphs()[0];

    // Block SDT insertion (range = None).
    let blk_sdt = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p0,
            range: None,
            kind: ContentControlKind::PlainText,
            alias: Some("BlockAlias".to_owned()),
            tag: Some("BlockTag".to_owned()),
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert block SDT")
        .created_nodes[0];

    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: blk_sdt,
            value: ContentControlValue::Text("BlockContent".to_owned()),
        }])
        .expect("update block SDT");
    assert_d9_parity(store.package());

    // Deleting a block SDT when it holds the only remaining paragraph is rejected with BlockRequired.
    let single_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr><w:id w:val="1"/><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Only</w:t></w:r></w:p></w:sdtContent></w:sdt>
            </w:body></w:document>"#
    );
    let mut single_store = TreeDocumentStore::new(pkg_with_settings(&single_doc, &settings));
    let sole_sdt = single_store.index().content_controls()[0];
    assert_eq!(
        single_store.transact([TreeDocOp::RemoveContentControl {
            sdt_id: sole_sdt,
            keep_content: false,
        }]),
        Err(StoreRejection::BlockRequired)
    );
    // Unwrapping keeps the inner paragraph cleanly.
    single_store
        .transact([TreeDocOp::RemoveContentControl {
            sdt_id: sole_sdt,
            keep_content: true,
        }])
        .expect("unwrap block SDT");
    assert_eq!(single_store.index().paragraphs().len(), 1);
    assert_d9_parity(single_store.package());
}

#[test]
fn inline_sdt_rejects_nested_partial_overlap_and_hyperlinks_while_preserving_clean_nesting() {
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:sdt>
                            <w:sdtPr><w:id w:val="10"/><w:text/></w:sdtPr>
                            <w:sdtContent>
                                <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
                                <w:sdt>
                                    <w:sdtPr><w:id w:val="11"/><w:text/></w:sdtPr>
                                    <w:sdtContent><w:r><w:t>World</w:t></w:r></w:sdtContent>
                                </w:sdt>
                                <w:r><w:t xml:space="preserve"> </w:t></w:r>
                                <w:hyperlink w:anchor="bm"><w:r><w:t>Link</w:t></w:r></w:hyperlink>
                            </w:sdtContent>
                        </w:sdt>
                    </w:p>
                    <w:p>
                        <w:dir w:val="ltr">
                            <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
                            <w:sdt>
                                <w:sdtPr><w:id w:val="12"/><w:text/></w:sdtPr>
                                <w:sdtContent><w:r><w:t>World</w:t></w:r></w:sdtContent>
                            </w:sdt>
                            <w:r><w:t xml:space="preserve"> </w:t></w:r>
                            <w:hyperlink w:anchor="bm"><w:r><w:t>Link</w:t></w:r></w:hyperlink>
                        </w:dir>
                    </w:p>
                    <w:p>
                        <w:r><w:t xml:space="preserve">Pre </w:t></w:r>
                        <w:dir w:val="ltr"><w:r><w:t>Inside</w:t></w:r></w:dir>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let p_outer_sdt = store.index().paragraphs()[0];
    let p_dir = store.index().paragraphs()[1];
    let p_straddle = store.index().paragraphs()[2];
    let before_pkg = store.package().clone();
    let before_rev = store.revision();

    for (anchor_id, range) in [
        (p_outer_sdt, (2, 9)),
        (p_outer_sdt, (8, 12)),
        (p_outer_sdt, (10, 14)),
        (p_outer_sdt, (13, 15)),
        (p_dir, (2, 9)),
        (p_dir, (8, 12)),
        (p_dir, (10, 14)),
        (p_dir, (13, 15)),
        (p_straddle, (0, 7)),
    ] {
        let err = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id,
                range: Some(range),
                kind: ContentControlKind::PlainText,
                alias: Some("Bad".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect_err("invalid nested/straddling inline SDT range must fail");
        assert!(
            matches!(err, StoreRejection::InvalidOperation(_)),
            "unexpected error for {range:?}: {err:?}"
        );
        assert_eq!(store.package(), &before_pkg);
        assert_eq!(store.revision(), before_rev);
    }

    // Clean disjoint sibling wraps, exact-match inner wraps, and nested wraps inside both
    // outer inline <w:sdt> and <w:dir> must succeed and round-trip cleanly.
    for (anchor_id, range, alias) in [
        (p_outer_sdt, (0, 5), "SdtSibling"),
        (p_outer_sdt, (6, 11), "SdtExactInner"),
        (p_outer_sdt, (7, 10), "SdtDeepInner"),
        (p_dir, (0, 5), "DirSibling"),
        (p_dir, (6, 11), "DirExactInner"),
        (p_dir, (7, 10), "DirDeepInner"),
    ] {
        store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id,
                range: Some(range),
                kind: ContentControlKind::PlainText,
                alias: Some(alias.to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("clean nested/disjoint inline SDT wrap must succeed");
    }

    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p_outer_sdt).unwrap()
        ),
        "Hello World Link"
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p_dir).unwrap()
        ),
        "Hello World Link"
    );
    assert_d9_parity(store.package());
}
