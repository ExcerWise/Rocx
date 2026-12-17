use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W14_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::sdt::{
    ContentControlKind, ContentControlListItem, ContentControlLock, ContentControlValue,
    list_document_content_controls,
};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlElement};

fn pkg_with_settings(doc_xml: &str, settings_xml: &str) -> OoxmlPackage {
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
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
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
            canonical_ooxml_fingerprint(reopened_part)
        );
    }
    let d1 = semantic_digest(pkg);
    let d2 = semantic_digest(&reopened);
    assert!(diff_semantic_digests(&d1, &d2).is_empty());
}

fn collect_fld_begins(elem: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
    if elem.kind == NodeKind::FldChar && elem.wml_attr("fldCharType") == Some("begin") {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_fld_begins(ce, out);
        }
    }
}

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

#[test]
fn content_control_all_seven_kinds_validation_and_table_order_round_trip() {
    use std::time::Instant;

    use rocx_contracts::FormValidationRule;

    use crate::ops::sdt::{list_document_content_controls, validate_form_field_value};
    use crate::package_edit::validate_package_invariants;

    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body controls</w:t></w:r></w:p>
                <w:tbl>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>CellB</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Media slot</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let paras = store.index().paragraphs().to_vec();
    let p_body = paras[0];
    let p_cell_a = paras[1];
    let p_cell_b = paras[2];
    let p_media = paras[3];

    // 1) PlainText (tabIndex 30) in body
    let plain_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_body,
            range: Some((0, 0)),
            kind: ContentControlKind::PlainText,
            alias: Some("Email".to_owned()),
            tag: Some("email".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("name@example.com".to_owned()),
            tab_index: Some(30),
            required: true,
            validation: Some(FormValidationRule::Email),
        }])
        .expect("insert plain SDT")
        .created_nodes[0];

    // 2) RichText (no tabIndex) in body
    let rich_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_body,
            range: None,
            kind: ContentControlKind::RichText,
            alias: Some("Notes".to_owned()),
            tag: None,
            lock: None,
            insert_after: true,
            placeholder: Some("Enter notes".to_owned()),
            tab_index: None,
            required: false,
            validation: None,
        }])
        .expect("insert block rich SDT")
        .created_nodes[0];

    // 3) Checkbox (tabIndex 10) inside table cell A
    let chk_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_cell_a,
            range: Some((0, 0)),
            kind: ContentControlKind::Checkbox { checked: false },
            alias: Some("Agree".to_owned()),
            tag: Some("agree".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: None,
            tab_index: Some(10),
            required: true,
            validation: None,
        }])
        .expect("insert table checkbox")
        .created_nodes[0];

    // 4) Dropdown + 5) ComboBox (tabIndex 5, 20) inside table cell B
    let dd_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_cell_b,
            range: Some((0, 0)),
            kind: ContentControlKind::Dropdown {
                items: vec![ContentControlListItem {
                    display_text: "Gold".to_owned(),
                    value: "gold".to_owned(),
                }],
                combo_box: false,
            },
            alias: Some("Tier".to_owned()),
            tag: Some("tier".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: None,
            tab_index: Some(5),
            required: false,
            validation: None,
        }])
        .expect("insert table dropdown")
        .created_nodes[0];

    let combo_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_cell_b,
            range: None,
            kind: ContentControlKind::Dropdown {
                items: vec![ContentControlListItem {
                    display_text: "US".to_owned(),
                    value: "US".to_owned(),
                }],
                combo_box: true,
            },
            alias: Some("Region".to_owned()),
            tag: Some("region".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("Pick or type".to_owned()),
            tab_index: Some(20),
            required: false,
            validation: None,
        }])
        .expect("insert table comboBox")
        .created_nodes[0];

    // 6) Date (tabIndex 15) + 7) Picture (tabIndex 25)
    let date_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_media,
            range: Some((0, 0)),
            kind: ContentControlKind::Date {
                format: Some("yyyy-MM-dd".to_owned()),
                locale: Some("en-US".to_owned()),
            },
            alias: Some("StartDate".to_owned()),
            tag: Some("startDate".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("yyyy-MM-dd".to_owned()),
            tab_index: Some(15),
            required: false,
            validation: None,
        }])
        .expect("insert date SDT")
        .created_nodes[0];

    let pic_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_media,
            range: None,
            kind: ContentControlKind::Picture,
            alias: Some("Photo".to_owned()),
            tag: Some("photo".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("Insert image".to_owned()),
            tab_index: Some(25),
            required: false,
            validation: None,
        }])
        .expect("insert picture SDT")
        .created_nodes[0];

    // Update Picture SDT with valid 1x1 PNG.
    let png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: pic_id,
            value: ContentControlValue::Picture {
                image_bytes: png,
                content_type: "image/png".to_owned(),
                alt_text: Some("Avatar".to_owned()),
            },
        }])
        .expect("set picture SDT value");

    // Verify ordering by explicit tabIndex (5, 10, 15, 20, 25, 30), then None (rich_id).
    let controls = list_document_content_controls(store.package());
    let ordered_ids: Vec<_> = controls.iter().map(|c| c.sdt_id).collect();
    assert_eq!(
        ordered_ids,
        vec![dd_id, chk_id, date_id, combo_id, pic_id, plain_id, rich_id]
    );
    assert!(
        controls
            .iter()
            .find(|c| c.sdt_id == chk_id)
            .unwrap()
            .in_table_cell
    );
    assert!(
        controls
            .iter()
            .find(|c| c.sdt_id == dd_id)
            .unwrap()
            .in_table_cell
    );
    assert!(
        controls
            .iter()
            .find(|c| c.sdt_id == combo_id)
            .unwrap()
            .in_table_cell
    );

    // Linear-time validator checks & ReDoS guard.
    assert!(validate_form_field_value(&FormValidationRule::Email, true, "a@b.com").is_ok());
    assert!(validate_form_field_value(&FormValidationRule::Email, true, "bad").is_err());
    assert!(
        validate_form_field_value(&FormValidationRule::Phone, true, "+1 (555) 123-4567").is_ok()
    );
    assert!(validate_form_field_value(&FormValidationRule::Phone, true, "abc").is_err());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "12345-6789").is_ok());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "xx").is_err());
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(1.0),
                max: Some(10.0)
            },
            true,
            "5.5"
        )
        .is_ok()
    );
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(1.0),
                max: Some(10.0)
            },
            true,
            "12"
        )
        .is_err()
    );

    let redos_rule = FormValidationRule::Regex {
        pattern: "^(a+)+$".to_owned(),
        message: Some("Bad format".to_owned()),
    };
    let evil = format!("{}!", "a".repeat(2040));
    let start = Instant::now();
    assert!(validate_form_field_value(&redos_rule, true, &evil).is_err());
    assert!(start.elapsed().as_millis() < 200);

    // Locked SDTs reject edits; signature SDTs rejected.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: plain_id,
            alias: None,
            tag: None,
            lock: Some(ContentControlLock::ContentLocked),
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("lock plain SDT");
    assert_eq!(
        store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: plain_id,
            value: ContentControlValue::Text("x@y.com".to_owned()),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );

    let sig_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Sign</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
            </w:body></w:document>"#
    );
    let mut sig_store = TreeDocumentStore::new(pkg_with_settings(&sig_doc, &settings));
    let sig_sdt = sig_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        sig_store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: sig_sdt,
            value: ContentControlValue::Text("Forged".to_owned()),
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    validate_package_invariants(store.package()).expect("invariants pass");
    assert_d9_parity(store.package());
}

#[test]
fn content_control_edge_cases_placeholder_picture_gc_validation_and_signatures() {
    use rocx_contracts::FormValidationRule;

    use crate::ops::sdt::{
        extract_sdt_display_text, list_document_content_controls, parse_sdt_form_props,
    };
    use crate::package_edit::validate_package_invariants;

    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t></w:t></w:r></w:p>
                <w:p><w:r><w:t>Filled</w:t></w:r></w:p>
                <w:p><w:r><w:t></w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let p_empty = store.index().paragraphs()[0];
    let p_filled = store.index().paragraphs()[1];
    let p_pic = store.index().paragraphs()[2];

    let empty_sdt = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_empty,
            range: Some((0, 0)),
            kind: ContentControlKind::PlainText,
            alias: Some("EmptyField".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert empty sdt")
        .created_nodes[0];

    // Setting placeholder on empty control activates showingPlcHdr & populates display.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: empty_sdt,
            alias: None,
            tag: None,
            lock: None,
            placeholder: Some(Some("Type here".to_owned())),
            tab_index: Some(Some(5)),
            required: Some(true),
            validation: Some(Some(FormValidationRule::Email)),
            kind: None,
        }])
        .expect("set placeholder on empty sdt");
    let list = list_document_content_controls(store.package());
    assert_eq!(list.len(), 1);
    assert!(list[0].showing_placeholder);
    assert_eq!(list[0].placeholder.as_deref(), Some("Type here"));
    assert_eq!(list[0].current_value, "");
    assert!(list[0].validation_error.is_some());

    // Clearing placeholder clears showingPlcHdr and stale placeholder text.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: empty_sdt,
            alias: None,
            tag: None,
            lock: None,
            placeholder: Some(None),
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("clear placeholder");
    let cleared_el = find_element_in_part(store.package().main_part(), empty_sdt).unwrap();
    assert!(!parse_sdt_form_props(cleared_el).showing_placeholder);
    assert!(extract_sdt_display_text(cleared_el).is_empty());

    // Setting placeholder on already-populated control keeps user content untouched.
    let filled_sdt = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_filled,
            range: Some((0, 6)),
            kind: ContentControlKind::PlainText,
            alias: Some("Filled".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert filled sdt")
        .created_nodes[0];
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: filled_sdt,
            alias: None,
            tag: None,
            lock: None,
            placeholder: Some(Some("Unused hint".to_owned())),
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("set placeholder on filled");
    let filled_el = find_element_in_part(store.package().main_part(), filled_sdt).unwrap();
    assert!(!parse_sdt_form_props(filled_el).showing_placeholder);
    assert_eq!(extract_sdt_display_text(filled_el), "Filled");

    // Picture SDT: set valid 1x1 PNG then remove control -> orphaned media GC'd.
    let pic_sdt = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_pic,
            range: Some((0, 0)),
            kind: ContentControlKind::Picture,
            alias: Some("Avatar".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert pic sdt")
        .created_nodes[0];
    let png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: pic_sdt,
            value: ContentControlValue::Picture {
                image_bytes: png,
                content_type: "image/png".to_owned(),
                alt_text: Some("Avatar".to_owned()),
            },
        }])
        .expect("set pic");
    assert!(
        store
            .package()
            .raw_parts()
            .keys()
            .any(|id| id.as_str().starts_with("word/media/"))
    );
    store
        .transact([TreeDocOp::RemoveContentControl {
            sdt_id: pic_sdt,
            keep_content: false,
        }])
        .expect("remove pic sdt");
    assert!(
        !store
            .package()
            .raw_parts()
            .keys()
            .any(|id| id.as_str().starts_with("word/media/"))
    );
    validate_package_invariants(store.package()).expect("final invariants pass");
}

#[test]
fn content_control_validation_rules_and_signature_rejection() {
    use rocx_contracts::FormValidationRule;

    use crate::ops::sdt::{
        list_document_content_controls, reject_if_signature_control_kind, validate_form_field_value,
    };

    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t></w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let p_empty = store.index().paragraphs()[0];

    // FormValidationRule edge cases & ReDoS/bounds enforcement.
    assert!(
        validate_form_field_value(&FormValidationRule::Phone, true, "+1 (555) 123-4567").is_ok()
    );
    assert!(validate_form_field_value(&FormValidationRule::Phone, true, "abc").is_err());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "10001-1234").is_ok());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "BAD").is_err());
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(-5.5),
                max: Some(10.0)
            },
            true,
            "-5.5"
        )
        .is_ok()
    );
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(0.0),
                max: Some(10.0)
            },
            true,
            "NaN"
        )
        .is_err()
    );
    assert!(
        validate_form_field_value(&FormValidationRule::Email, true, &"a".repeat(2049)).is_err()
    );
    let bad_pat_rule = FormValidationRule::Regex {
        pattern: "a".repeat(257),
        message: None,
    };
    assert!(matches!(
        store.transact([TreeDocOp::InsertContentControl {
            anchor_id: p_empty,
            range: None,
            kind: ContentControlKind::PlainText,
            alias: None,
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: Some(bad_pat_rule),
            insert_after: true,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // Signature control rejection across ops & listing.
    assert!(matches!(
        reject_if_signature_control_kind("signatureLine"),
        Err(StoreRejection::InvalidOperation(_))
    ));
    let sig_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Sign</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
            </w:body></w:document>"#
    );
    let mut sig_store = TreeDocumentStore::new(pkg_with_settings(&sig_doc, &settings));
    assert!(list_document_content_controls(sig_store.package()).is_empty());
    let sig_sdt = sig_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        sig_store.transact([TreeDocOp::SetContentControlProperties {
            sdt_id: sig_sdt,
            alias: Some(Some("X".to_owned())),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
    assert!(matches!(
        sig_store.transact([TreeDocOp::RemoveContentControl {
            sdt_id: sig_sdt,
            keep_content: false,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
}

#[test]
fn picture_sdt_alt_text_updates_under_forms_protection_and_rejects_empty_placeholder() {
    use crate::ops::sdt::list_document_content_controls;
    use crate::package_edit::validate_package_invariants;

    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:picture/></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Pick image</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let sdt_id = store.index().content_controls()[0];

    // Empty Picture SDT without a drawing rejects PictureAltText cleanly.
    assert!(matches!(
        store.transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::PictureAltText(Some("NoImage".to_owned())),
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    let png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::Picture {
                image_bytes: png,
                content_type: "image/png".to_owned(),
                alt_text: Some("Original".to_owned()),
            },
        }])
        .expect("populate picture under forms protection");
    assert_eq!(
        list_document_content_controls(store.package())[0]
            .picture_alt
            .as_deref(),
        Some("Original")
    );

    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::PictureAltText(Some("Updated".to_owned())),
        }])
        .expect("update picture alt text under forms protection");
    assert_eq!(
        list_document_content_controls(store.package())[0]
            .picture_alt
            .as_deref(),
        Some("Updated")
    );

    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::PictureAltText(None),
        }])
        .expect("clear picture alt text");
    assert_eq!(
        list_document_content_controls(store.package())[0].picture_alt,
        None
    );
    validate_package_invariants(store.package()).expect("valid invariants");
}

#[test]
fn signature_line_sdt_authorization_fails_closed_in_community_and_delegates_to_provider() {
    use rocx_contracts::{
        CommunitySignatureProvider, EngineError, OoxmlSignatureProvider, OoxmlSignatureSummary,
        OoxmlSigningRequest, SecretCredential,
    };

    use super::{
        apply_sdt_op_with_signature_provider, authorize_signature_control_kind,
        authorize_signature_sdt_provider,
    };
    use crate::tree::{NodeIdAllocator, PartIndex};

    struct MockSignatureProvider {
        allow_sdt: bool,
    }
    impl OoxmlSignatureProvider for MockSignatureProvider {
        fn inspect_signatures(
            &self,
            _package_bytes: &[u8],
            _limits: &ResourceLimits,
        ) -> Result<OoxmlSignatureSummary, EngineError> {
            Ok(OoxmlSignatureSummary::default())
        }

        fn verify_signatures(
            &self,
            _package_bytes: &[u8],
            _limits: &ResourceLimits,
        ) -> Result<OoxmlSignatureSummary, EngineError> {
            Ok(OoxmlSignatureSummary::default())
        }

        fn sign_package(
            &self,
            package_bytes: &[u8],
            _request: &OoxmlSigningRequest,
            _credential: Option<&SecretCredential>,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            Ok(package_bytes.to_vec())
        }

        fn authorize_signature_line_sdt(&self) -> Result<(), EngineError> {
            if self.allow_sdt {
                Ok(())
            } else {
                Err(EngineError::DigitalSignatureUnsupported)
            }
        }
    }

    // Fail closed when None or CommunitySignatureProvider.
    for provider in [
        None,
        Some(&CommunitySignatureProvider as &dyn OoxmlSignatureProvider),
    ] {
        let err = authorize_signature_control_kind("signatureLine", provider)
            .expect_err("community must reject signatureLine");
        assert_eq!(
            err,
            StoreRejection::InvalidOperation(
                "digital signature content controls are not supported".to_owned()
            )
        );
        assert!(authorize_signature_control_kind("plainText", provider).is_ok());
        assert!(authorize_signature_sdt_provider(provider).is_err());
    }

    let mock_allow = MockSignatureProvider { allow_sdt: true };
    assert!(authorize_signature_control_kind("signatureLine", Some(&mock_allow)).is_ok());

    let sig_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Sign here</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
    );
    let mut pkg = pkg_with_settings(&sig_doc, &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#));
    let main_id = pkg.main_part_id().clone();
    let sdt_id = list_document_content_controls(&pkg)
        .into_iter()
        .next()
        .map(|c| c.sdt_id);
    assert!(sdt_id.is_none());

    let raw_sdt_id = pkg.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    let mut index = PartIndex::build(pkg.main_part());
    let mut alloc = NodeIdAllocator::from_part(pkg.main_part());
    let remove_op = TreeDocOp::RemoveContentControl {
        sdt_id: raw_sdt_id,
        keep_content: true,
    };

    let comm_err = apply_sdt_op_with_signature_provider(
        &mut pkg,
        &mut index,
        &main_id,
        &remove_op,
        &mut alloc,
        Some(&CommunitySignatureProvider),
    )
    .expect_err("community must reject signature SDT removal");
    assert_eq!(
        comm_err,
        StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned()
        )
    );

    apply_sdt_op_with_signature_provider(
        &mut pkg,
        &mut index,
        &main_id,
        &remove_op,
        &mut alloc,
        Some(&mock_allow),
    )
    .expect("mock pro signature provider authorizes signature SDT removal");
}

fn pkg_with_custom_xml(doc_xml: &str, custom_xml: &str, store_item_id: &str) -> OoxmlPackage {
    use crate::namespaces::{DS_NS, W15_NS};
    use crate::opc::{
        CONTENT_TYPE_CUSTOM_XML_PROPS, CONTENT_TYPE_XML, REL_TYPE_CUSTOM_XML,
        REL_TYPE_CUSTOM_XML_PROPS,
    };
    let _ = W15_NS;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/customXml/item1.xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/customXml/itemProps1.xml" ContentType="{CONTENT_TYPE_CUSTOM_XML_PROPS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_CUSTOM_XML}" Target="../customXml/item1.xml"/></Relationships>"#
    );
    let item_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_CUSTOM_XML_PROPS}" Target="itemProps1.xml"/></Relationships>"#
    );
    let props_xml = format!(
        r#"<ds:datastoreItem xmlns:ds="{DS_NS}" ds:itemID="{store_item_id}"><ds:schemaRefs/></ds:datastoreItem>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let entries: Vec<(String, &[u8])> = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("customXml/item1.xml".to_owned(), custom_xml.as_bytes()),
        (
            "customXml/_rels/item1.xml.rels".to_owned(),
            item_rels.as_bytes(),
        ),
        ("customXml/itemProps1.xml".to_owned(), props_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("build customXml zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse customXml package")
        .0
}

#[test]
fn data_bound_sdt_two_way_sync_updates_custom_xml_siblings_and_undo_redo() {
    use rocx_contracts::PartId;

    use crate::ops::sdt::{sync_sdts_from_custom_xml, update_custom_xml_node_and_sync};
    use crate::tree::OoxmlNode;

    let store_id = "{11111111-2222-3333-4444-555555555555}";
    let prefix = r#"xmlns:ns='urn:test'"#;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Customer A"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Stale</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Customer B"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Old</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Locked Customer"/>
                            <w:lock w:val="contentLocked"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let custom = r#"<ns:order xmlns:ns="urn:test"><ns:customer>Alice</ns:customer></ns:order>"#;
    let mut pkg = pkg_with_custom_xml(&doc, custom, store_id);

    // Initial CustomXML -> SDT pull sync refreshes both unlocked and locked display values.
    sync_sdts_from_custom_xml(&mut pkg).expect("initial sync");
    let controls = list_document_content_controls(&pkg);
    assert_eq!(controls.len(), 3);
    assert_eq!(controls[0].current_value, "Alice");
    assert_eq!(controls[1].current_value, "Alice");
    let sdt1 = controls[0].sdt_id;
    let sdt3_locked = controls[2].sdt_id;

    let mut store = TreeDocumentStore::new(pkg);

    // Editing content-locked bound SDT must still be rejected.
    let locked_err = store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: sdt3_locked,
            value: ContentControlValue::Text("Forbidden".to_owned()),
        }])
        .expect_err("contentLocked bound SDT must remain locked");
    assert!(matches!(locked_err, StoreRejection::ContentControlLocked));

    // Setting SDT 1 writes back to CustomXML and refreshes sibling SDT 2.
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: sdt1,
            value: ContentControlValue::Text("Bob".to_owned()),
        }])
        .expect("set bound sdt1");
    let controls = list_document_content_controls(store.package());
    assert_eq!(controls[0].current_value, "Bob");
    assert_eq!(controls[1].current_value, "Bob");
    let custom_part_id = PartId::new("customXml/item1.xml").unwrap();
    let custom_part = store
        .package()
        .part(&custom_part_id)
        .expect("customXml part");
    let custom_xml_str =
        String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap()).unwrap();
    assert!(custom_xml_str.contains(">Bob<"));

    // Undo reverts both SDTs and CustomXML to Alice; redo restores Bob.
    store.undo().expect("undo bound edit");
    let controls = list_document_content_controls(store.package());
    assert_eq!(controls[0].current_value, "Alice");
    assert_eq!(controls[1].current_value, "Alice");
    let custom_part = store.package().part(&custom_part_id).unwrap();
    assert!(
        String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap())
            .unwrap()
            .contains(">Alice<")
    );
    store.redo().expect("redo bound edit");
    assert_eq!(
        list_document_content_controls(store.package())[1].current_value,
        "Bob"
    );

    // Direct text insertion inside SDT 1 paragraph triggers two-way sync too.
    let sdt1_elem = find_element_in_part(store.package().main_part(), sdt1).unwrap();
    let sdt1_para = sdt1_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: sdt1_para,
            offset: 3,
            text: "!".to_owned(),
        }])
        .expect("insert text inside bound sdt");
    let controls = list_document_content_controls(store.package());
    assert_eq!(controls[0].current_value, "Bob!");
    assert_eq!(controls[1].current_value, "Bob!");

    // Programmatic CustomXML mutation syncs back to all bound SDTs.
    let mut raw_pkg = store.snapshot();
    update_custom_xml_node_and_sync(
        &mut raw_pkg,
        Some(store_id),
        "/ns:order/ns:customer",
        Some(prefix),
        "Carol",
    )
    .expect("update custom xml node and sync");
    let controls = list_document_content_controls(&raw_pkg);
    assert_eq!(controls[0].current_value, "Carol");
    assert_eq!(controls[1].current_value, "Carol");
}

#[test]
fn repeating_section_insert_duplicate_remove_reorder_and_gallery_sdts_round_trip() {
    use crate::namespaces::W15_NS;

    let store_id = "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Line Items"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/invoice/items/item"/>
                            <w15:repeatingSection>
                                <w15:sectionTitle w15:val="Item"/>
                            </w15:repeatingSection>
                        </w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent>
                                    <w:p><w:r><w:t>Item 1</w:t></w:r></w:p>
                                </w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                    <w:p><w:r><w:t>Tail</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let custom = r#"<invoice><items><item>First</item></items></invoice>"#;
    let pkg = pkg_with_custom_xml(&doc, custom, store_id);
    let mut store = TreeDocumentStore::new(pkg);

    let controls = list_document_content_controls(store.package());
    let section_id = controls
        .iter()
        .find(|c| matches!(c.kind, ContentControlKind::RepeatingSection { .. }))
        .expect("repeatingSection")
        .sdt_id;
    let first_item_id = controls
        .iter()
        .find(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .expect("repeatingSectionItem")
        .sdt_id;

    // Insert a second repeating section item (clones template + customXml item).
    store
        .transact([TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id: section_id,
            index: None,
        }])
        .expect("insert repeating section item");
    let items_after_insert: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_insert.len(), 2);

    // Duplicate item 0 before itself -> 3 items total.
    store
        .transact([TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id: first_item_id,
            insert_after: false,
        }])
        .expect("duplicate repeating section item");
    let items_after_dup: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_dup.len(), 3);

    // Reorder item 0 to index 2.
    store
        .transact([TreeDocOp::ReorderRepeatingSectionItem {
            item_sdt_id: items_after_dup[0].sdt_id,
            target_index: 2,
        }])
        .expect("reorder item");
    let items_after_reorder: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_reorder.len(), 3);

    // Remove middle item -> 2 items remain.
    store
        .transact([TreeDocOp::RemoveRepeatingSectionItem {
            item_sdt_id: items_after_reorder[1].sdt_id,
        }])
        .expect("remove item");
    let items_after_remove: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_remove.len(), 2);

    // Undo remove -> 3 items restored cleanly.
    store.undo().expect("undo remove");
    let items_after_undo: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_undo.len(), 3);

    // Insert all gallery / structure SDT kinds on the tail paragraph and verify classification.
    let tail_para = crate::ops::section::find_body(store.package().main_part())
        .unwrap()
        .children
        .iter()
        .filter_map(crate::tree::OoxmlNode::as_element)
        .rfind(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;
    for kind in [
        ContentControlKind::Group,
        ContentControlKind::Equation,
        ContentControlKind::Citation,
        ContentControlKind::Bibliography,
        ContentControlKind::DocPartObj {
            gallery: Some("Headers".to_owned()),
            category: Some("Built-In".to_owned()),
            unique: true,
        },
        ContentControlKind::DocPartList {
            gallery: Some("Cover Pages".to_owned()),
            category: None,
            unique: false,
        },
    ] {
        store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: tail_para,
                range: None,
                kind,
                alias: None,
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert gallery SDT");
    }
    let all_kinds: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .map(|c| c.kind)
        .collect();
    // Form-eligible gallery SDTs appear in list_document_content_controls;
    // non-form gallery SDTs (Group, Equation, Citation, Bibliography) are filtered out of form enumeration
    // while still preserved cleanly in canonical XML + layout.
    assert!(
        all_kinds
            .iter()
            .any(|k| matches!(k, ContentControlKind::DocPartObj { .. }))
    );
    assert!(
        all_kinds
            .iter()
            .any(|k| matches!(k, ContentControlKind::DocPartList { .. }))
    );
    let doc_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(doc_xml.contains("<w:group/>") || doc_xml.contains("<w:group "));
    assert!(doc_xml.contains("<w:equation/>") || doc_xml.contains("<w:equation "));
    assert!(doc_xml.contains("<w:citation/>") || doc_xml.contains("<w:citation "));
    assert!(doc_xml.contains("<w:bibliography/>") || doc_xml.contains("<w:bibliography "));
    assert!(doc_xml.contains("<w:docPartObj>"));
    assert!(doc_xml.contains("<w:docPartList>"));

    // Re-serialize and validate D9 parity.
    let zip = store
        .package()
        .to_bytes()
        .expect("serialize repeating + gallery package");
    let (reopened, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("reopen");
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
}

#[test]
fn unbound_child_sdt_and_paragraph_inside_bound_repeating_section_stay_editable() {
    use rocx_contracts::PartId;

    use crate::namespaces::W15_NS;
    use crate::tree::OoxmlNode;

    let store_id = "{99999999-1111-2222-3333-444444444444}";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/invoice/items/item"/>
                            <w15:repeatingSection><w15:sectionTitle w15:val="Row"/></w15:repeatingSection>
                        </w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent>
                                    <w:p>
                                        <w:r><w:t>Prefix </w:t></w:r>
                                        <w:sdt>
                                            <w:sdtPr><w:alias w:val="ChildLabel"/><w:text/></w:sdtPr>
                                            <w:sdtContent><w:r><w:t>Unbound</w:t></w:r></w:sdtContent>
                                        </w:sdt>
                                    </w:p>
                                </w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let custom = r#"<invoice><items><item><name>KeepMe</name></item></items></invoice>"#;
    let pkg = pkg_with_custom_xml(&doc, custom, store_id);
    let mut store = TreeDocumentStore::new(pkg);

    let controls = list_document_content_controls(store.package());
    let section_id = controls
        .iter()
        .find(|c| matches!(c.kind, ContentControlKind::RepeatingSection { .. }))
        .unwrap()
        .sdt_id;
    let child_sdt_id = controls
        .iter()
        .find(|c| c.alias.as_deref() == Some("ChildLabel"))
        .unwrap()
        .sdt_id;

    // Unbound child SDT inside data-bound repeatingSection stays editable and leaves parent XML intact.
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: child_sdt_id,
            value: ContentControlValue::Text("EditedChild".to_owned()),
        }])
        .expect("edit unbound child SDT inside data-bound repeatingSection");

    // Paragraph text insert inside data-bound repeatingSectionItem must not overwrite <item>.
    let child_para = find_element_in_part(store.package().main_part(), controls[1].sdt_id)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: child_para,
            offset: 0,
            text: "Lead: ".to_owned(),
        }])
        .expect("insert text inside repeatingSectionItem paragraph");

    let custom_part = store
        .package()
        .part(&PartId::new("customXml/item1.xml").unwrap())
        .unwrap();
    let custom_xml = String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap()).unwrap();
    assert!(custom_xml.contains("<name>KeepMe</name>"));

    // Two consecutive repeatingSection mutations keep PartIndex valid for subsequent edits.
    store
        .transact([
            TreeDocOp::InsertRepeatingSectionItem {
                repeating_section_id: section_id,
                index: None,
            },
            TreeDocOp::InsertRepeatingSectionItem {
                repeating_section_id: section_id,
                index: None,
            },
        ])
        .expect("consecutive repeating section inserts in one batch rebuild PartIndex");
    let after_items: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(after_items.len(), 3);
    store
        .transact([TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id: after_items[1].sdt_id,
            insert_after: true,
        }])
        .expect("duplicate newly indexed repeating item");

    // Inline insertion of RepeatingSection / RepeatingSectionItem must be rejected.
    for bad_kind in [
        ContentControlKind::RepeatingSection {
            section_title: None,
            allow_insert_delete: true,
        },
        ContentControlKind::RepeatingSectionItem,
    ] {
        let err = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: child_para,
                range: Some((0, 0)),
                kind: bad_kind,
                alias: None,
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect_err("inline repeatingSection must reject");
        assert!(matches!(err, StoreRejection::InvalidOperation(_)));
    }
}
