use rocx_contracts::{PartId, ResourceLimits};

use super::TreePackageStore;
use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::oracle::canonical_ooxml_fingerprint;
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::{HistoryGroup, NoteKind, StoryScope, TransactionOptions};

fn build_multi_story_package() -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let header =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr</w:t></w:r></w:p></w:hdr>"#);
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Fn</w:t></w:r></w:p></w:footnote></w:footnotes>"#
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
        ("word/header1.xml".to_owned(), header.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
    ])
    .expect("build zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn assert_body_composition_round_trip(
    store: &mut TreePackageStore,
    body_p: rocx_contracts::NodeId,
) {
    let group = HistoryGroup::fresh();
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 4,
                text: "!".to_owned(),
            }],
            TransactionOptions {
                history_group: Some(group),
                ..TransactionOptions::interactive()
            },
        )
        .unwrap();
    let body_baseline = store.snapshot();

    store.begin_composition(StoryScope::Body).unwrap();
    assert!(store.is_composing(&StoryScope::Body));
    for (idx, ch) in ["1", "2", "3"].into_iter().enumerate() {
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 5 + idx,
                    text: ch.to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
    }
    assert!(store.is_composing(&StoryScope::Body));
    store.end_composition(StoryScope::Body).unwrap();
    assert!(!store.is_composing(&StoryScope::Body));

    let p_after_end = find_element_in_part(store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_end), "Body!123");

    assert!(store.undo().is_some());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(body_baseline.main_part())
    );
    assert!(store.redo().is_some());
    let p_after_redo = find_element_in_part(store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_redo), "Body!123");
}

fn assert_body_cancel_and_empty_cancel(
    store: &mut TreePackageStore,
    body_p: rocx_contracts::NodeId,
) {
    let rev_idle = store.revision();
    store.begin_composition(StoryScope::Body).unwrap();
    assert!(store.is_composing(&StoryScope::Body));
    store.cancel_composition(StoryScope::Body).unwrap();
    assert!(!store.is_composing(&StoryScope::Body));
    assert_eq!(store.revision(), rev_idle);

    let rev_before_cancel = store.revision();
    let pre_cancel_snap = store.snapshot();
    store.begin_composition(StoryScope::Body).unwrap();
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 8,
                text: "TMP".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store.cancel_composition(StoryScope::Body).unwrap();
    assert!(!store.is_composing(&StoryScope::Body));
    assert!(store.revision() > rev_before_cancel);
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(pre_cancel_snap.main_part())
    );
    assert_eq!(
        canonical_ooxml_fingerprint(store.snapshot().main_part()),
        canonical_ooxml_fingerprint(pre_cancel_snap.main_part())
    );
    assert_eq!(
        canonical_ooxml_fingerprint(store.body().package().main_part()),
        canonical_ooxml_fingerprint(pre_cancel_snap.main_part())
    );
}

fn assert_header_and_footnote_composition(
    store: &mut TreePackageStore,
    hdr_scope: &StoryScope,
    hdr_p: rocx_contracts::NodeId,
    fn_scope: &StoryScope,
    fn_p: rocx_contracts::NodeId,
) {
    let hdr_part_id = PartId::new("word/header1.xml").unwrap();
    let fn_part_id = PartId::new("word/footnotes.xml").unwrap();

    let hdr_base = store.snapshot();
    store.begin_composition(hdr_scope.clone()).unwrap();
    assert!(store.is_composing(hdr_scope));
    store
        .transact_story(
            hdr_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 3,
                text: "A".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .transact_story(
            hdr_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 4,
                text: "B".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store.end_composition(hdr_scope.clone()).unwrap();
    assert!(!store.is_composing(hdr_scope));
    let hdr_elem =
        find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap();
    assert_eq!(project_final_paragraph_text(hdr_elem), "HdrAB");

    assert!(store.undo().is_some());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().part(&hdr_part_id).unwrap()),
        canonical_ooxml_fingerprint(hdr_base.part(&hdr_part_id).unwrap())
    );
    assert!(store.redo().is_some());

    let fn_base = store.snapshot();
    let rev_before_fn_cancel = store.revision();
    store.begin_composition(fn_scope.clone()).unwrap();
    assert!(store.is_composing(fn_scope));
    store
        .transact_story(
            fn_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: fn_p,
                offset: 2,
                text: "Draft".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store.cancel_composition(fn_scope.clone()).unwrap();
    assert!(!store.is_composing(fn_scope));
    assert!(store.revision() > rev_before_fn_cancel);
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().part(&fn_part_id).unwrap()),
        canonical_ooxml_fingerprint(fn_base.part(&fn_part_id).unwrap())
    );
    assert_eq!(
        canonical_ooxml_fingerprint(
            store
                .open_story(fn_scope)
                .unwrap()
                .package()
                .part(&fn_part_id)
                .unwrap()
        ),
        canonical_ooxml_fingerprint(fn_base.part(&fn_part_id).unwrap())
    );
}

fn assert_cross_story_and_undo_while_composing(
    store: &mut TreePackageStore,
    body_p: rocx_contracts::NodeId,
    hdr_scope: &StoryScope,
    hdr_p: rocx_contracts::NodeId,
) {
    let base_body = store.snapshot();
    store.begin_composition(StoryScope::Body).unwrap();
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 8,
                text: "Keep".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    // Switching composition to HeaderFooter ends Body composition cleanly before HeaderFooter starts.
    store.begin_composition(hdr_scope.clone()).unwrap();
    assert!(!store.is_composing(&StoryScope::Body));
    assert!(store.is_composing(hdr_scope));
    store
        .transact_story(
            hdr_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 5,
                text: "Tmp".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store.cancel_composition(hdr_scope.clone()).unwrap();
    // Body's committed composition survived HeaderFooter's cancel, and undo reverts Body's "Keep" cleanly.
    let p_mid = find_element_in_part(store.package().main_part(), body_p).unwrap();
    assert_eq!(project_final_paragraph_text(p_mid), "Body!123Keep");

    // Undo while Body has an active composition flushes and reverts that active composition.
    store.begin_composition(StoryScope::Body).unwrap();
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 12,
                text: "Live".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(store.undo().is_some());
    assert!(!store.is_composing(&StoryScope::Body));
    let p_after_live_undo = find_element_in_part(store.package().main_part(), body_p).unwrap();
    assert_eq!(
        project_final_paragraph_text(p_after_live_undo),
        "Body!123Keep"
    );
    assert!(store.undo().is_some());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(base_body.main_part())
    );
}

#[test]
fn package_store_ime_composition_coalesces_on_end_and_rolls_back_on_cancel() {
    let mut store = TreePackageStore::new(build_multi_story_package());
    let body_p = store.body().index().paragraphs()[0];
    let hdr_scope = StoryScope::HeaderFooter {
        rel_id: "rId3".to_owned(),
    };
    let fn_scope = StoryScope::NotesPart {
        note_kind: NoteKind::Footnote,
    };
    let hdr_p = store
        .story_store(hdr_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    let fn_p = store
        .story_store(fn_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[1];

    assert_eq!(
        store.begin_composition(StoryScope::HeaderFooter {
            rel_id: "rId999".to_owned(),
        }),
        Err(StoreRejection::NodeNotFound)
    );
    assert!(!store.is_composing(&StoryScope::Body));

    assert_body_composition_round_trip(&mut store, body_p);
    assert_body_cancel_and_empty_cancel(&mut store, body_p);
    assert_header_and_footnote_composition(&mut store, &hdr_scope, hdr_p, &fn_scope, fn_p);
    assert_cross_story_and_undo_while_composing(&mut store, body_p, &hdr_scope, hdr_p);
}

#[test]
fn with_atomic_package_undo_merges_drawing_and_text_into_single_undo_and_rolls_back_on_error() {
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    use crate::store::history::SelectionMark;

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let p0 = store.body().index().paragraphs()[0];
    let baseline_pkg = store.snapshot();
    let baseline_fp = canonical_ooxml_fingerprint(baseline_pkg.main_part());
    let sel_before = Some(SelectionMark {
        paragraph_id: p0,
        start: 0,
        end: 0,
    });
    let sel_after = Some(SelectionMark {
        paragraph_id: p0,
        start: 12,
        end: 12,
    });

    store
        .with_atomic_package_undo(StoryScope::Body, sel_before, |s| {
            s.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Hello ".to_owned(),
                }],
                TransactionOptions::with_history(false),
            )?;
            s.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertDrawing {
                    paragraph_id: p0,
                    offset: 6,
                    width_emu: 914_400,
                    height_emu: 914_400,
                    content_type: "image/png".to_owned(),
                    bytes: PNG_1X1.to_vec(),
                    name: "Dot".to_owned(),
                    alt_text: None,
                    anchor: None,
                }],
                TransactionOptions::with_history(false),
            )?;
            s.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 7,
                    text: "World".to_owned(),
                }],
                TransactionOptions::with_history(false),
            )?;
            Ok::<_, StoreRejection>(((), sel_after))
        })
        .expect("atomic multi-step paste succeeds");

    assert_eq!(store.body().index().drawings().len(), 1);
    let p_after = find_element_in_part(store.package().main_part(), p0).unwrap();
    assert_eq!(project_final_paragraph_text(p_after), "Hello \u{FFFC}World");

    // Single undo reverts drawing, media part, and both text runs together.
    let undone = store.undo().expect("one undo entry");
    assert_eq!(undone.selection, sel_before);
    assert!(!store.can_undo());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        baseline_fp
    );
    assert_eq!(store.body().index().drawings().len(), 0);
    assert!(
        !store
            .package()
            .raw_parts()
            .keys()
            .any(|k| k.as_str().starts_with("word/media/"))
    );

    // Single redo restores everything cleanly.
    let redone = store.redo().expect("one redo entry");
    assert_eq!(redone.selection, sel_after);
    assert_eq!(store.body().index().drawings().len(), 1);
    let p_redone = find_element_in_part(store.package().main_part(), p0).unwrap();
    assert_eq!(
        project_final_paragraph_text(p_redone),
        "Hello \u{FFFC}World"
    );

    // Error inside with_atomic_package_undo rolls back revision, package, and undo stack atomically.
    let rev_before_err = store.revision();
    let fp_before_err = canonical_ooxml_fingerprint(store.package().main_part());
    let err = store
        .with_atomic_package_undo(StoryScope::Body, sel_after, |s| {
            s.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertDrawing {
                    paragraph_id: p0,
                    offset: 0,
                    width_emu: 914_400,
                    height_emu: 914_400,
                    content_type: "image/png".to_owned(),
                    bytes: PNG_1X1.to_vec(),
                    name: "Second".to_owned(),
                    alt_text: None,
                    anchor: None,
                }],
                TransactionOptions::with_history(false),
            )?;
            s.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "FailLater".to_owned(),
                }],
                TransactionOptions::with_history(false),
            )?;
            Err::<((), Option<SelectionMark>), StoreRejection>(StoreRejection::InvalidArgs(
                "simulated failure".to_owned(),
            ))
        })
        .unwrap_err();
    assert_eq!(
        err,
        StoreRejection::InvalidArgs("simulated failure".to_owned())
    );
    assert_eq!(store.revision(), rev_before_err);
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        fp_before_err
    );
    assert_eq!(store.body().index().drawings().len(), 1);
}

#[test]
fn package_store_phase2_multi_story_undo_redo_and_reindexing() {
    use std::collections::BTreeSet;

    use crate::revision_view::list_comments;

    let pkg = build_multi_story_package();
    let mut store = TreePackageStore::new(pkg);
    let body_p = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    let hf_scope = StoryScope::HeaderFooter {
        rel_id: "rId3".to_owned(),
    };
    let fn_scope = StoryScope::NotesPart {
        note_kind: NoteKind::Footnote,
    };
    store.ensure_story_open(&hf_scope).unwrap();
    store.ensure_story_open(&fn_scope).unwrap();

    let hdr_part_id = PartId::new("word/header1.xml").unwrap();
    let fn_part_id = PartId::new("word/footnotes.xml").unwrap();
    let hdr_p = store.package().part(&hdr_part_id).unwrap().root.children[0]
        .as_element()
        .unwrap()
        .id;
    let fn_p = store.package().part(&fn_part_id).unwrap().root.children[1]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTrackedText {
                paragraph_id: body_p,
                offset: 4,
                text: "B".to_owned(),
                revision_id: 1,
                author: "Alice".to_owned(),
                date: "2026-11-22T12:00:00Z".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .transact_story(
            hf_scope.clone(),
            [TreeDocOp::InsertTrackedText {
                paragraph_id: hdr_p,
                offset: 3,
                text: "H".to_owned(),
                revision_id: 1,
                author: "Alice".to_owned(),
                date: "2026-11-22T12:00:00Z".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .transact_story(
            fn_scope.clone(),
            [
                TreeDocOp::InsertTrackedText {
                    paragraph_id: fn_p,
                    offset: 2,
                    text: "F".to_owned(),
                    revision_id: 1,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T12:00:00Z".to_owned(),
                },
                TreeDocOp::CreateComment {
                    comment_id: "5".to_owned(),
                    para_id: "00000200".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "B".to_owned(),
                    date: "2026-11-22T12:05:00Z".to_owned(),
                    text: "Footnote review".to_owned(),
                    anchor_paragraph_id: fn_p,
                    start: 0,
                    end: 3,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert_eq!(list_comments(store.package()).len(), 1);

    // Atomic cross-story AcceptRevisionIds reverts cleanly across Body, Header, and Footnotes on undo/redo.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["1".to_owned()]),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), body_p).unwrap()
        ),
        "BodyB"
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap()
        ),
        "HdrH"
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
        ),
        "FnF"
    );

    // Undo AcceptRevisionIds -> all three story indexes remain valid for subsequent NodeId edits.
    store.undo().unwrap();
    assert!(crate::revision_view::paragraph_has_revision_markup(
        find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap()
    ));
    assert!(crate::revision_view::paragraph_has_revision_markup(
        find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
    ));
    assert!(
        store
            .open_story(&hf_scope)
            .unwrap()
            .index()
            .location(hdr_p)
            .is_some()
    );
    assert!(
        store
            .open_story(&fn_scope)
            .unwrap()
            .index()
            .location(fn_p)
            .is_some()
    );

    store.redo().unwrap();
    assert!(!crate::revision_view::paragraph_has_revision_markup(
        find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap()
    ));
    assert!(!crate::revision_view::paragraph_has_revision_markup(
        find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
    ));

    // Undo CreateComment + Footnote insert cleanly resets comment state across package.
    store.undo().unwrap();
    store.undo().unwrap();
    assert!(list_comments(store.package()).is_empty());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
        ),
        "Fn"
    );

    let bytes = store.snapshot().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    crate::package_edit::validate_package_invariants(&reopened).unwrap();
}

#[test]
fn package_store_delegates_signature_line_sdts_to_attached_provider() {
    use std::sync::Arc;

    use rocx_contracts::{
        CommunitySignatureProvider, EngineError, OoxmlSignatureProvider, OoxmlSignatureSummary,
        OoxmlSigningRequest, SecretCredential,
    };

    use crate::ops::sdt::{ContentControlKind, is_signature_sdt};

    struct AllowSigProvider;
    impl OoxmlSignatureProvider for AllowSigProvider {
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
            Ok(())
        }
    }

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let p0 = store.body().index().paragraphs()[0];
    let insert_sig = TreeDocOp::InsertContentControl {
        anchor_id: p0,
        range: None,
        kind: ContentControlKind::SignatureLine,
        alias: Some("Signer".to_owned()),
        tag: Some("sig1".to_owned()),
        lock: None,
        insert_after: false,
        placeholder: None,
        tab_index: None,
        required: false,
        validation: None,
    };

    // Community default (None or CommunitySignatureProvider) strictly rejects.
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [insert_sig.clone()],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned()
        ))
    );
    store.set_signature_provider(Some(Arc::new(CommunitySignatureProvider)));
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [insert_sig.clone()],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned()
        ))
    );

    // Authorized Pro provider allows inserting, modifying, and removing Signature Line SDTs.
    store.set_signature_provider(Some(Arc::new(AllowSigProvider)));
    let chg = store
        .transact_story(
            StoryScope::Body,
            [insert_sig],
            TransactionOptions::interactive(),
        )
        .expect("pro provider authorizes SignatureLine SDT insert");
    let sdt_id = chg.created_nodes[0];
    let sdt_el = find_element_in_part(store.package().main_part(), sdt_id).unwrap();
    assert!(is_signature_sdt(sdt_el));

    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::RemoveContentControl {
                sdt_id,
                keep_content: false,
            }],
            TransactionOptions::interactive(),
        )
        .expect("pro provider authorizes SignatureLine SDT removal");
}
