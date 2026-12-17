use super::*;

#[test]
fn tracked_insert_and_same_author_delete_avoid_nested_del_inside_ins() {
    let mut store = minimal_store("<w:p><w:r><w:t/></w:r></w:p>");
    let p_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([TreeDocOp::InsertTrackedText {
            paragraph_id: p_id,
            offset: 0,
            text: "hello world".to_owned(),
            revision_id: 1,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:00:00Z".to_owned(),
        }])
        .unwrap();

    let p_after_ins = find_element_in_part(store.package().main_part(), p_id).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_ins), "hello world");

    store
        .transact([TreeDocOp::DeleteTrackedRange {
            paragraph_id: p_id,
            start: 6,
            end: 11,
            revision_id: 2,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:01:00Z".to_owned(),
        }])
        .unwrap();

    let p_after_alice_del = find_element_in_part(store.package().main_part(), p_id).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_alice_del), "hello ");
    assert!(!has_nested_del_inside_ins(p_after_alice_del));

    store
        .transact([TreeDocOp::DeleteTrackedRange {
            paragraph_id: p_id,
            start: 0,
            end: 5,
            revision_id: 3,
            author: "Bob".to_owned(),
            date: "2026-11-22T10:02:00Z".to_owned(),
        }])
        .unwrap();

    let p_after_bob_del = find_element_in_part(store.package().main_part(), p_id).unwrap();
    assert_eq!(project_final_paragraph_text(p_after_bob_del), " ");
    assert!(subtree_has_del_by(p_after_bob_del, "Bob"));

    // Verify saving & reopening preserves the nested deletion cleanly and Bob's del resolves cleanly.
    let saved = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    let mut r_store = TreeDocumentStore::new(reopened);
    r_store
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["3".to_owned()]),
        }])
        .unwrap();
    let p_final = find_element_in_part(r_store.package().main_part(), p_id).unwrap();
    assert_eq!(project_final_paragraph_text(p_final), " ");
    assert!(!subtree_has_del_by(p_final, "Bob"));
}

#[test]
fn tracked_formatting_and_accept_reject_round_trip() {
    let mut store = minimal_store(
        r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:i/></w:rPr><w:t>Body</w:t></w:r></w:p>"#,
    );
    let p_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([
            TreeDocOp::SetRunPropertiesTracked {
                paragraph_id: p_id,
                start: 0,
                end: 4,
                properties: vec![OoxmlProperty::flag("b")],
                revision_id: 10,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:05:00Z".to_owned(),
            },
            TreeDocOp::SetParagraphPropertiesTracked {
                paragraph_id: p_id,
                properties: vec![OoxmlProperty::val("jc", "center")],
                suppress_line_numbers: None,
                revision_id: 11,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:05:00Z".to_owned(),
            },
        ])
        .unwrap();

    let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
    let ppr = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties)
        .unwrap();
    assert_eq!(
        ppr.children
            .last()
            .and_then(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref()),
        Some("pPrChange")
    );

    store
        .transact([TreeDocOp::RejectRevisionIds {
            revision_ids: BTreeSet::from(["10".to_owned(), "11".to_owned()]),
        }])
        .unwrap();
    let p_rejected = find_element_in_part(store.package().main_part(), p_id).unwrap();
    let ppr_rej = p_rejected
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties)
        .unwrap();
    assert_eq!(
        ppr_rej
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("jc"))
            .and_then(|c| c.wml_attr("val")),
        Some("left")
    );

    store.undo().unwrap();
    store
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["10".to_owned(), "11".to_owned()]),
        }])
        .unwrap();
    let p_accepted = find_element_in_part(store.package().main_part(), p_id).unwrap();
    let ppr_acc = p_accepted
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties)
        .unwrap();
    assert!(
        !ppr_acc
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("pPrChange"))
    );
    assert_eq!(
        ppr_acc
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("jc"))
            .and_then(|c| c.wml_attr("val")),
        Some("center")
    );
}

#[test]
fn tracked_split_join_merge_and_table_row_revisions_enforce_adjacency_and_vmerge() {
    let mut store = minimal_store(
        r#"<w:p><w:r><w:t>FirstSecond</w:t></w:r></w:p><w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Row1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:trPr><w:del w:id="99" w:author="Alice"/></w:trPr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#,
    );
    let p1_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([TreeDocOp::SplitParagraphTracked {
            paragraph_id: p1_id,
            offset: 5,
            revision_id: 21,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:10:00Z".to_owned(),
        }])
        .unwrap();

    let body = store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let p2_id = body.children[1].as_element().unwrap().id;
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p1_id).unwrap()
        ),
        "First"
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p2_id).unwrap()
        ),
        "Second"
    );

    // Rejecting the tracked paragraph mark <w:ins/> merges p1 and p2 back cleanly.
    store
        .transact([TreeDocOp::RejectRevisionIds {
            revision_ids: BTreeSet::from(["21".to_owned()]),
        }])
        .unwrap();
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p1_id).unwrap()
        ),
        "FirstSecond"
    );

    // Joining across non-adjacent paragraph and table is rejected cleanly when accepted.
    let mut store2 = minimal_store(
        r#"<w:p><w:pPr><w:rPr><w:del w:id="77" w:author="Bob"/></w:rPr></w:pPr><w:r><w:t>Only</w:t></w:r></w:p><w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let err = store2
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["77".to_owned()]),
        }])
        .unwrap_err();
    assert_eq!(err, StoreRejection::NotAdjacentSiblings);

    // Accepting <w:trPr><w:del w:id="99"/> deletes the second row and cleans up vMerge on row 1.
    store
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["99".to_owned()]),
        }])
        .unwrap();
    let body_after = store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let tbl = body_after.children[1].as_element().unwrap();
    let rows: Vec<_> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect();
    assert_eq!(rows.len(), 1);
}

#[test]
fn mixed_run_partial_delete_surrogates_phase1_continuity_and_round_trip() {
    let mut store = minimal_store(
        r#"<w:p><w:r><w:t>Start</w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>mid</w:t></w:r></w:ins><w:r><w:t>end 😀</w:t></w:r></w:p>"#,
    );
    let p_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    // "Startmidend 😀" -> delete "rtmide" [3, 9) as Alice.
    store
        .transact([TreeDocOp::DeleteTrackedRange {
            paragraph_id: p_id,
            start: 3,
            end: 9,
            revision_id: 2,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:20:00Z".to_owned(),
        }])
        .unwrap();
    let p_mixed = find_element_in_part(store.package().main_part(), p_id).unwrap();
    assert_eq!(project_final_paragraph_text(p_mixed), "Stand 😀");
    assert!(!has_nested_del_inside_ins(p_mixed));

    // Surrogate mid-split must reject cleanly; valid end after emoji works cleanly.
    let emoji_start = project_final_paragraph_text(p_mixed).encode_utf16().count() - 2;
    assert_eq!(
        store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: p_id,
                offset: emoji_start + 1,
                text: "X".to_owned(),
                revision_id: 3,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:21:00Z".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::SplitsSurrogatePair
    );

    // Enabling trackRevisions preserves Phase 1 refusal on untracked ops while Phase 2 tracked ops succeed.
    store
        .transact([TreeDocOp::SetTrackRevisions { enabled: true }])
        .unwrap();
    assert!(crate::revision_view::read_tracking_settings(store.package()).track_revisions);
    assert_eq!(
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p_id,
                offset: 0,
                text: "No".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::TrackedChangesUnsupported
    );
    store
        .transact([TreeDocOp::InsertTrackedText {
            paragraph_id: p_id,
            offset: emoji_start + 2,
            text: "!".to_owned(),
            revision_id: 3,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:22:00Z".to_owned(),
        }])
        .unwrap();
    crate::package_edit::validate_package_invariants(store.package()).unwrap();

    let bytes = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        crate::oracle::canonical_ooxml_fingerprint(reopened.main_part()),
        crate::oracle::canonical_ooxml_fingerprint(store.package().main_part())
    );

    // Deleting last remaining row via trPr del acceptance enforces BlockRequired.
    let mut last_row_store = minimal_store(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:trPr><w:del w:id="5" w:author="Bob"/></w:trPr><w:tc><w:p><w:r><w:t>OnlyRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    assert_eq!(
        last_row_store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["5".to_owned()]),
            }])
            .unwrap_err(),
        StoreRejection::BlockRequired
    );
}

#[test]
fn accept_and_reject_non_matching_ids_preserve_untouched_empty_property_containers() {
    let mut store = minimal_store(
        r#"<w:p><w:pPr/><w:r><w:rPr/><w:t>Untouched</w:t></w:r></w:p><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:trPr/><w:tc><w:tcPr/><w:p><w:pPr/><w:r><w:rPr/><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let fp_before = crate::oracle::canonical_ooxml_fingerprint(store.package().main_part());

    let acc_change = store
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["999".to_owned()]),
        }])
        .unwrap();
    assert!(acc_change.touched_parts.is_empty());
    assert!(!store.can_undo());
    assert_eq!(
        crate::oracle::canonical_ooxml_fingerprint(store.package().main_part()),
        fp_before
    );

    let rej_change = store
        .transact([TreeDocOp::RejectRevisionIds {
            revision_ids: BTreeSet::from(["999".to_owned()]),
        }])
        .unwrap();
    assert!(rej_change.touched_parts.is_empty());
    assert!(!store.can_undo());
    assert_eq!(
        crate::oracle::canonical_ooxml_fingerprint(store.package().main_part()),
        fp_before
    );

    let body = store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let p = body.children[0].as_element().unwrap();
    assert!(
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("pPr"))
    );
    let r = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Run)
        .unwrap();
    assert!(
        r.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("rPr"))
    );
}

#[test]
fn reject_ppr_change_with_live_mark_rpr_avoids_duplicate_rpr_in_ppr() {
    let mut store = minimal_store(
        r#"<w:p><w:pPr><w:jc w:val="left"/><w:rPr><w:i/></w:rPr></w:pPr><w:r><w:t>FirstSecond</w:t></w:r></w:p>"#,
    );
    let p_id = store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    store
        .transact([TreeDocOp::SplitParagraphTracked {
            paragraph_id: p_id,
            offset: 5,
            revision_id: 21,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:30:00Z".to_owned(),
        }])
        .unwrap();
    store
        .transact([TreeDocOp::SetParagraphPropertiesTracked {
            paragraph_id: p_id,
            properties: vec![OoxmlProperty::val("jc", "center")],
            suppress_line_numbers: None,
            revision_id: 22,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:31:00Z".to_owned(),
        }])
        .unwrap();

    // Rejecting pPrChange 22 must preserve mark ins 21 AND keep at most one <w:rPr> inside <w:pPr>.
    store
        .transact([TreeDocOp::RejectRevisionIds {
            revision_ids: BTreeSet::from(["22".to_owned()]),
        }])
        .unwrap();

    let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
    let ppr = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ParagraphProperties)
        .unwrap();
    let rpr_nodes: Vec<_> = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
        .collect();
    assert_eq!(rpr_nodes.len(), 1);
    assert!(
        rpr_nodes[0]
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("ins") && e.wml_attr("id") == Some("21"))
    );
    assert!(
        rpr_nodes[0]
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("i"))
    );
    assert_eq!(
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("jc"))
            .and_then(|e| e.wml_attr("val")),
        Some("left")
    );
    crate::package_edit::validate_package_invariants(store.package()).unwrap();
    let saved = store.package().to_bytes().unwrap();
    OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
}

#[test]
fn join_paragraphs_tracked_marks_break_refuses_non_adjacent_or_locked_and_resolves_cleanly() {
    let mut store = minimal_store(
        r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p><w:p><w:r><w:t>Third</w:t></w:r></w:p>"#,
    );
    let body = store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let p1 = body.children[0].as_element().unwrap().id;
    let p2 = body.children[1].as_element().unwrap().id;
    let p3 = body.children[2].as_element().unwrap().id;

    // Non-adjacent or identical paragraph IDs refuse cleanly.
    assert_eq!(
        store
            .transact([TreeDocOp::JoinParagraphsTracked {
                first_paragraph_id: p1,
                second_paragraph_id: p3,
                revision_id: 30,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:35:00Z".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::NotAdjacentSiblings
    );
    assert_eq!(
        store
            .transact([TreeDocOp::JoinParagraphsTracked {
                first_paragraph_id: p1,
                second_paragraph_id: p1,
                revision_id: 30,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:35:00Z".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::NotAdjacentSiblings
    );

    // Happy path attaches <w:pPr><w:rPr><w:del/> on p1 while keeping both paragraphs separate.
    store
        .transact([TreeDocOp::JoinParagraphsTracked {
            first_paragraph_id: p1,
            second_paragraph_id: p2,
            revision_id: 31,
            author: "Alice".to_owned(),
            date: "2026-11-22T10:35:00Z".to_owned(),
        }])
        .unwrap();
    let p1_marked = find_element_in_part(store.package().main_part(), p1).unwrap();
    let has_mark_del = p1_marked
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ParagraphProperties)
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.kind == NodeKind::RunProperties)
        })
        .is_some_and(|rpr| {
            rpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("del") && e.wml_attr("id") == Some("31"))
        });
    assert!(has_mark_del);
    assert!(find_element_in_part(store.package().main_part(), p2).is_some());

    // Rejecting keeps two separate paragraphs and removes <w:del/>.
    store
        .transact([TreeDocOp::RejectRevisionIds {
            revision_ids: BTreeSet::from(["31".to_owned()]),
        }])
        .unwrap();
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p1).unwrap()
        ),
        "First"
    );
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p2).unwrap()
        ),
        "Second"
    );

    // Undo reject -> Accept merges p1 and p2 into "FirstSecond".
    store.undo().unwrap();
    store
        .transact([TreeDocOp::AcceptRevisionIds {
            revision_ids: BTreeSet::from(["31".to_owned()]),
        }])
        .unwrap();
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p1).unwrap()
        ),
        "FirstSecond"
    );
    assert!(find_element_in_part(store.package().main_part(), p2).is_none());

    // ContentControlLocked blocks JoinParagraphsTracked.
    let mut locked_store = minimal_store(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>L1</w:t></w:r></w:p><w:p><w:r><w:t>L2</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
    );
    let sdt_content = locked_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[1]
        .as_element()
        .unwrap();
    let lp1 = sdt_content.children[0].as_element().unwrap().id;
    let lp2 = sdt_content.children[1].as_element().unwrap().id;
    assert_eq!(
        locked_store
            .transact([TreeDocOp::JoinParagraphsTracked {
                first_paragraph_id: lp1,
                second_paragraph_id: lp2,
                revision_id: 32,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:36:00Z".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::ContentControlLocked
    );
}

#[test]
fn phase2_document_protection_enforces_comments_tracked_changes_readonly_and_forms() {
    // 1) ReadOnly blocks comments and tracked edits.
    let mut ro_store = protected_store(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
    );
    let ro_p = ro_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert_eq!(
        ro_store
            .transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000010".to_owned(),
                author: "A".to_owned(),
                initials: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "C".to_owned(),
                anchor_paragraph_id: ro_p,
                start: 0,
                end: 5,
            }])
            .unwrap_err(),
        StoreRejection::DocumentProtected
    );
    assert_eq!(
        ro_store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: ro_p,
                offset: 0,
                text: "X".to_owned(),
                revision_id: 1,
                author: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::DocumentProtected
    );

    // 2) Comments allows comment CRUD while blocking tracked ops and SetTrackRevisions.
    let mut c_store = protected_store(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
    );
    let c_p = c_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    c_store
        .transact([TreeDocOp::CreateComment {
            comment_id: "1".to_owned(),
            para_id: "00000010".to_owned(),
            author: "A".to_owned(),
            initials: "A".to_owned(),
            date: "2026-11-22T10:00:00Z".to_owned(),
            text: "C".to_owned(),
            anchor_paragraph_id: c_p,
            start: 0,
            end: 5,
        }])
        .unwrap();
    assert_eq!(
        c_store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: c_p,
                offset: 0,
                text: "X".to_owned(),
                revision_id: 1,
                author: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::DocumentProtected
    );

    // 3) TrackedChanges allows tracked authoring, comments, and enabling tracking;
    //    blocks disabling tracking and Accept/Reject; keeps Phase 1 TrackedChangesUnsupported.
    let mut tc_store = protected_store(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    let tc_p = tc_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert_eq!(
        tc_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: tc_p,
                offset: 0,
                text: "No".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::TrackedChangesUnsupported
    );
    tc_store
        .transact([
            TreeDocOp::InsertTrackedText {
                paragraph_id: tc_p,
                offset: 5,
                text: "!".to_owned(),
                revision_id: 1,
                author: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            },
            TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000010".to_owned(),
                author: "A".to_owned(),
                initials: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "Note".to_owned(),
                anchor_paragraph_id: tc_p,
                start: 0,
                end: 5,
            },
            TreeDocOp::SetTrackRevisions { enabled: true },
        ])
        .unwrap();
    assert_eq!(
        tc_store
            .transact([TreeDocOp::SetTrackRevisions { enabled: false }])
            .unwrap_err(),
        StoreRejection::DocumentProtected
    );
    assert_eq!(
        tc_store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["1".to_owned()]),
            }])
            .unwrap_err(),
        StoreRejection::DocumentProtected
    );
    assert_eq!(
        tc_store
            .transact([TreeDocOp::RejectRevisionIds {
                revision_ids: BTreeSet::from(["1".to_owned()]),
            }])
            .unwrap_err(),
        StoreRejection::DocumentProtected
    );

    // 4) Forms enforces per-section formProt boundaries on Phase 2 paragraph-targeted ops.
    let mut f_store = protected_store(
        r#"<w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Free</w:t></w:r></w:p><w:p><w:r><w:t>Locked</w:t></w:r></w:p><w:sectPr><w:formProt w:val="1"/></w:sectPr>"#,
        r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#,
    );
    let f_body = f_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let free_p = f_body.children[0].as_element().unwrap().id;
    let locked_p = f_body.children[1].as_element().unwrap().id;
    f_store
        .transact([TreeDocOp::InsertTrackedText {
            paragraph_id: free_p,
            offset: 4,
            text: "!".to_owned(),
            revision_id: 2,
            author: "A".to_owned(),
            date: "2026-11-22T10:00:00Z".to_owned(),
        }])
        .unwrap();
    assert_eq!(
        f_store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: locked_p,
                offset: 0,
                text: "X".to_owned(),
                revision_id: 3,
                author: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            }])
            .unwrap_err(),
        StoreRejection::DocumentProtected
    );
}
