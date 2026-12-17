use std::sync::Arc;

use rocx_contracts::{AuthorIdentity, MarkupFilter, MarkupViewMode, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    DocumentProtectionEdit, NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, TreePackageStore, W14_NS, W15_NS, WML_NS,
    ops::find_element_in_part, write_zip_deterministic,
};

use super::CommentService;
use crate::authoring::TrackedAuthoringConfig;
use crate::error::ReviewError;
use crate::limits::{MAX_COMMENT_TEXT_BYTES, MAX_COMMENT_THREAD_DEPTH};

fn cfg(name: &str) -> TrackedAuthoringConfig {
    TrackedAuthoringConfig {
        author: AuthorIdentity::new(name, None).unwrap(),
        date_override: Some("2026-11-22T09:55:00Z".to_owned()),
    }
}

fn build_pkg(body_xml: &str, settings_xml: &str, header_xml: Option<&str>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    if header_xml.is_some() {
        ct.push_str(&format!(
            r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
        ));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
    let mut entries = vec![
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ];
    if let Some(hdr) = header_xml {
        entries.push(("word/header1.xml".to_owned(), hdr.as_bytes()));
    }
    let bytes = write_zip_deterministic(&entries).unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn build_cyclic_comments_pkg() -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/><Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Cyclic</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/><w:commentReference w:id="2"/></w:r></w:p></w:body></w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:comment w:id="1" w:author="Alice"><w:p w14:paraId="0000000A"><w:r><w:t>First</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob"><w:p w14:paraId="0000000B"><w:r><w:t>Second</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let ext_xml = format!(
        r#"<w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="0000000A" w15:paraIdParent="0000000B" w15:done="0"/><w15:commentEx w15:paraId="0000000B" w15:paraIdParent="0000000A" w15:done="0"/></w15:commentsEx>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
        ("word/commentsExtended.xml".to_owned(), ext_xml.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn has_comment_markers(para: &rocx_store::OoxmlElement) -> bool {
    para.children.iter().any(|c| {
        c.as_element().is_some_and(|e| {
            matches!(
                e.kind,
                NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd
            ) || e.children.iter().any(|rc| {
                rc.as_element()
                    .is_some_and(|re| re.kind == NodeKind::CommentReference)
            })
        })
    })
}

fn verify_comment_lifecycle_and_undo(
    body_id: &PartId,
    hdr_id: &PartId,
    alice: &TrackedAuthoringConfig,
    bob: &TrackedAuthoringConfig,
) {
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header text</w:t></w:r></w:p></w:hdr>"#
    );
    let mut store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>",
        "",
        Some(&hdr_xml),
    ));
    let body_p = store.body().index().paragraphs()[0];
    let hdr_p = store.package().part(hdr_id).unwrap().root.children[0]
        .as_element()
        .unwrap()
        .id;

    let root_id =
        CommentService::create_comment(&mut store, body_id, body_p, 0, 5, "Root note", alice)
            .unwrap();
    let hdr_comment_id =
        CommentService::create_comment(&mut store, hdr_id, hdr_p, 0, 6, "Hdr note", bob).unwrap();
    let reply_id = CommentService::reply_to_comment(&mut store, &root_id, "Reply 1", bob).unwrap();

    let threads_before = CommentService::list_threads(store.package(), None).unwrap();
    assert_eq!(threads_before.len(), 2);
    assert_eq!(threads_before[0].root.id, root_id);
    assert_eq!(threads_before[0].replies.len(), 1);
    assert_eq!(threads_before[0].replies[0].id, reply_id);
    assert_eq!(threads_before[0].anchored_part.as_ref(), Some(body_id));
    assert_eq!(threads_before[1].anchored_part.as_ref(), Some(hdr_id));
    let orig_para_id = threads_before[0].root.para_id.clone();
    assert!(orig_para_id.is_some());

    // Edit preserves w14:paraId so reply stays linked.
    CommentService::edit_comment(&mut store, &root_id, "Edited root").unwrap();
    let threads_edited = CommentService::list_threads(store.package(), None).unwrap();
    assert_eq!(threads_edited[0].root.text, "Edited root");
    assert_eq!(threads_edited[0].root.para_id, orig_para_id);
    assert_eq!(threads_edited[0].replies.len(), 1);

    // Resolve and reopen thread.
    CommentService::set_thread_done(&mut store, &root_id, true).unwrap();
    assert!(CommentService::list_threads(store.package(), None).unwrap()[0].done);
    CommentService::set_thread_done(&mut store, &root_id, false).unwrap();
    assert!(!CommentService::list_threads(store.package(), None).unwrap()[0].done);

    // Delete root cleans up root + reply + Body story markers while leaving Header intact.
    CommentService::delete_comment_or_thread(&mut store, &root_id).unwrap();
    let after_del = CommentService::list_threads(store.package(), None).unwrap();
    assert_eq!(after_del.len(), 1);
    assert_eq!(after_del[0].root.id, hdr_comment_id);
    assert!(!has_comment_markers(
        find_element_in_part(store.package().main_part(), body_p).unwrap()
    ));

    // Delete header thread cleans up header markers too, and undo restores them.
    CommentService::delete_comment_or_thread(&mut store, &hdr_comment_id).unwrap();
    assert!(
        CommentService::list_threads(store.package(), None)
            .unwrap()
            .is_empty()
    );
    assert!(!has_comment_markers(
        find_element_in_part(store.package().part(hdr_id).unwrap(), hdr_p).unwrap()
    ));
    assert!(store.undo().is_some());
    assert_eq!(
        CommentService::list_threads(store.package(), None)
            .unwrap()
            .len(),
        1
    );
    assert!(has_comment_markers(
        find_element_in_part(store.package().part(hdr_id).unwrap(), hdr_p).unwrap()
    ));
}

fn verify_comment_protection_and_limits(
    body_id: &PartId,
    alice: &TrackedAuthoringConfig,
    bob: &TrackedAuthoringConfig,
) {
    let mut c_store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
        None,
    ));
    let cp = c_store.body().index().paragraphs()[0];
    let cid =
        CommentService::create_comment(&mut c_store, body_id, cp, 0, 5, "Allowed", alice).unwrap();
    let rid = CommentService::reply_to_comment(&mut c_store, &cid, "Rep", bob).unwrap();
    CommentService::edit_comment(&mut c_store, &cid, "Edited").unwrap();
    CommentService::set_thread_done(&mut c_store, &cid, true).unwrap();
    CommentService::delete_comment_or_thread(&mut c_store, &rid).unwrap();

    let mut ro_store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        None,
    ));
    let rop = ro_store.body().index().paragraphs()[0];
    assert_eq!(
        CommentService::create_comment(&mut ro_store, body_id, rop, 0, 5, "Blocked", alice)
            .unwrap_err(),
        ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly)
    );

    let huge = "a".repeat(MAX_COMMENT_TEXT_BYTES + 1);
    assert!(matches!(
        CommentService::create_comment(&mut c_store, body_id, cp, 0, 5, &huge, alice),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
    assert!(matches!(
        CommentService::edit_comment(&mut c_store, &cid, &huge),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
    let mut parent = cid;
    for idx in 0..MAX_COMMENT_THREAD_DEPTH {
        parent =
            CommentService::reply_to_comment(&mut c_store, &parent, &format!("depth-{idx}"), bob)
                .unwrap();
    }
    assert!(matches!(
        CommentService::reply_to_comment(&mut c_store, &parent, "too-deep", bob),
        Err(ReviewError::ResourceLimitExceeded(_))
    ));
}

fn verify_cyclic_comments_safety(bob: &TrackedAuthoringConfig) {
    let cyclic_pkg = build_cyclic_comments_pkg();
    let cyclic_threads = CommentService::list_threads(&cyclic_pkg, None).unwrap();
    assert_eq!(cyclic_threads.len(), 1);
    assert_eq!(cyclic_threads[0].root.id, "1");
    assert_eq!(cyclic_threads[0].replies.len(), 1);
    assert_eq!(cyclic_threads[0].replies[0].id, "2");

    let mut cyclic_store = TreePackageStore::new(cyclic_pkg);
    assert!(matches!(
        CommentService::reply_to_comment(&mut cyclic_store, "1", "Cycle reply", bob),
        Err(ReviewError::CycleDetected(_))
    ));
    assert!(matches!(
        CommentService::set_thread_done(&mut cyclic_store, "1", true),
        Err(ReviewError::CycleDetected(_))
    ));
}

#[test]
fn comment_service_manages_threads_preserves_para_id_on_edit_and_breaks_parent_cycles() {
    let body_id = PartId::new("word/document.xml").unwrap();
    let hdr_id = PartId::new("word/header1.xml").unwrap();
    let alice = cfg("Alice");
    let bob = cfg("Bob");

    verify_comment_lifecycle_and_undo(&body_id, &hdr_id, &alice, &bob);
    verify_comment_protection_and_limits(&body_id, &alice, &bob);
    verify_cyclic_comments_safety(&bob);
}

#[test]
fn comment_service_attaches_layout_page_and_y_anchors() {
    let body_id = PartId::new("word/document.xml").unwrap();
    let alice = cfg("Alice");
    let mut store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Commented line in page layout</w:t></w:r></w:p>",
        "",
        None,
    ));
    let p_id = store.body().index().paragraphs()[0];
    let cid = CommentService::create_comment(
        &mut store,
        &body_id,
        p_id,
        0,
        9,
        "Layout anchor check",
        &alice,
    )
    .unwrap();

    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(reg);
    let layout = layout_document_full(
        store.package(),
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .unwrap();

    let threads = CommentService::list_threads(store.package(), Some(&layout)).unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].root.id, cid);
    assert_eq!(threads[0].anchor_page, Some(0));
    assert!(threads[0].anchor_y_pt.is_some());
    assert_eq!(
        threads[0].author_color,
        layout.pages[0].author_colors["Alice"]
    );
}

#[test]
fn resolve_all_thread_roots_scales_linearly_on_10000_reversed_chain_and_cycle() {
    use rocx_store::CommentSummary;

    const N: usize = 10_000;
    let mut summaries = Vec::with_capacity(N + 4);
    // Reversed order: 10000 -> 9999 -> ... -> 1 -> None.
    for id in (1..=N).rev() {
        summaries.push(CommentSummary {
            id: id.to_string(),
            author: "Alice".to_owned(),
            initials: None,
            date: None,
            text: String::new(),
            para_id: Some(format!("{id:08X}")),
            parent_comment_id: (id > 1).then(|| (id - 1).to_string()),
            done: false,
            anchored_part: None,
            ..CommentSummary::default()
        });
    }
    // Append a 4-node parent cycle at indices N..N+4.
    let cycle_ids = ["C0", "C1", "C2", "C3"];
    for (offset, cid) in cycle_ids.iter().enumerate() {
        let parent = cycle_ids[(offset + 1) % cycle_ids.len()];
        summaries.push(CommentSummary {
            id: (*cid).to_owned(),
            author: "Bob".to_owned(),
            initials: None,
            date: None,
            text: String::new(),
            para_id: Some(format!("F000000{offset}")),
            parent_comment_id: Some(parent.to_owned()),
            done: false,
            anchored_part: None,
            ..CommentSummary::default()
        });
    }

    let index_by_id = super::build_id_index(&summaries);
    let roots = super::resolve_all_thread_roots(&summaries, &index_by_id);
    assert_eq!(roots.len(), N + 4);
    // Index N - 1 holds id "1" (the root of the 10,000-entry chain).
    let chain_root_idx = N - 1;
    assert!(roots[..N].iter().all(|&r| r == chain_root_idx));
    // Cycle component resolves deterministically to its minimum index (N).
    assert!(roots[N..].iter().all(|&r| r == N));
}

#[test]
fn comment_service_manages_rich_comments_mentions_tasks_and_reactions_with_undo() {
    use super::{CommentAnchorSpec, RichCommentDraft};
    use rocx_store::{
        CommentListKind, CommentListMarker, CommentMention, CommentReaction, CommentRichParagraph,
        CommentRichSpan, CommentRunStyle, CommentTaskState, validate_package_invariants,
    };

    let body_id = PartId::new("word/document.xml").unwrap();
    let mut store = TreePackageStore::new(build_pkg(
        "<w:p><w:r><w:t>Hello rich world</w:t></w:r></w:p>",
        "",
        None,
    ));
    let p0 = store.body().index().paragraphs()[0];
    let alice = cfg("Alice");
    let bob = cfg("Bob");

    let draft = RichCommentDraft {
        paragraphs: vec![
            CommentRichParagraph {
                para_id: None,
                list: None,
                spans: vec![
                    CommentRichSpan {
                        text: "Review @Bob ".to_owned(),
                        style: CommentRunStyle {
                            bold: true,
                            ..CommentRunStyle::default()
                        },
                        hyperlink_url: None,
                        hyperlink_anchor: None,
                    },
                    CommentRichSpan {
                        text: "docs".to_owned(),
                        style: CommentRunStyle::default(),
                        hyperlink_url: Some("https://example.com/docs".to_owned()),
                        hyperlink_anchor: None,
                    },
                ],
            },
            CommentRichParagraph {
                para_id: None,
                list: Some(CommentListMarker {
                    kind: CommentListKind::Bullet,
                    ilvl: 0,
                    num_id: None,
                    marker_text: "•".to_owned(),
                }),
                spans: vec![CommentRichSpan {
                    text: "Verify API".to_owned(),
                    style: CommentRunStyle::default(),
                    hyperlink_url: None,
                    hyperlink_anchor: None,
                }],
            },
        ],
        mentions: vec![CommentMention {
            display: "@Bob".to_owned(),
            handle: Some("mailto:bob@example.com".to_owned()),
            user_id: Some("bob@example.com".to_owned()),
            paragraph_index: 0,
            utf16_start: 7,
            utf16_end: 11,
        }],
        task: Some(CommentTaskState {
            is_task: true,
            done: false,
            assignee: Some("Bob".to_owned()),
            assignee_user_id: Some("bob@example.com".to_owned()),
            provider_id: Some("None".to_owned()),
            title: Some("Verify API".to_owned()),
        }),
    };

    let root_id = CommentService::create_rich_comment(
        &mut store,
        &CommentAnchorSpec {
            story: &body_id,
            paragraph_id: p0,
            start: 0,
            end: 10,
        },
        draft,
        &alice,
    )
    .expect("create rich comment");
    let reply_id = CommentService::reply_to_rich_comment(
        &mut store,
        &root_id,
        RichCommentDraft {
            paragraphs: vec![CommentRichParagraph {
                para_id: None,
                list: None,
                spans: vec![CommentRichSpan {
                    text: "Done!".to_owned(),
                    style: CommentRunStyle {
                        italic: true,
                        ..CommentRunStyle::default()
                    },
                    hyperlink_url: None,
                    hyperlink_anchor: None,
                }],
            }],
            mentions: Vec::new(),
            task: None,
        },
        &bob,
    )
    .expect("reply rich comment");

    CommentService::set_comment_task(
        &mut store,
        &root_id,
        Some(CommentTaskState {
            is_task: true,
            done: true,
            assignee: Some("Bob".to_owned()),
            assignee_user_id: Some("bob@example.com".to_owned()),
            provider_id: Some("None".to_owned()),
            title: Some("Verify API".to_owned()),
        }),
    )
    .expect("complete comment task");
    CommentService::add_comment_reaction(
        &mut store,
        &root_id,
        CommentReaction {
            reaction_type: "thumbsup".to_owned(),
            author: "Bob".to_owned(),
            user_id: Some("bob@example.com".to_owned()),
            provider_id: Some("None".to_owned()),
            date_utc: Some("2026-12-01T14:06:00Z".to_owned()),
        },
    )
    .expect("add reaction");

    let mentions = CommentService::list_mentions(store.package());
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].0, root_id);
    assert_eq!(mentions[0].1.display, "@Bob");

    let threads = CommentService::list_threads(store.package(), None).unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].root.rich_paragraphs.len(), 2);
    assert!(
        threads[0]
            .root
            .task
            .as_ref()
            .is_some_and(|t| t.is_task && t.done)
    );
    assert_eq!(threads[0].root.reactions.len(), 1);
    assert_eq!(threads[0].replies.len(), 1);
    assert_eq!(threads[0].replies[0].id, reply_id);

    CommentService::edit_rich_comment(
        &mut store,
        &reply_id,
        vec![CommentRichParagraph {
            para_id: None,
            list: None,
            spans: vec![CommentRichSpan {
                text: "Updated reply".to_owned(),
                style: CommentRunStyle::default(),
                hyperlink_url: None,
                hyperlink_anchor: None,
            }],
        }],
        Vec::new(),
    )
    .expect("edit rich reply");
    CommentService::remove_comment_reaction(&mut store, &root_id, "thumbsup", "Bob")
        .expect("remove reaction");
    validate_package_invariants(store.package()).expect("service package invariants");

    let threads_after = CommentService::list_threads(store.package(), None).unwrap();
    assert!(threads_after[0].root.reactions.is_empty());
    assert_eq!(threads_after[0].replies[0].text, "Updated reply");
    assert!(store.undo().is_some());
    assert_eq!(
        CommentService::list_threads(store.package(), None).unwrap()[0]
            .root
            .reactions
            .len(),
        1
    );
}
