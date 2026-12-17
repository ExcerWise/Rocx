use std::collections::BTreeSet;

use rocx_contracts::{PartId, ResourceLimits};

use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::package::OoxmlPackage;
use crate::package_edit::validate_package_invariants;
use crate::revision_view::list_comments;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlNode};

fn minimal_store(body_xml: &str) -> TreeDocumentStore {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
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
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    TreeDocumentStore::new(pkg)
}

#[test]
fn comment_create_reply_edit_resolve_and_delete_preserve_para_id_and_clean_markers() {
    let mut store = minimal_store("<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>");
    let p_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([
            TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000010".to_owned(),
                author: "Alice".to_owned(),
                initials: "AL".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "Root note".to_owned(),
                anchor_paragraph_id: p_id,
                start: 0,
                end: 5,
            },
            TreeDocOp::ReplyToComment {
                comment_id: "2".to_owned(),
                para_id: "00000011".to_owned(),
                parent_para_id: "00000010".to_owned(),
                author: "Bob".to_owned(),
                initials: "BB".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
                text: "Reply note".to_owned(),
            },
            TreeDocOp::EditCommentText {
                comment_id: "1".to_owned(),
                text: "Updated root".to_owned(),
            },
            TreeDocOp::SetCommentDone {
                para_id: "00000010".to_owned(),
                done: true,
            },
        ])
        .unwrap();

    let comments = list_comments(store.package());
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].text, "Updated root");
    assert_eq!(comments[0].para_id.as_deref(), Some("00000010"));
    assert!(comments[0].done);
    assert_eq!(comments[1].parent_comment_id.as_deref(), Some("1"));
    validate_package_invariants(store.package()).unwrap();

    store
        .transact([TreeDocOp::DeleteCommentThread {
            comment_ids: BTreeSet::from(["1".to_owned(), "2".to_owned()]),
        }])
        .unwrap();

    assert!(
        store
            .package()
            .part(&PartId::new("word/comments.xml").unwrap())
            .is_none()
    );
    assert!(
        store
            .package()
            .part(&PartId::new("word/commentsExtended.xml").unwrap())
            .is_none()
    );
    let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
    let has_marker = p.children.iter().any(|c| {
        c.as_element().is_some_and(|e| {
            matches!(
                e.kind,
                NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd
            ) || e.children.iter().any(|rc| {
                rc.as_element()
                    .is_some_and(|re| re.kind == NodeKind::CommentReference)
            })
        })
    });
    assert!(!has_marker);
    assert_eq!(
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::Run)
            .count(),
        2
    );
    validate_package_invariants(store.package()).unwrap();
}

#[test]
fn comments_anchor_in_header_and_footnotes_with_save_reopen_round_trip() {
    use crate::opc::{
        CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId2" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#
    );
    let hdr =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr text</w:t></w:r></w:p></w:hdr>"#);
    let fn_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>Fn text</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let hdr_part_id = PartId::new("word/header1.xml").unwrap();
    let fn_part_id = PartId::new("word/footnotes.xml").unwrap();
    let hdr_p_id = pkg.part(&hdr_part_id).unwrap().root.children[0]
        .as_element()
        .unwrap()
        .id;
    let fn_p_id = pkg.part(&fn_part_id).unwrap().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    let mut store = TreeDocumentStore::new(pkg);
    store
        .transact_with(Default::default(), |ctx| {
            ctx.apply_to(
                &hdr_part_id,
                &TreeDocOp::CreateComment {
                    comment_id: "10".to_owned(),
                    para_id: "00000100".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "A".to_owned(),
                    date: "2026-11-22T12:00:00Z".to_owned(),
                    text: "Hdr note".to_owned(),
                    anchor_paragraph_id: hdr_p_id,
                    start: 0,
                    end: 3,
                },
            )?;
            ctx.apply_to(
                &fn_part_id,
                &TreeDocOp::CreateComment {
                    comment_id: "11".to_owned(),
                    para_id: "00000101".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "B".to_owned(),
                    date: "2026-11-22T12:01:00Z".to_owned(),
                    text: "Fn note".to_owned(),
                    anchor_paragraph_id: fn_p_id,
                    start: 0,
                    end: 2,
                },
            )
        })
        .unwrap();

    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    validate_package_invariants(&reopened).unwrap();
    let comments = list_comments(&reopened);
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].anchored_part.as_ref(), Some(&hdr_part_id));
    assert_eq!(comments[1].anchored_part.as_ref(), Some(&fn_part_id));

    let mut cleanup_store = TreeDocumentStore::new(reopened);
    cleanup_store
        .transact([TreeDocOp::DeleteCommentThread {
            comment_ids: BTreeSet::from(["10".to_owned(), "11".to_owned()]),
        }])
        .unwrap();
    assert!(list_comments(cleanup_store.package()).is_empty());
    validate_package_invariants(cleanup_store.package()).unwrap();
}

#[test]
fn comments_reject_invalid_ids_cycles_missing_parents_and_support_collapsed_anchors() {
    use crate::errors::StoreRejection;

    let mut store = minimal_store("<w:p><w:r><w:t>Anchor target</w:t></w:r></w:p>");
    let p_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    // Invalid zero / non-hex para_id, whitespace/empty comment_id, and bad control characters reject cleanly.
    for bad_para_id in ["00000000", "ZZZZ1234", "1234"] {
        assert!(matches!(
            store.transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: bad_para_id.to_owned(),
                author: "Alice".to_owned(),
                initials: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "Note".to_owned(),
                anchor_paragraph_id: p_id,
                start: 0,
                end: 0,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
    for bad_cid in ["", "   ", "1 2"] {
        assert!(matches!(
            store.transact([TreeDocOp::CreateComment {
                comment_id: bad_cid.to_owned(),
                para_id: "00000010".to_owned(),
                author: "Alice".to_owned(),
                initials: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "Note".to_owned(),
                anchor_paragraph_id: p_id,
                start: 0,
                end: 0,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
    assert!(matches!(
        store.transact([TreeDocOp::CreateComment {
            comment_id: "1".to_owned(),
            para_id: "00000010".to_owned(),
            author: "Alice\0Bad".to_owned(),
            initials: "A".to_owned(),
            date: "2026-11-22T10:00:00Z".to_owned(),
            text: "Note".to_owned(),
            anchor_paragraph_id: p_id,
            start: 0,
            end: 0,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // Collapsed anchor [6, 6) succeeds and orders CommentRangeStart before CommentRangeEnd.
    store
        .transact([TreeDocOp::CreateComment {
            comment_id: "1".to_owned(),
            para_id: "00000010".to_owned(),
            author: "Alice".to_owned(),
            initials: "A".to_owned(),
            date: "2026-11-22T10:00:00Z".to_owned(),
            text: "Collapsed".to_owned(),
            anchor_paragraph_id: p_id,
            start: 6,
            end: 6,
        }])
        .unwrap();
    let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
    let start_pos = p
        .children
        .iter()
        .position(|c| {
            c.as_element()
                .is_some_and(|e| e.kind == NodeKind::CommentRangeStart)
        })
        .unwrap();
    let end_pos = p
        .children
        .iter()
        .position(|c| {
            c.as_element()
                .is_some_and(|e| e.kind == NodeKind::CommentRangeEnd)
        })
        .unwrap();
    assert!(start_pos < end_pos);
    validate_package_invariants(store.package()).unwrap();
    let saved = store.package().to_bytes().unwrap();
    OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();

    // Duplicate comment_id, duplicate para_id, self-reply cycle, and missing parent_para_id fail cleanly.
    assert!(matches!(
        store.transact([TreeDocOp::CreateComment {
            comment_id: "1".to_owned(),
            para_id: "00000011".to_owned(),
            author: "Bob".to_owned(),
            initials: "B".to_owned(),
            date: "2026-11-22T10:01:00Z".to_owned(),
            text: "Dup cid".to_owned(),
            anchor_paragraph_id: p_id,
            start: 0,
            end: 6,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::CreateComment {
            comment_id: "2".to_owned(),
            para_id: "00000010".to_owned(),
            author: "Bob".to_owned(),
            initials: "B".to_owned(),
            date: "2026-11-22T10:01:00Z".to_owned(),
            text: "Dup pid".to_owned(),
            anchor_paragraph_id: p_id,
            start: 0,
            end: 6,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        store.transact([TreeDocOp::ReplyToComment {
            comment_id: "2".to_owned(),
            para_id: "00000010".to_owned(),
            parent_para_id: "00000010".to_owned(),
            author: "Bob".to_owned(),
            initials: "B".to_owned(),
            date: "2026-11-22T10:01:00Z".to_owned(),
            text: "Self cycle".to_owned(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(
        store
            .transact([TreeDocOp::ReplyToComment {
                comment_id: "2".to_owned(),
                para_id: "00000012".to_owned(),
                parent_para_id: "DEADBEEF".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
                text: "Missing parent".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::NodeNotFound
    );
    assert!(matches!(
        store.transact([TreeDocOp::ReplyToComment {
            comment_id: "1".to_owned(),
            para_id: "00000012".to_owned(),
            parent_para_id: "00000010".to_owned(),
            author: "Bob".to_owned(),
            initials: "B".to_owned(),
            date: "2026-11-22T10:01:00Z".to_owned(),
            text: "Dup reply cid".to_owned(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
    store
        .transact([TreeDocOp::ReplyToComment {
            comment_id: "2".to_owned(),
            para_id: "00000012".to_owned(),
            parent_para_id: "00000010".to_owned(),
            author: "Bob".to_owned(),
            initials: "B".to_owned(),
            date: "2026-11-22T10:01:00Z".to_owned(),
            text: "Valid reply".to_owned(),
        }])
        .unwrap();
    assert!(matches!(
        store.transact([TreeDocOp::ReplyToComment {
            comment_id: "3".to_owned(),
            para_id: "00000012".to_owned(),
            parent_para_id: "00000010".to_owned(),
            author: "Bob".to_owned(),
            initials: "B".to_owned(),
            date: "2026-11-22T10:02:00Z".to_owned(),
            text: "Dup reply pid".to_owned(),
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn rich_comments_round_trip_formatting_lists_hyperlinks_and_sanitizes_hostile_urls() {
    use crate::errors::StoreRejection;
    use crate::revision_view::{
        CommentListKind, CommentListMarker, CommentRichParagraph, CommentRichSpan, CommentRunStyle,
    };

    let mut store = minimal_store("<w:p><w:r><w:t>Rich anchor target text</w:t></w:r></w:p>");
    let p0 = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    let rich_paragraphs = vec![
        CommentRichParagraph {
            para_id: Some("10000001".to_owned()),
            list: None,
            spans: vec![
                CommentRichSpan {
                    text: "Intro ".to_owned(),
                    style: CommentRunStyle {
                        bold: true,
                        italic: true,
                        underline: true,
                        color: Some("AA2211".to_owned()),
                        font_family: Some("Georgia".to_owned()),
                    },
                    hyperlink_url: None,
                    hyperlink_anchor: None,
                },
                CommentRichSpan {
                    text: "SpecLink".to_owned(),
                    style: CommentRunStyle::default(),
                    hyperlink_url: Some("https://example.org/spec".to_owned()),
                    hyperlink_anchor: None,
                },
            ],
        },
        CommentRichParagraph {
            para_id: Some("10000002".to_owned()),
            list: Some(CommentListMarker {
                kind: CommentListKind::Bullet,
                ilvl: 0,
                num_id: None,
                marker_text: "•".to_owned(),
            }),
            spans: vec![CommentRichSpan {
                text: "Bullet item".to_owned(),
                style: CommentRunStyle::default(),
                hyperlink_url: None,
                hyperlink_anchor: None,
            }],
        },
        CommentRichParagraph {
            para_id: Some("10000003".to_owned()),
            list: Some(CommentListMarker {
                kind: CommentListKind::Ordered,
                ilvl: 1,
                num_id: None,
                marker_text: "1.".to_owned(),
            }),
            spans: vec![CommentRichSpan {
                text: "Ordered item".to_owned(),
                style: CommentRunStyle {
                    italic: true,
                    ..CommentRunStyle::default()
                },
                hyperlink_url: None,
                hyperlink_anchor: Some("SecAnchor".to_owned()),
            }],
        },
    ];

    store
        .transact([TreeDocOp::CreateRichComment {
            comment_id: "1".to_owned(),
            para_id: "10000001".to_owned(),
            author: "Alice".to_owned(),
            initials: "AL".to_owned(),
            date: "2026-12-01T10:00:00Z".to_owned(),
            paragraphs: rich_paragraphs,
            mentions: Vec::new(),
            task: None,
            anchor_paragraph_id: p0,
            start: 0,
            end: 11,
        }])
        .unwrap();
    validate_package_invariants(store.package()).expect("rich create valid");

    // Reject hostile javascript: hyperlink inside rich comment spans.
    let hostile_res = store.transact([TreeDocOp::ReplyToRichComment {
        comment_id: "2".to_owned(),
        para_id: "20000001".to_owned(),
        parent_para_id: "10000001".to_owned(),
        author: "Mallory".to_owned(),
        initials: "M".to_owned(),
        date: "2026-12-01T10:01:00Z".to_owned(),
        paragraphs: vec![CommentRichParagraph {
            para_id: None,
            list: None,
            spans: vec![CommentRichSpan {
                text: "bad".to_owned(),
                style: CommentRunStyle::default(),
                hyperlink_url: Some("javascript:alert(1)".to_owned()),
                hyperlink_anchor: None,
            }],
        }],
        mentions: Vec::new(),
        task: None,
    }]);
    assert!(matches!(hostile_res, Err(StoreRejection::InvalidArgs(_))));

    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    let comments = list_comments(&reopened);
    assert_eq!(comments.len(), 1);
    let c = &comments[0];
    assert_eq!(c.rich_paragraphs.len(), 3);
    let emitted_para_ids: Vec<&str> = c
        .rich_paragraphs
        .iter()
        .filter_map(|p| p.para_id.as_deref())
        .collect();
    let unique_para_ids: BTreeSet<&str> = emitted_para_ids.iter().copied().collect();
    assert_eq!(
        emitted_para_ids.len(),
        3,
        "every paragraph inside rich comment should emit a distinct w14:paraId"
    );
    assert_eq!(
        unique_para_ids.len(),
        3,
        "colliding input paraId on non-final paragraph must be deduplicated"
    );
    assert_eq!(c.para_id.as_deref(), Some("10000001"));
    assert_eq!(c.rich_paragraphs[0].spans[0].text, "Intro ");
    assert!(c.rich_paragraphs[0].spans[0].style.bold);
    assert!(c.rich_paragraphs[0].spans[0].style.italic);
    assert!(c.rich_paragraphs[0].spans[0].style.underline);
    assert_eq!(
        c.rich_paragraphs[0].spans[0].style.color.as_deref(),
        Some("AA2211")
    );
    assert_eq!(
        c.rich_paragraphs[0].spans[0].style.font_family.as_deref(),
        Some("Georgia")
    );
    assert_eq!(
        c.rich_paragraphs[0].spans[1].hyperlink_url.as_deref(),
        Some("https://example.org/spec")
    );
    assert_eq!(
        c.rich_paragraphs[1].list.as_ref().map(|m| m.kind),
        Some(CommentListKind::Bullet)
    );
    assert_eq!(
        c.rich_paragraphs[2].list.as_ref().map(|m| m.kind),
        Some(CommentListKind::Ordered)
    );
    assert_eq!(
        c.rich_paragraphs[2].spans[0].hyperlink_anchor.as_deref(),
        Some("SecAnchor")
    );

    // Editing removes the external hyperlink and garbage-collects the orphaned rel.
    store
        .transact([TreeDocOp::EditRichComment {
            comment_id: "1".to_owned(),
            paragraphs: vec![CommentRichParagraph {
                para_id: None,
                list: None,
                spans: vec![CommentRichSpan {
                    text: "Updated plain rich".to_owned(),
                    style: CommentRunStyle {
                        bold: true,
                        ..CommentRunStyle::default()
                    },
                    hyperlink_url: None,
                    hyperlink_anchor: None,
                }],
            }],
            mentions: Vec::new(),
        }])
        .unwrap();
    validate_package_invariants(store.package()).expect("edit rich valid");
    let comments_id = PartId::new("word/comments.xml").unwrap();
    let has_rel = !store
        .package()
        .relationships()
        .for_owner(Some(&comments_id))
        .is_empty();
    assert!(
        !has_rel,
        "orphaned external comment hyperlink relationship should be GC'd"
    );
    assert_eq!(
        list_comments(store.package())[0].para_id.as_deref(),
        Some("10000001")
    );
}

#[test]
fn modern_comments_sync_comments_ids_extensible_and_people_and_clean_up_on_delete() {
    use crate::namespaces::{W16CEX_NS, W16CID_NS, XmlNamespace};
    use crate::revision_view::{CommentMention, CommentReaction, CommentTaskState};

    let mut store = minimal_store("<w:p><w:r><w:t>Sync test body</w:t></w:r></w:p>");
    let p0 = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([TreeDocOp::CreateComment {
            comment_id: "1".to_owned(),
            para_id: "000000A1".to_owned(),
            author: "Alice".to_owned(),
            initials: "A".to_owned(),
            date: "2026-12-01T12:00:00Z".to_owned(),
            text: "Check @Bob please".to_owned(),
            anchor_paragraph_id: p0,
            start: 0,
            end: 9,
        }])
        .unwrap();
    store
        .transact([TreeDocOp::ReplyToComment {
            comment_id: "2".to_owned(),
            para_id: "000000A2".to_owned(),
            parent_para_id: "000000A1".to_owned(),
            author: "Bob".to_owned(),
            initials: "B".to_owned(),
            date: "2026-12-01T12:05:00Z".to_owned(),
            text: "On it".to_owned(),
        }])
        .unwrap();
    store
        .transact([TreeDocOp::SetCommentTask {
            para_id: "000000A1".to_owned(),
            task: Some(CommentTaskState {
                is_task: true,
                done: false,
                assignee: Some("Carol".to_owned()),
                assignee_user_id: Some("carol@example.com".to_owned()),
                provider_id: Some("None".to_owned()),
                title: Some("Follow up".to_owned()),
            }),
        }])
        .unwrap();
    store
        .transact([TreeDocOp::AddCommentReaction {
            para_id: "000000A1".to_owned(),
            reaction: CommentReaction {
                reaction_type: "like".to_owned(),
                author: "Dan".to_owned(),
                user_id: Some("dan@example.com".to_owned()),
                provider_id: Some("None".to_owned()),
                date_utc: Some("2026-12-01T12:06:00Z".to_owned()),
            },
        }])
        .unwrap();
    let _unused = CommentMention::default();
    validate_package_invariants(store.package()).expect("modern sidecars valid");

    let cids_part = store
        .package()
        .part(&PartId::new("word/commentsIds.xml").unwrap())
        .expect("commentsIds.xml synced");
    let cid_entries: Vec<_> = cids_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.namespace == XmlNamespace::from_uri(W16CID_NS) && e.local_name.as_ref() == "commentId"
        })
        .collect();
    assert_eq!(cid_entries.len(), 2);

    let cex_part = store
        .package()
        .part(&PartId::new("word/commentsExtensible.xml").unwrap())
        .expect("commentsExtensible.xml synced");
    let cex_entries: Vec<_> = cex_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.namespace == XmlNamespace::from_uri(W16CEX_NS)
                && e.local_name.as_ref() == "commentExtensible"
        })
        .collect();
    assert_eq!(cex_entries.len(), 2);

    let people_part = store
        .package()
        .part(&PartId::new("word/people.xml").unwrap())
        .expect("people.xml synced");
    let authors: BTreeSet<String> = people_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.namespace == XmlNamespace::W15 && e.local_name.as_ref() == "person")
        .filter_map(|e| e.attr(&XmlNamespace::W15, "author").map(str::to_owned))
        .collect();
    assert!(authors.contains("Alice"));
    assert!(authors.contains("Bob"));
    assert!(authors.contains("Carol"));
    assert!(authors.contains("Dan"));

    let listed = list_comments(store.package());
    assert!(listed[0].durable_id.is_some());
    assert!(
        listed[0]
            .task
            .as_ref()
            .is_some_and(|t| t.is_task && !t.done)
    );
    assert_eq!(listed[0].reactions.len(), 1);

    // Removing the reaction leaves Dan unreferenced; deleting comments prunes all sidecars.
    store
        .transact([TreeDocOp::RemoveCommentReaction {
            para_id: "000000A1".to_owned(),
            reaction_type: "like".to_owned(),
            author: "Dan".to_owned(),
        }])
        .unwrap();
    assert!(list_comments(store.package())[0].reactions.is_empty());

    store
        .transact([TreeDocOp::DeleteCommentThread {
            comment_ids: BTreeSet::from(["1".to_owned(), "2".to_owned()]),
        }])
        .unwrap();
    validate_package_invariants(store.package()).expect("delete cleanup valid");
    let people_after = store
        .package()
        .part(&PartId::new("word/people.xml").unwrap());
    assert!(
        people_after.is_none()
            || people_after
                .unwrap()
                .root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .count()
                == 0
    );
}

#[test]
fn modern_comments_round_trip_word_xml_mentions_tasks_and_reactions() {
    use crate::namespaces::{
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W14_NS, W15_NS, W16CEX_NS, W16CID_NS, W16SE_NS, WML_NS,
    };
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_PEOPLE,
        CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED,
        REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_PEOPLE, REL_TYPE_STYLES,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
            </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Doc text</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:w16se="{W16SE_NS}">
                <w:comment w:id="1" w:author="Alice" w:initials="A" w:date="2026-12-01T08:00:00Z">
                    <w:p w14:paraId="00000011">
                        <w:r><w:t xml:space="preserve">Ping </w:t></w:r>
                        <w16se:mention w16se:userId="bob@example.com" w16se:handle="mailto:bob@example.com"><w:r><w:t>@Bob</w:t></w:r></w16se:mention>
                    </w:p>
                </w:comment>
            </w:comments>"#
    );
    let comments_ext = format!(
        r#"<w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="00000011" w15:done="0"/></w15:commentsEx>"#
    );
    let comments_ids = format!(
        r#"<w16cid:commentsIds xmlns:w16cid="{W16CID_NS}"><w16cid:commentId w16cid:paraId="00000011" w16cid:durableId="77665544"/></w16cid:commentsIds>"#
    );
    let comments_cex = format!(
        r#"<w16cex:commentsExtensible xmlns:w16cex="{W16CEX_NS}">
                <w16cex:commentExtensible w16cex:durableId="77665544" w16cex:dateUtc="2026-12-01T08:00:00Z" w16cex:task="1" w16cex:taskDone="1" w16cex:assignee="Bob" w16cex:assigneeUserId="bob@example.com">
                    <w16cex:reaction w16cex:type="heart" w16cex:author="Carol" w16cex:userId="carol@example.com" w16cex:providerId="None" w16cex:dateUtc="2026-12-01T08:05:00Z"/>
                </w16cex:commentExtensible>
            </w16cex:commentsExtensible>"#
    );
    let people = format!(
        r#"<w15:people xmlns:w15="{W15_NS}"><w15:person w15:author="Alice"><w15:presenceInfo w15:providerId="None" w15:userId="Alice"/></w15:person></w15:people>"#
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
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        (
            "word/commentsExtended.xml".to_owned(),
            comments_ext.as_bytes(),
        ),
        ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
        (
            "word/commentsExtensible.xml".to_owned(),
            comments_cex.as_bytes(),
        ),
        ("word/people.xml".to_owned(), people.as_bytes()),
    ])
    .unwrap();

    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let summary = list_comments(&pkg).pop().expect("comment 1");
    assert_eq!(summary.durable_id.as_deref(), Some("77665544"));
    assert_eq!(summary.text, "Ping @Bob");
    assert_eq!(summary.mentions.len(), 1);
    assert_eq!(summary.mentions[0].display, "@Bob");
    assert_eq!(
        summary.mentions[0].handle.as_deref(),
        Some("mailto:bob@example.com")
    );
    assert_eq!(summary.mentions[0].utf16_start, 5);
    assert_eq!(summary.mentions[0].utf16_end, 9);
    assert_eq!(
        summary
            .task
            .as_ref()
            .map(|t| (t.is_task, t.done, t.assignee.as_deref())),
        Some((true, true, Some("Bob")))
    );
    assert_eq!(summary.reactions.len(), 1);
    assert_eq!(summary.reactions[0].reaction_type, "heart");
    assert_eq!(summary.reactions[0].author, "Carol");

    // Ensure package write + re-parse preserves @mention, task, and reaction cleanly.
    let round_tripped = pkg.to_bytes().unwrap();
    let (pkg2, _) = OoxmlPackage::from_bytes(&round_tripped, &ResourceLimits::DEFAULT).unwrap();
    let summary2 = list_comments(&pkg2).pop().expect("comment 1 round-trip");
    assert_eq!(summary2.mentions, summary.mentions);
    assert_eq!(summary2.task, summary.task);
    assert_eq!(summary2.reactions, summary.reactions);
}

#[test]
fn sync_comments_ids_avoids_orphaned_extensible_durable_id_collision() {
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W16CEX_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
        CONTENT_TYPE_STYLES, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_STYLES,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
            </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let orphan_cex = format!(
        r#"<w16cex:commentsExtensible xmlns:w16cex="{W16CEX_NS}">
                <w16cex:commentExtensible w16cex:durableId="00000001" w16cex:task="1" w16cex:assignee="Orphan"/>
            </w16cex:commentsExtensible>"#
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
        (
            "word/commentsExtensible.xml".to_owned(),
            orphan_cex.as_bytes(),
        ),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut store = TreeDocumentStore::new(pkg);
    let p0 = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([TreeDocOp::CreateComment {
            comment_id: "1".to_owned(),
            para_id: "000000AA".to_owned(),
            author: "Alice".to_owned(),
            initials: "A".to_owned(),
            date: "2026-12-01T10:00:00Z".to_owned(),
            text: "Fresh comment".to_owned(),
            anchor_paragraph_id: p0,
            start: 0,
            end: 5,
        }])
        .unwrap();
    validate_package_invariants(store.package()).expect("orphan collision avoided");
    let comments = list_comments(store.package());
    assert_eq!(comments.len(), 1);
    assert_ne!(
        comments[0].durable_id.as_deref(),
        Some("00000001"),
        "new comment must not collide with orphaned durableId in commentsExtensible.xml"
    );
    assert!(comments[0].task.is_none());
}

#[test]
fn adjacent_mailto_hyperlinks_preserve_individual_mention_displays() {
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, W14_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
        REL_TYPE_COMMENTS, REL_TYPE_HYPERLINK, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
            </Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Hi</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:r="{RELS_NS}">
                <w:comment w:id="1" w:author="Alice">
                    <w:p w14:paraId="00000010">
                        <w:hyperlink r:id="rIdM1"><w:r><w:t>@Alice</w:t></w:r></w:hyperlink>
                        <w:hyperlink r:id="rIdM1"><w:r><w:t>@Bob</w:t></w:r></w:hyperlink>
                    </w:p>
                </w:comment>
            </w:comments>"#
    );
    let comments_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdM1" Type="{REL_TYPE_HYPERLINK}" Target="mailto:team@example.com" TargetMode="External"/></Relationships>"#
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
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        (
            "word/_rels/comments.xml.rels".to_owned(),
            comments_rels.as_bytes(),
        ),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let listed = list_comments(&pkg);
    assert_eq!(listed[0].mentions.len(), 2);
    assert_eq!(listed[0].mentions[0].display, "@Alice");
    assert_eq!(listed[0].mentions[1].display, "@Bob");
}
