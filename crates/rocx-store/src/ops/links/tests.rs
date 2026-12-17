use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_HYPERLINK, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, TargetMode,
    write_zip_deterministic,
};
use crate::ops::{
    HeaderFooterKind, HeaderFooterType, LifecycleOp, TreeDocOp, find_element_in_part,
};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::store::{StoryScope, TransactionOptions, TreeDocumentStore, TreePackageStore};
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

fn fixture_pkg(doc_xml: &str) -> OoxmlPackage {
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

fn find_hyperlinks(elem: &OoxmlElement) -> Vec<OoxmlElement> {
    let mut out = Vec::new();
    for child in &elem.children {
        if let Some(e) = child.as_element() {
            if e.kind == NodeKind::Hyperlink {
                out.push((**e).clone());
            } else {
                out.extend(find_hyperlinks(e));
            }
        }
    }
    out
}

#[test]
fn hyperlink_anchor_set_target_preserves_attrs_and_remove_gcs_unused_rels() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p>
                <w:r><w:t xml:space="preserve">One </w:t></w:r>
                <w:hyperlink w:tgtFrame="_blank" w:docLocation="loc1" w:history="0" w:anchor="InitMark"><w:r><w:t>Two</w:t></w:r></w:hyperlink>
                <w:r><w:t xml:space="preserve"> Three</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc));
    let p0 = store.index().paragraphs()[0];
    let main_id = store.package().main_part_id().clone();

    // Anchor-only InsertHyperlink does not create any hyperlink .rels entry.
    store
        .transact([TreeDocOp::InsertHyperlink {
            paragraph_id: p0,
            start: 8,
            end: 13,
            url: None,
            anchor: Some("SecAnchor".to_owned()),
            tooltip: Some("Jump".to_owned()),
        }])
        .expect("insert anchor hyperlink");
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .all(|r| r.rel_type != REL_TYPE_HYPERLINK)
    );

    let links = find_hyperlinks(&store.package().main_part().root);
    assert_eq!(links.len(), 2);
    let first_link_id = links[0].id;
    assert_eq!(links[1].wml_attr("anchor"), Some("SecAnchor"));
    assert_eq!(links[1].wml_attr("tooltip"), Some("Jump"));

    // Retarget first hyperlink to external URL -> creates rel AND preserves tgtFrame/docLocation/history.
    store
        .transact([TreeDocOp::SetHyperlinkTarget {
            hyperlink_id: first_link_id,
            url: Some("https://one.example".to_owned()),
            anchor: None,
            tooltip: Some(Some("ExtTip".to_owned())),
        }])
        .expect("set external hyperlink target");
    let updated_first = find_element_in_part(store.package().main_part(), first_link_id).unwrap();
    assert_eq!(updated_first.wml_attr("tgtFrame"), Some("_blank"));
    assert_eq!(updated_first.wml_attr("docLocation"), Some("loc1"));
    assert_eq!(updated_first.wml_attr("history"), Some("0"));
    assert_eq!(updated_first.wml_attr("tooltip"), Some("ExtTip"));
    assert_eq!(updated_first.wml_attr("anchor"), None);
    let ext_rels: Vec<_> = store
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_HYPERLINK)
        .collect();
    assert_eq!(ext_rels.len(), 1);
    assert_eq!(ext_rels[0].raw_target, "https://one.example");

    // Retarget again to another URL -> replaces and GCs old rel cleanly.
    store
        .transact([TreeDocOp::SetHyperlinkTarget {
            hyperlink_id: first_link_id,
            url: Some("https://two.example".to_owned()),
            anchor: None,
            tooltip: None,
        }])
        .expect("update external hyperlink target");
    let ext_rels_2: Vec<_> = store
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_HYPERLINK)
        .collect();
    assert_eq!(ext_rels_2.len(), 1);
    assert_eq!(ext_rels_2[0].raw_target, "https://two.example");

    // RemoveHyperlink unwraps run and garbage-collects now-unused external rel.
    store
        .transact([TreeDocOp::RemoveHyperlink {
            hyperlink_id: first_link_id,
        }])
        .expect("remove hyperlink");
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .all(|r| r.rel_type != REL_TYPE_HYPERLINK)
    );
}

#[test]
fn links_and_bookmarks_refuse_surrogate_revision_and_work_in_headers() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>A😀B</w:t></w:r></w:p>
                <w:p><w:r><w:t>Keep</w:t></w:r><w:ins w:id="1" w:author="U"><w:r><w:t>Rev</w:t></w:r></w:ins></w:p>
            </w:body></w:document>"#
    );
    let mut pkg_store = TreePackageStore::new(fixture_pkg(&doc));
    let p0 = pkg_store.body().index().paragraphs()[0];
    let p1 = pkg_store.body().index().paragraphs()[1];

    // "😀" occupies UTF-16 indices 1..3; splitting at 2 must fail.
    assert_eq!(
        pkg_store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertHyperlink {
                paragraph_id: p0,
                start: 0,
                end: 2,
                url: Some("https://example.com".to_owned()),
                anchor: None,
                tooltip: None,
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::SplitsSurrogatePair)
    );
    assert_eq!(
        pkg_store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertBookmark {
                paragraph_id: p0,
                start: 2,
                end: 3,
                name: "BadSplit".to_owned(),
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::SplitsSurrogatePair)
    );
    assert_eq!(
        pkg_store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertHyperlink {
                paragraph_id: p1,
                start: 3,
                end: 6,
                url: Some("https://example.com".to_owned()),
                anchor: None,
                tooltip: None,
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::TrackedChangesUnsupported)
    );

    // Create default header, insert text + external hyperlink inside header story, test undo/redo + D9.
    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("create header");
    let hdr_rel = pkg_store
        .package()
        .relationships()
        .for_owner(Some(pkg_store.package().main_part_id()))
        .iter()
        .find(|r| r.target_mode == TargetMode::Internal && r.raw_target == "header1.xml")
        .unwrap()
        .id
        .clone();
    let hdr_scope = StoryScope::HeaderFooter { rel_id: hdr_rel };
    let hdr_p0 = pkg_store
        .story_store(hdr_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    pkg_store
        .transact_story(
            hdr_scope.clone(),
            [
                TreeDocOp::InsertText {
                    paragraph_id: hdr_p0,
                    offset: 0,
                    text: "HeaderLink".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: hdr_p0,
                    start: 0,
                    end: 10,
                    url: Some("https://hdr.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("insert header hyperlink");

    let hdr_part_id = pkg_store
        .story_store(hdr_scope)
        .unwrap()
        .target_part_id()
        .clone();
    assert_eq!(
        pkg_store
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .len(),
        1
    );
    assert!(pkg_store.undo().is_some());
    assert!(
        pkg_store
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .is_empty()
    );
    assert!(pkg_store.redo().is_some());
    assert_eq!(
        pkg_store
            .package()
            .relationships()
            .for_owner(Some(&hdr_part_id))
            .len(),
        1
    );

    let saved = pkg_store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(pkg_store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(pkg_store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn collapsed_zero_bookmark_stays_at_offset_zero() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:bookmarkStart w:id="1" w:name="Outer"/><w:r><w:t>World</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc));
    let p0 = store.index().paragraphs()[0];
    let p1 = store.index().paragraphs()[1];

    store
        .transact([
            TreeDocOp::InsertBookmark {
                paragraph_id: p0,
                start: 0,
                end: 0,
                name: "ZeroPlain".to_owned(),
            },
            TreeDocOp::InsertBookmark {
                paragraph_id: p1,
                start: 0,
                end: 0,
                name: "ZeroWithPpr".to_owned(),
            },
        ])
        .expect("insert collapsed bookmarks at offset 0");

    let p0_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
    let p0_kinds: Vec<NodeKind> = p0_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        p0_kinds,
        vec![
            NodeKind::BookmarkStart,
            NodeKind::BookmarkEnd,
            NodeKind::Run
        ],
        "collapsed (0, 0) bookmark must precede the first run rather than wrapping the paragraph"
    );
    let bm_start = p0_elem.children[0].as_element().unwrap();
    let bm_end = p0_elem.children[1].as_element().unwrap();
    assert_eq!(bm_start.wml_attr("name"), Some("ZeroPlain"));
    assert_eq!(bm_start.wml_attr("id"), bm_end.wml_attr("id"));

    let p1_elem = find_element_in_part(store.package().main_part(), p1).unwrap();
    let p1_kinds: Vec<NodeKind> = p1_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        p1_kinds,
        vec![
            NodeKind::ParagraphProperties,
            NodeKind::BookmarkStart,
            NodeKind::BookmarkStart,
            NodeKind::BookmarkEnd,
            NodeKind::Run,
            NodeKind::BookmarkEnd,
        ]
    );

    let saved = store.package().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
}

#[test]
fn set_and_remove_hyperlink_reject_revision_ancestor() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:ins w:id="1" w:author="A"><w:hyperlink w:anchor="A"><w:r><w:t>InsLink</w:t></w:r></w:hyperlink></w:ins>
                <w:del w:id="2" w:author="A"><w:hyperlink w:anchor="B"><w:r><w:delText>DelLink</w:delText></w:r></w:hyperlink></w:del>
            </w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(fixture_pkg(&doc));
    let links = find_hyperlinks(&store.package().main_part().root);
    assert_eq!(links.len(), 2);

    for link in &links {
        assert_eq!(
            store.transact([TreeDocOp::SetHyperlinkTarget {
                hyperlink_id: link.id,
                url: Some("https://blocked.example".to_owned()),
                anchor: None,
                tooltip: None,
            }]),
            Err(StoreRejection::TrackedChangesUnsupported)
        );
        assert_eq!(
            store.transact([TreeDocOp::RemoveHyperlink {
                hyperlink_id: link.id,
            }]),
            Err(StoreRejection::TrackedChangesUnsupported)
        );
    }
}

fn build_two_section_forms_link_pkg(sec0_open: bool, sec1_open: bool) -> OoxmlPackage {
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
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let fp0 = if sec0_open {
        r#"<w:formProt w:val="0"/>"#
    } else {
        ""
    };
    let fp1 = if sec1_open {
        r#"<w:formProt w:val="0"/>"#
    } else {
        ""
    };
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:bookmarkStart w:id="1" w:name="Sec0Mark"/><w:hyperlink w:anchor="S0"><w:r><w:t>Sec0Link</w:t></w:r></w:hyperlink><w:bookmarkEnd w:id="1"/></w:p>
                <w:p><w:pPr><w:sectPr>{fp0}</w:sectPr></w:pPr></w:p>
                <w:p><w:bookmarkStart w:id="2" w:name="Sec1Mark"/><w:hyperlink w:anchor="S1"><w:r><w:t>Sec1Link</w:t></w:r></w:hyperlink><w:bookmarkEnd w:id="2"/></w:p>
                <w:sectPr>{fp1}</w:sectPr>
            </w:body></w:document>"#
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
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

#[test]
fn forms_protection_governs_hyperlink_and_bookmark_ops_per_section() {
    // Case A: Sec0 unprotected (<w:formProt w:val="0"/>), Sec1 protected (catches false rejections in Sec0).
    let mut store_a = TreeDocumentStore::new(build_two_section_forms_link_pkg(true, false));
    let links_a = find_hyperlinks(&store_a.package().main_part().root);
    let (sec0_link, sec1_link) = (links_a[0].id, links_a[1].id);

    assert_eq!(
        store_a.transact([TreeDocOp::SetHyperlinkTarget {
            hyperlink_id: sec1_link,
            url: Some("https://blocked.example".to_owned()),
            anchor: None,
            tooltip: None,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store_a.transact([TreeDocOp::RemoveHyperlink {
            hyperlink_id: sec1_link,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store_a.transact([TreeDocOp::DeleteBookmark {
            name: "Sec1Mark".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    store_a
        .transact([
            TreeDocOp::SetHyperlinkTarget {
                hyperlink_id: sec0_link,
                url: Some("https://allowed-s0.example".to_owned()),
                anchor: None,
                tooltip: None,
            },
            TreeDocOp::DeleteBookmark {
                name: "Sec0Mark".to_owned(),
            },
            TreeDocOp::RemoveHyperlink {
                hyperlink_id: sec0_link,
            },
        ])
        .expect(
            "unprotected section 0 permits SetHyperlinkTarget, DeleteBookmark, and RemoveHyperlink",
        );

    // Case B: Sec0 protected, Sec1 unprotected (<w:formProt w:val="0"/>) (catches false permissions in Sec0).
    let mut store_b = TreeDocumentStore::new(build_two_section_forms_link_pkg(false, true));
    let links_b = find_hyperlinks(&store_b.package().main_part().root);
    let (sec0_link_b, sec1_link_b) = (links_b[0].id, links_b[1].id);

    assert_eq!(
        store_b.transact([TreeDocOp::SetHyperlinkTarget {
            hyperlink_id: sec0_link_b,
            url: Some("https://blocked.example".to_owned()),
            anchor: None,
            tooltip: None,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store_b.transact([TreeDocOp::RemoveHyperlink {
            hyperlink_id: sec0_link_b,
        }]),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store_b.transact([TreeDocOp::DeleteBookmark {
            name: "Sec0Mark".to_owned(),
        }]),
        Err(StoreRejection::DocumentProtected)
    );

    store_b
        .transact([
            TreeDocOp::SetHyperlinkTarget {
                hyperlink_id: sec1_link_b,
                url: Some("https://allowed-s1.example".to_owned()),
                anchor: None,
                tooltip: None,
            },
            TreeDocOp::DeleteBookmark {
                name: "Sec1Mark".to_owned(),
            },
            TreeDocOp::RemoveHyperlink {
                hyperlink_id: sec1_link_b,
            },
        ])
        .expect(
            "unprotected section 1 permits SetHyperlinkTarget, DeleteBookmark, and RemoveHyperlink",
        );
}
