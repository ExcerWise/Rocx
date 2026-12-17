use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlNode};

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
fn handles_field_begin_adjacent_hyperlinks_unlocked_sdts_and_transparent_dir_cleanly() {
    // 1) Inserting at offset 0 before leading fldChar begin inserts before the field, never inside field code.
    let fld_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText>PAGE</w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p></w:body></w:document>"#
    );
    let mut fld_store = TreeDocumentStore::new(pkg_from_doc_xml(&fld_doc));
    let fld_p = fld_store.index().paragraphs()[0];
    fld_store
        .transact([TreeDocOp::InsertText {
            paragraph_id: fld_p,
            offset: 0,
            text: "Page ".to_owned(),
        }])
        .expect("insert before field");
    let p_elem = find_element_in_part(fld_store.package().main_part(), fld_p).unwrap();
    let first_run = p_elem.children[0].as_element().unwrap();
    assert_eq!(first_run.kind, NodeKind::Run);
    assert!(
        first_run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.kind == NodeKind::Text),
        "inserted run must precede leading fldChar begin"
    );
    assert_eq!(project_final_paragraph_text(p_elem), "Page 1");

    // 2) Adjacent hyperlinks: offset between link1 and link2 inserts a run between them, not at paragraph end.
    let link_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:hyperlink w:anchor="a"><w:r><w:t>One</w:t></w:r></w:hyperlink>
                <w:hyperlink w:anchor="b"><w:r><w:t>Two</w:t></w:r></w:hyperlink>
            </w:p></w:body></w:document>"#
    );
    let mut link_store = TreeDocumentStore::new(pkg_from_doc_xml(&link_doc));
    let link_p = link_store.index().paragraphs()[0];
    link_store
        .transact([TreeDocOp::InsertText {
            paragraph_id: link_p,
            offset: 3,
            text: " ".to_owned(),
        }])
        .expect("insert between adjacent hyperlinks");
    let lp = find_element_in_part(link_store.package().main_part(), link_p).unwrap();
    assert_eq!(lp.children.len(), 3);
    assert_eq!(
        lp.children[0].as_element().unwrap().kind,
        NodeKind::Hyperlink
    );
    assert_eq!(lp.children[1].as_element().unwrap().kind, NodeKind::Run);
    assert_eq!(
        lp.children[2].as_element().unwrap().kind,
        NodeKind::Hyperlink
    );

    // 3) Unlocked inline w:sdt and transparent w:dir support InsertText, DeleteText, and SplitParagraph.
    let sdt_dir_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>Name</w:t></w:r></w:sdtContent></w:sdt>
                <w:dir w:val="ltr"><w:r><w:t>Dir</w:t></w:r></w:dir>
            </w:p></w:body></w:document>"#
    );
    let mut wrap_store = TreeDocumentStore::new(pkg_from_doc_xml(&sdt_dir_doc));
    let wp = wrap_store.index().paragraphs()[0];
    wrap_store
        .transact([
            TreeDocOp::InsertText {
                paragraph_id: wp,
                offset: 2,
                text: "X".to_owned(),
            },
            TreeDocOp::DeleteText {
                paragraph_id: wp,
                start: 5,
                end: 6,
            },
        ])
        .expect("edit inside unlocked w:sdt + w:dir");
    let wp_elem = find_element_in_part(wrap_store.package().main_part(), wp).unwrap();
    assert_eq!(project_final_paragraph_text(wp_elem), "NaXmeir");

    wrap_store
        .transact([TreeDocOp::SplitParagraph {
            paragraph_id: wp,
            offset: 2,
            tail_style_id: None,
        }])
        .expect("split inside unlocked inline w:sdt succeeds");
    assert_eq!(wrap_store.index().paragraphs().len(), 2);
    let head = find_element_in_part(
        wrap_store.package().main_part(),
        wrap_store.index().paragraphs()[0],
    )
    .unwrap();
    let tail = find_element_in_part(
        wrap_store.package().main_part(),
        wrap_store.index().paragraphs()[1],
    )
    .unwrap();
    assert_eq!(project_final_paragraph_text(head), "Na");
    assert_eq!(project_final_paragraph_text(tail), "Xmeir");
}

#[test]
fn rejects_raw_newlines_in_text_and_sdt_wrapped_cell_final_block_delete() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc>
                    <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>OnlyInCell</w:t></w:r></w:p></w:sdtContent></w:sdt>
                </w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Body</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let cell_sdt_p = store.index().paragraphs()[0];
    let body_p = store.index().paragraphs()[1];
    let body_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .id;

    // Raw CR/LF rejected in InsertText and ReplaceStoryBlocks.
    assert!(matches!(
        store.transact([TreeDocOp::InsertText {
            paragraph_id: body_p,
            offset: 0,
            text: "a\nb".to_owned(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::InsertText {
            paragraph_id: body_p,
            offset: 0,
            text: "a\rb".to_owned(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::ReplaceStoryBlocks {
            story_root_id: body_id,
            paragraphs: vec!["line1\nline2".to_owned()],
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // DeleteBlock on sole paragraph inside <w:tc><w:sdt><w:sdtContent><w:p/></w:sdtContent></w:sdt></w:tc>
    // must fail with BlockRequired.
    assert_eq!(
        store.transact([TreeDocOp::DeleteBlock {
            block_id: cell_sdt_p,
        }]),
        Err(StoreRejection::BlockRequired)
    );
}

#[test]
fn outline_move_body_block_range_preserves_subtrees_sect_pr_and_undo() {
    use crate::package_edit::validate_package_invariants;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1 Alpha</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Table Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:bookmarkStart w:id="1" w:name="bm_alpha"/><w:r><w:t>Body Alpha</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1 Beta</w:t></w:r></w:p>
                <w:p><w:r><w:t>Body Beta</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#
    );
    let initial_pkg = pkg_from_doc_xml(&doc);
    let mut store = TreeDocumentStore::new(initial_pkg.clone());

    // Move [3..5) ("H1 Beta", "Body Beta") up to 0.
    store
        .transact([TreeDocOp::MoveBodyBlockRange {
            start_index: 3,
            end_index: 5,
            target_index: 0,
        }])
        .expect("move subtree up");
    validate_package_invariants(store.package()).expect("invariants hold after move up");

    let body = store.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    assert_eq!(body.children.len(), 6);
    assert!(
        body.children[5]
            .as_element()
            .is_some_and(|e| e.is_wml("sectPr"))
    );
    assert_eq!(
        project_final_paragraph_text(body.children[0].as_element().unwrap()),
        "H1 Beta"
    );
    assert_eq!(
        project_final_paragraph_text(body.children[1].as_element().unwrap()),
        "Body Beta"
    );
    assert_eq!(
        project_final_paragraph_text(body.children[2].as_element().unwrap()),
        "H1 Alpha"
    );
    assert_eq!(body.children[3].kind(), Some(NodeKind::Table));
    assert_eq!(
        project_final_paragraph_text(body.children[4].as_element().unwrap()),
        "Body Alpha"
    );
    assert!(store.index().bookmark("bm_alpha").is_some());

    // Reject invalid bounds, inverted range, inside-range target, and crossing sectPr.
    assert!(
        store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 2,
                end_index: 2,
                target_index: 0,
            }])
            .is_err()
    );
    assert!(
        store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 0,
                end_index: 3,
                target_index: 1,
            }])
            .is_err()
    );
    assert!(
        store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 4,
                end_index: 6,
                target_index: 0,
            }])
            .is_err()
    );
    assert!(
        store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 0,
                end_index: 2,
                target_index: 6,
            }])
            .is_err()
    );

    // Move [0..2) back down to 5 (right before sectPr) and verify undo/redo.
    store
        .transact([TreeDocOp::MoveBodyBlockRange {
            start_index: 0,
            end_index: 2,
            target_index: 5,
        }])
        .expect("move subtree down before sectPr");
    let body_after_down = store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        project_final_paragraph_text(body_after_down.children[0].as_element().unwrap()),
        "H1 Alpha"
    );
    assert_eq!(
        project_final_paragraph_text(body_after_down.children[3].as_element().unwrap()),
        "H1 Beta"
    );

    assert!(store.undo().is_some());
    assert!(store.undo().is_some());
    assert_eq!(store.package(), &initial_pkg);
    assert!(store.redo().is_some());
    assert!(store.redo().is_some());

    // No-op moves (target == start or target == end) succeed without pushing redundant undo.
    let rev_before_noop = store.revision();
    let noop_res = store
        .transact([TreeDocOp::MoveBodyBlockRange {
            start_index: 0,
            end_index: 2,
            target_index: 0,
        }])
        .expect("no-op move");
    assert_eq!(noop_res.from_revision, rev_before_noop);
    assert_eq!(noop_res.to_revision, rev_before_noop);

    // Moving on a body without trailing sectPr works cleanly up to children.len().
    let no_sect_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>One</w:t></w:r></w:p>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Two</w:t></w:r></w:p></w:sdtContent></w:sdt>
                <w:p><w:r><w:t>Three</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut no_sect_store = TreeDocumentStore::new(pkg_from_doc_xml(&no_sect_doc));
    no_sect_store
        .transact([TreeDocOp::MoveBodyBlockRange {
            start_index: 0,
            end_index: 2,
            target_index: 3,
        }])
        .expect("move including SDT without sectPr");
    let ns_body = no_sect_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        project_final_paragraph_text(ns_body.children[0].as_element().unwrap()),
        "Three"
    );
    assert_eq!(ns_body.children[1].kind(), Some(NodeKind::Paragraph));
    assert_eq!(ns_body.children[2].kind(), Some(NodeKind::ContentControl));
}
