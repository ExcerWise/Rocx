use super::*;

#[test]
fn review_commands_navigate_accept_reject_and_respect_protection_and_filters() {
    let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t xml:space="preserve">Hello </w:t></w:r></w:ins><w:r><w:t>world</w:t></w:r></w:p>
            <w:p><w:moveFromRangeStart w:id="2" w:name="mv1" w:author="Alice"/><w:moveFrom w:id="3" w:author="Alice"><w:r><w:delText>moved</w:delText></w:r></w:moveFrom><w:moveFromRangeEnd w:id="2"/></w:p>
            <w:p><w:moveToRangeStart w:id="4" w:name="mv1" w:author="Bob"/><w:moveTo w:id="5" w:author="Bob"><w:r><w:t>moved</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="4"/></w:p>
            <w:p><w:del w:id="6" w:author="Alice" w:date="2026-11-22T10:05:00Z"><w:r><w:delText>obsolete</w:delText></w:r></w:del></w:p>
        "#;
    let mut session = EditorSession::from_package(
        build_pkg(body, ""),
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let paras = session.store().body().index().paragraphs().to_vec();

    assert_review_toggles_and_modes(&mut session);
    let (g0, g1) = assert_review_list_and_navigation(&mut session, &paras);
    assert_review_filter_refusals(&mut session, g1);
    assert_review_accept_reject_and_undo(&mut session, &paras, g0, g1);
    assert_review_tracked_changes_protection();
}

#[test]
fn comment_commands_crud_navigate_and_honor_comments_protection() {
    let pkg = build_pkg(
        "<w:p><w:r><w:t>Alpha beta</w:t></w:r></w:p><w:p><w:r><w:t>Gamma delta</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            markup_mode: MarkupViewMode::AllMarkup,
            ..SessionConfig::default()
        },
    )
    .expect("comments-protected session");

    assert_eq!(
        session.can_execute(&cmd("edit.insertText")).reason_key,
        Some("disabledReason.viewing")
    );
    assert!(session.can_execute(&cmd("comment.create")).enabled);

    let paras = session.store().body().index().paragraphs().to_vec();
    let (c1_id, c2_id) = seed_two_comments_and_reply(&mut session, &paras);
    assert_comment_edit_resolve_and_reopen(&mut session, &c1_id);
    assert_comment_navigation_and_delete(&mut session, &paras, &c1_id, &c2_id);
    assert_comment_readonly_and_forms_protection();
}

#[test]
fn comment_create_excludes_hidden_insertions_in_original_and_all_markup_modes() {
    let pkg = build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins><w:r><w:t>world</w:t></w:r></w:p>
               <w:p><w:r><w:t>Next para</w:t></w:r></w:p>"#,
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            markup_mode: MarkupViewMode::Original,
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let part_id = session.package().main_part_id().clone();
    let paras = session.store().body().index().paragraphs().to_vec();

    // In Original mode, projected paragraph text is "Hello world"; selecting "world" [6, 11)
    // must anchor over "world" [12, 17) rather than [6, 17) (which includes <w:ins>"added "</w:ins>).
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 11,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let c_orig = exec(
        &mut session,
        "comment.create",
        json!({ "text": "Orig span" }),
    )
    .expect("create in Original mode");
    let c_orig_id = c_orig.data["commentId"].as_str().unwrap().to_owned();
    let p0_orig = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(collect_comment_span_text(p0_orig, &c_orig_id), "world");

    // Cross-paragraph selection starting at "world" in Original mode must also skip hidden <w:ins>.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let c_cross = exec(
        &mut session,
        "comment.create",
        json!({ "text": "Cross span" }),
    )
    .expect("create cross-paragraph in Original mode");
    let c_cross_id = c_cross.data["commentId"].as_str().unwrap().to_owned();
    let p0_cross = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(collect_comment_span_text(p0_cross, &c_cross_id), "world");

    // In AllMarkup mode, "world" is at [12, 17) and also anchors exclusively over "world".
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("switch to AllMarkup");
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 12,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: paras[0],
                    utf16_offset: 17,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let c_all = exec(
        &mut session,
        "comment.create",
        json!({ "text": "All span" }),
    )
    .expect("create in AllMarkup mode");
    let c_all_id = c_all.data["commentId"].as_str().unwrap().to_owned();
    let p0_all = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(collect_comment_span_text(p0_all, &c_all_id), "world");
}

#[test]
fn review_filter_hiding_active_change_clears_and_resolves_next_visible() {
    let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>First</w:t></w:r></w:ins></w:p>
            <w:p><w:ins w:id="2" w:author="Bob" w:date="2026-11-22T10:05:00Z"><w:r><w:t>Second</w:t></w:r></w:ins></w:p>
        "#;
    let mut session =
        EditorSession::from_package(build_pkg(body, ""), None, SessionConfig::default())
            .expect("session");

    let list = exec(&mut session, "review.listChanges", json!({})).expect("list");
    let g_alice = RevisionChangeId(list.data["changes"][0]["groupId"].as_u64().unwrap());
    let g_bob = RevisionChangeId(list.data["changes"][1]["groupId"].as_u64().unwrap());

    let n1 = exec(&mut session, "review.nextChange", json!({})).expect("nextChange");
    assert_eq!(n1.snapshot.active_change_id, Some(g_alice));

    let filtered = exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": ["Alice"] }),
    )
    .expect("hide Alice");
    assert!(filtered.changed);
    assert_eq!(filtered.snapshot.active_change_id, None);
    assert!(session.can_execute(&cmd("review.acceptAndNext")).enabled);

    let accepted = exec(&mut session, "review.acceptAndNext", json!({}))
        .expect("acceptAndNext skips hidden Alice and resolves Bob");
    assert!(accepted.changed);
    let remaining = exec(&mut session, "review.listChanges", json!({})).expect("list after");
    let rem_arr = remaining.data["changes"].as_array().unwrap();
    assert_eq!(rem_arr.len(), 1);
    assert_eq!(rem_arr[0]["author"], "Alice");

    // Defense in depth: even if active_change_id points to a hidden group, acceptChange skips to visible group.
    let mut s2 = EditorSession::from_package(build_pkg(body, ""), None, SessionConfig::default())
        .expect("s2");
    s2.set_markup_filter(MarkupFilter {
        hidden_authors: BTreeSet::from(["Alice".to_owned()]),
        ..MarkupFilter::default()
    });
    s2.set_active_change_id(Some(g_alice));
    let acc2 = exec(&mut s2, "review.acceptChange", json!({}))
        .expect("acceptChange skips hidden active group and resolves Bob");
    assert!(acc2.changed);
    assert_ne!(g_alice, g_bob);
    let rem2 = exec(&mut s2, "review.listChanges", json!({})).expect("list s2");
    assert_eq!(rem2.data["changes"][0]["author"], "Alice");
}

#[test]
fn comment_resolve_reopen_and_delete_require_comment_id() {
    let mut session = EditorSession::from_package(
        build_pkg("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", ""),
        None,
        SessionConfig {
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        },
    )
    .expect("session");

    let created =
        exec(&mut session, "comment.create", json!({ "text": "Keep me" })).expect("create comment");
    assert!(session.active_comment_id().is_some());
    assert_eq!(created.data["commentId"], "1");

    for (id, payload) in [
        ("comment.resolve", json!({})),
        ("comment.resolve", json!({ "commentId": null })),
        ("comment.reopen", json!({})),
        ("comment.reopen", json!({ "commentId": null })),
        ("comment.delete", json!({})),
        ("comment.delete", json!({ "commentId": null })),
    ] {
        let err =
            exec(&mut session, id, payload).expect_err("missing/null required commentId must fail");
        assert!(
            matches!(err, CommandError::BadRequest(_)),
            "{id} returned {err:?}"
        );
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }

    let threads = exec(&mut session, "comment.listThreads", json!({})).expect("list");
    assert_eq!(threads.data["threads"].as_array().unwrap().len(), 1);
}

#[test]
fn set_document_protection_applies_and_removes_editing_restrictions() {
    use rocx_store::{DocumentProtectionEdit, StoreRejection, read_document_protection};

    let mut session = EditorSession::from_package(
        build_pkg("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", ""),
        None,
        SessionConfig::default(),
    )
    .expect("session");

    let prot_res = exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforcement": true }),
    )
    .expect("apply readOnly protection");
    assert!(prot_res.changed);
    assert!(
        session
            .can_execute(&cmd("review.setDocumentProtection"))
            .enabled
    );
    assert!(
        session
            .can_execute(&cmd("review.setDocumentProtection"))
            .active
    );
    assert_eq!(
        read_document_protection(session.package()).edit,
        DocumentProtectionEdit::ReadOnly
    );
    assert!(read_document_protection(session.package()).enforced);

    let blocked = exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Blocked" }),
    )
    .expect_err("readOnly must block insertText");
    assert!(matches!(
        blocked,
        CommandError::Rejected(StoreRejection::DocumentProtected)
    ));

    let unprot_res = exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "none", "enforcement": false }),
    )
    .expect("remove protection under readOnly");
    assert!(unprot_res.changed);
    assert!(
        !session
            .can_execute(&cmd("review.setDocumentProtection"))
            .active
    );

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Unlocked " }),
    )
    .expect("insertText succeeds after protection removed");

    // Undo insertText, then undo protection removal -> ReadOnly is active again.
    exec(&mut session, "edit.undo", json!({})).expect("undo insertText");
    exec(&mut session, "edit.undo", json!({})).expect("undo protection removal");
    assert_eq!(
        read_document_protection(session.package()).edit,
        DocumentProtectionEdit::ReadOnly
    );
    assert!(read_document_protection(session.package()).enforced);
    assert!(exec(&mut session, "edit.insertText", json!({ "text": "Nope" })).is_err());

    // Redo protection removal -> unprotected and editable again.
    assert!(session.redo().is_some());
    assert_eq!(
        read_document_protection(session.package()).edit,
        DocumentProtectionEdit::None
    );
    exec(&mut session, "edit.insertText", json!({ "text": "Again" }))
        .expect("insertText succeeds after redo");

    // All other ST_DocProtect modes apply cleanly and remain switchable even while protected.
    for (wire, expected) in [
        ("Comments", DocumentProtectionEdit::Comments),
        ("trackedChanges", DocumentProtectionEdit::TrackedChanges),
        ("Forms", DocumentProtectionEdit::Forms),
    ] {
        exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": wire, "enforced": true, "formattingRestrictions": true }),
        )
        .expect("switch protection mode");
        let prot = read_document_protection(session.package());
        assert_eq!(prot.edit, expected);
        assert!(prot.enforced);
    }

    // Reject invalid payloads cleanly.
    for bad in [
        json!({ "edit": "bogus" }),
        json!({ "edit": "none", "enforcement": true }),
        json!({ "edit": "readOnly", "enforcement": true, "enforced": false }),
        json!({ "edit": "readOnly", "unknownField": 1 }),
    ] {
        assert!(matches!(
            exec(&mut session, "review.setDocumentProtection", bad).unwrap_err(),
            CommandError::BadRequest(_)
        ));
    }
}

#[test]
fn m20_privacy_redaction_merge_and_codec_commands_round_trip() {
    let dir = M20TempDir::new("all");
    let read_dir = dir.path().join("read");
    let write_dir = dir.path().join("write");
    std::fs::create_dir_all(&read_dir).expect("create read_dir");
    std::fs::create_dir_all(&write_dir).expect("create write_dir");

    assert_privacy_scrub_and_undo_round_trip();
    assert_redaction_and_flattened_pdf_round_trip(&write_dir);
    assert_merge3way_and_codecs_round_trip(&read_dir, &write_dir);
}

#[test]
fn m20_edge_cases_redaction_limits_apply_and_merge_policies() {
    let dir = M20TempDir::new("edge");
    let allowed_dir = dir.path().join("allowed");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&allowed_dir).expect("create allowed");
    std::fs::create_dir_all(&outside_dir).expect("create outside");

    let pkg = build_pkg(
        "<w:p><w:r><w:t>Keep first para</w:t></w:r></w:p><w:p><w:r><w:t>Drop second block</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>SecretCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>",
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: crate::PathSandbox::confined(
                vec![allowed_dir.clone()],
                vec![allowed_dir.clone()],
            ),
            ..SessionConfig::default()
        },
    )
    .expect("session");

    let paras = session.store().body().index().paragraphs().to_vec();
    let tables = session.store().body().index().tables().to_vec();
    let part_id = session.package().main_part_id().clone();
    assert!(paras.len() >= 2);
    assert_eq!(tables.len(), 1);

    let r1 = exec(
        &mut session,
        "redact.addRect",
        json!({
            "pageIndex": 0,
            "xPt": 72.0,
            "yPt": 72.0,
            "widthPt": 100.0,
            "heightPt": 24.0,
            "style": "white",
            "label": "Logo"
        }),
    )
    .expect("redact.addRect");
    let id1 = r1.data["mark"]["id"].as_u64().expect("id1");
    let removed =
        exec(&mut session, "redact.removeMark", json!({ "id": id1 })).expect("redact.removeMark");
    assert_eq!(removed.data["removed"], json!(true));
    let missing_err =
        exec(&mut session, "redact.removeMark", json!({ "id": id1 })).expect_err("missing mark id");
    assert_eq!(
        missing_err.control_error_code(),
        rocx_contracts::ControlErrorCode::BadRequest
    );

    let r2 = exec(
            &mut session,
            "redact.addRect",
            json!({ "pageIndex": 0, "xPt": 72.0, "yPt": 100.0, "widthPt": 80.0, "heightPt": 16.0, "style": "white" }),
        )
        .expect("second rect");
    let id2 = r2.data["mark"]["id"].as_u64().expect("id2");
    assert!(id2 > id1, "redaction mark IDs must remain monotonic");

    session
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id: paras[1],
            },
            rocx_contracts::RedactionStyle::Black,
            Some("WholePara".to_owned()),
        )
        .expect("add Paragraph BlockNode mark");
    session
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::BlockNode {
                part_id,
                node_id: tables[0],
            },
            rocx_contracts::RedactionStyle::Black,
            Some("WholeTable".to_owned()),
        )
        .expect("add Table BlockNode mark");

    let bad_dpi_low = session
        .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
            dpi: 71,
            style: rocx_contracts::RedactionStyle::White,
            strip_all_metadata: true,
        })
        .expect_err("dpi 71 must fail");
    assert_eq!(
        bad_dpi_low.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );
    let bad_dpi_high = session
        .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
            dpi: 301,
            style: rocx_contracts::RedactionStyle::Black,
            strip_all_metadata: true,
        })
        .expect_err("dpi 301 must fail");
    assert_eq!(
        bad_dpi_high.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    let pdf_min_dpi = session
        .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
            dpi: 72,
            style: rocx_contracts::RedactionStyle::White,
            strip_all_metadata: true,
        })
        .expect("dpi 72 flattened pdf");
    assert!(pdf_min_dpi.starts_with(b"%PDF-1."));

    let applied =
        exec(&mut session, "redact.applyToDocument", json!({})).expect("apply blocks + page rect");
    assert_eq!(applied.data["appliedCount"], json!(2));
    assert_eq!(applied.data["skippedRects"], json!(1));
    let p_after = find_element_in_part(session.package().main_part(), paras[1])
        .expect("redacted para remains");
    assert_eq!(project_final_paragraph_text(p_after), "[REDACTED]");
    assert!(
        find_element_in_part(session.package().main_part(), tables[0]).is_none(),
        "Table BlockNode redaction mark must delete table"
    );

    let escape_pdf = outside_dir.join("escape.pdf");
    let sandbox_err = exec(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": escape_pdf.to_string_lossy() }),
    )
    .expect_err("sandbox must reject escape PDF path");
    assert_eq!(
        sandbox_err.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");
    let batch: Vec<_> = (0..=crate::MAX_REDACTION_MARKS)
        .map(|i| {
            (
                rocx_contracts::RedactionTarget::PageRect {
                    page_index: 0,
                    x_pt: 1.0 + i as f64,
                    y_pt: 1.0,
                    width_pt: 2.0,
                    height_pt: 2.0,
                },
                rocx_contracts::RedactionStyle::Black,
                None,
            )
        })
        .collect();
    assert!(session.add_redaction_marks_batch(batch).is_err());

    let base_p = allowed_dir.join("base.docx");
    let ours_p = allowed_dir.join("ours.docx");
    let theirs_p = allowed_dir.join("theirs.docx");
    let esc_in = outside_dir.join("esc.docx");
    let esc_out = outside_dir.join("merged.docx");
    write_docx(
        &base_p,
        &build_pkg("<w:p><w:r><w:t>Base</w:t></w:r></w:p>", ""),
    );
    write_docx(
        &ours_p,
        &build_pkg("<w:p><w:r><w:t>Ours</w:t></w:r></w:p>", ""),
    );
    write_docx(
        &theirs_p,
        &build_pkg("<w:p><w:r><w:t>Theirs</w:t></w:r></w:p>", ""),
    );
    write_docx(
        &esc_in,
        &build_pkg("<w:p><w:r><w:t>Esc</w:t></w:r></w:p>", ""),
    );

    for policy in ["preferOurs", "preferTheirs"] {
        let res = exec(
            &mut session,
            "compare.merge3Way",
            json!({
                "basePath": base_p.to_string_lossy(),
                "oursPath": ours_p.to_string_lossy(),
                "theirsPath": theirs_p.to_string_lossy(),
                "conflictPolicy": policy,
                "returnBase64": true,
                "activatePreview": true
            }),
        )
        .expect("merge policy");
        assert!(res.changed);
        assert_eq!(res.data["conflictPolicy"], json!(policy));
        assert!(!res.data["docxBase64"].as_str().unwrap_or("").is_empty());
    }

    let err_in = exec(
        &mut session,
        "compare.merge3Way",
        json!({
            "basePath": esc_in.to_string_lossy(),
            "oursPath": ours_p.to_string_lossy(),
            "theirsPath": theirs_p.to_string_lossy(),
        }),
    )
    .expect_err("escape input rejected");
    assert_eq!(
        err_in.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );

    let err_out = exec(
        &mut session,
        "compare.merge3Way",
        json!({
            "basePath": base_p.to_string_lossy(),
            "oursPath": ours_p.to_string_lossy(),
            "theirsPath": theirs_p.to_string_lossy(),
            "outputPath": esc_out.to_string_lossy(),
        }),
    )
    .expect_err("escape output rejected");
    assert_eq!(
        err_out.control_error_code(),
        rocx_contracts::ControlErrorCode::Rejected
    );
}
