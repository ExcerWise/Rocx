use super::*;

#[test]
fn master_compile_book_enforces_sandbox_cycle_and_depth_caps() {
    use rocx_contracts::ControlErrorCode;

    let dir = temp_master_dir("sandbox_cycle_depth");
    let outside_dir = temp_master_dir("outside");
    let ch1_path = dir.join("ch1.docx");
    let master_path = dir.join("master.docx");
    let nested_path = dir.join("nested.docx");
    let outside_path = outside_dir.join("secret.docx");
    let bad_ext_path = dir.join("notes.txt");

    std::fs::write(&bad_ext_path, b"not docx").unwrap();
    write_chapter_docx(&ch1_path, "Chapter One Body");
    write_chapter_docx(&outside_path, "Outside Secret");
    write_master_with_subdoc_docx(&nested_path, "Nested Lead", "ch1.docx");

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut session = EditorSession::new_blank(crate::SessionConfig {
        sandbox: sandbox.clone(),
        ..crate::SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Book Title" }),
    )
    .unwrap();
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // 1. Insert valid relative subdoc and verify compileBook works.
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(listed.data["count"], json!(1));
    assert_eq!(
        listed.data["subDocuments"][0]["targetPath"],
        json!("ch1.docx")
    );

    let out_book = dir.join("compiled.docx");
    let compiled = exec(
        &mut session,
        "master.compileBook",
        json!({
            "outputPath": out_book.to_string_lossy(),
            "insertChapterSectionBreaks": true
        }),
    )
    .unwrap();
    assert_eq!(compiled.data["chapterCount"], json!(1));
    assert!(compiled.data["pageCount"].as_u64().unwrap_or(0) >= 1);
    assert!(out_book.exists());

    // 2. Reject outside sandbox path on compileBook / insertSubDocument.
    let r_id = listed.data["subDocuments"][0]["relId"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": r_id }),
    )
    .unwrap();

    assert_eq!(
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "../outside/secret.docx" }),
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": outside_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(matches!(
        exec(&mut session, "master.compileBook", json!({})).unwrap_err(),
        crate::error::CommandError::SandboxViolation(_)
    ));
    let outside_rel = exec(&mut session, "master.listSubDocuments", json!({}))
        .unwrap()
        .data["subDocuments"][0]["relId"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": outside_rel }),
    )
    .unwrap();

    // 3. Reject self-cycle (master -> master) and nested depth > 1 (master -> nested -> ch1).
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "master.docx" }),
    )
    .unwrap();
    assert!(exec(&mut session, "master.compileBook", json!({})).is_err());
    let cyc_rel = exec(&mut session, "master.listSubDocuments", json!({}))
        .unwrap()
        .data["subDocuments"][0]["relId"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": cyc_rel }),
    )
    .unwrap();

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "nested.docx" }),
    )
    .unwrap();
    assert!(exec(&mut session, "master.compileBook", json!({})).is_err());

    // 4. Reject non-.docx target on insertSubDocument.
    assert!(
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "notes.txt" }),
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn master_unlink_reorder_inplace_compile_refreshes_fields_and_caps() {
    let dir = temp_master_dir("unlink_reorder_caps");
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    write_chapter_docx(&ch1_path, "Alpha Chapter");
    write_chapter_docx(&ch2_path, "Beta Chapter");

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut session = EditorSession::new_blank(crate::SessionConfig {
        sandbox,
        ..crate::SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "TOC Lead" }),
    )
    .unwrap();
    let master_path = dir.join("book.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    exec(&mut session, "insert.toc", json!({})).unwrap();
    let c1 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    let c2 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    let r1 = c1.data["relId"].as_str().unwrap().to_owned();
    let r2 = c2.data["relId"].as_str().unwrap().to_owned();

    exec(
        &mut session,
        "master.reorderSubDocuments",
        json!({ "relIds": [r2, r1] }),
    )
    .unwrap();
    let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(
        listed.data["subDocuments"][0]["targetPath"],
        json!("ch2.docx")
    );
    assert_eq!(
        listed.data["subDocuments"][1]["targetPath"],
        json!("ch1.docx")
    );

    // Unlink ch2 inline, then undo cleanly.
    exec(
        &mut session,
        "master.unlinkSubDocument",
        json!({ "relId": r2, "insertSectionBreak": true }),
    )
    .unwrap();
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(1)
    );
    assert!(session.undo().is_some());
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(2)
    );

    // Compile in-place + single atomic undo/redo.
    let pre_subdocs = exec(&mut session, "master.listSubDocuments", json!({}))
        .unwrap()
        .data["subDocuments"]
        .clone();
    let inplace = exec(
        &mut session,
        "master.compileBook",
        json!({ "insertChapterSectionBreaks": true }),
    )
    .unwrap();
    assert_eq!(inplace.data["chapterCount"], json!(2));
    assert_eq!(inplace.data["replacedActiveDocument"], json!(true));
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(0)
    );
    let compiled_text = exec(&mut session, "doc.getText", json!({})).unwrap();
    assert!(
        compiled_text.data["text"]
            .as_str()
            .unwrap_or("")
            .contains("Beta Chapter")
    );
    assert!(
        compiled_text.data["text"]
            .as_str()
            .unwrap_or("")
            .contains("Alpha Chapter")
    );
    assert!(session.undo().is_some());
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["subDocuments"],
        pre_subdocs
    );
    assert!(session.redo().is_some());
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(0)
    );

    // 65th chapter hits MAX_MASTER_SUBDOCS cap.
    let mut cap_session = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
    for idx in 0..rocx_store::MAX_MASTER_SUBDOCS {
        let p = format!("ch_{idx}.docx");
        exec(
            &mut cap_session,
            "master.insertSubDocument",
            json!({ "targetPath": p }),
        )
        .unwrap();
    }
    assert!(
        exec(
            &mut cap_session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch_64.docx" })
        )
        .is_err()
    );

    // Aggregate > 64 MiB payload cap test via 60 chapters x ~1.15 MiB.
    assert_aggregate_payload_cap(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn master_compile_book_rejects_zip_bomb_during_inflation_under_aggregate_cap() {
    let dir = temp_master_dir("zip_inflation_cap");
    let ch1_path = dir.join("ch1_big.docx");
    let ch2_path = dir.join("ch2_big.docx");

    // Build ~35.2 MiB uncompressed chapter that compresses to ~5.5 MiB (ratio ~6.4 <= 100),
    // so each chapter individually opens cleanly under ResourceLimits::DEFAULT.
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut block = String::with_capacity(32 * 1024);
    for _ in 0..(8 * 1024 / 8) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        for shift in [0, 8, 16, 24, 32, 40, 48, 56] {
            let ch = (b'A' + (((seed >> shift) as u8) % 26)) as char;
            block.push(ch);
        }
    }
    block.extend(std::iter::repeat_n('A', 24 * 1024));

    let mut big_text = String::with_capacity(block.len() * 1100);
    for _ in 0..1100 {
        big_text.push_str(&block);
    }
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{big_text}</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let zip_bytes = write_zip_deterministic(&[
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
    .unwrap();
    assert!(
        zip_bytes.len() < 20 * 1024 * 1024,
        "compressed zip must remain well under 64 MiB"
    );
    // Verify single chapter inflates cleanly under default limits.
    let _ = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT)
        .expect("individual chapter inflates cleanly");

    std::fs::write(&ch1_path, &zip_bytes).unwrap();
    std::fs::write(&ch2_path, &zip_bytes).unwrap();

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut sess = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut sess,
        "file.saveAs",
        json!({ "path": dir.join("master.docx").to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut sess,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1_big.docx" }),
    )
    .unwrap();
    exec(
        &mut sess,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2_big.docx" }),
    )
    .unwrap();

    let err = exec(&mut sess, "master.compileBook", json!({})).unwrap_err();
    assert!(
        matches!(
            err,
            CommandError::PayloadTooLarge(ref msg)
                if msg.contains("max_package_bytes") || msg.contains("max_part_bytes")
        ),
        "expected OoxmlPackage::from_bytes to reject during ZIP inflation within clamped remaining budget, got: {err:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn master_compile_book_output_path_succeeds_under_protection_and_tracking() {
    use rocx_store::{
        DocumentProtectionEdit, LifecycleOp, StoreRejection, TransactionOptions,
        package_has_subdocs,
    };
    let dir = temp_master_dir("protected_export");
    let ch1_path = dir.join("ch1.docx");
    write_chapter_docx(&ch1_path, "Protected Export Chapter");

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut sess = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut sess,
        "edit.insertText",
        json!({ "text": "Cover Lead" }),
    )
    .unwrap();
    exec(&mut sess, "insert.pageField", json!({ "kind": "page" })).unwrap();
    exec(
        &mut sess,
        "file.saveAs",
        json!({ "path": dir.join("master.docx").to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut sess,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();

    let modes: [(&str, Option<DocumentProtectionEdit>, bool, bool); 5] = [
        (
            "readonly",
            Some(DocumentProtectionEdit::ReadOnly),
            false,
            true,
        ),
        (
            "comments",
            Some(DocumentProtectionEdit::Comments),
            false,
            true,
        ),
        ("forms", Some(DocumentProtectionEdit::Forms), false, true),
        (
            "tracked_prot",
            Some(DocumentProtectionEdit::TrackedChanges),
            true,
            false,
        ),
        ("track_only", None, true, false),
    ];

    for (label, prot_edit, track_on, expect_doc_prot) in modes {
        // Reset protection & tracking on master before configuring mode.
        sess.apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
        sess.transact_story(
            StoryScope::Body,
            vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: false }],
            TransactionOptions::interactive(),
        )
        .unwrap();

        if track_on {
            sess.transact_story(
                StoryScope::Body,
                vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: true }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        }
        if let Some(edit) = prot_edit {
            sess.apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        }

        let out_path = dir.join(format!("out_{label}.docx"));
        let outcome = exec(
            &mut sess,
            "master.compileBook",
            json!({ "outputPath": out_path.to_string_lossy() }),
        )
        .unwrap_or_else(|e| panic!("outputPath compileBook failed under {label}: {e:?}"));
        assert!(
            !outcome.changed,
            "{label}: outputPath export must not mutate master"
        );
        assert_eq!(outcome.data["replacedActiveDocument"], json!(false));
        assert!(out_path.exists(), "{label}: exported book must exist");

        let out_bytes = std::fs::read(&out_path).unwrap();
        let (exported_pkg, _) =
            OoxmlPackage::from_bytes(&out_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(!package_has_subdocs(&exported_pkg));
        assert_eq!(
            exec(&mut sess, "master.listSubDocuments", json!({}))
                .unwrap()
                .data["count"],
            json!(1),
            "{label}: master must retain subdocument link"
        );

        // In-place compileBook (no outputPath) and invalid/non-export payloads must still reject
        // with protection/tracking errors rather than BadRequest/SandboxViolation.
        let reject_payloads = [
            json!({}),
            json!({ "outputPath": null }),
            json!({ "outputPath": "" }),
            json!({ "outputPath": "   " }),
            json!({ "outputPath": 123 }),
            json!({ "outputPath": out_path.to_string_lossy(), "extra": 1 }),
            json!({
                "outputPath": out_path.to_string_lossy(),
                "insertChapterSectionBreaks": "bad"
            }),
        ];
        for payload in reject_payloads {
            let err = exec(&mut sess, "master.compileBook", payload.clone()).unwrap_err();
            if expect_doc_prot {
                assert!(
                    matches!(
                        err,
                        CommandError::Rejected(StoreRejection::DocumentProtected)
                    ),
                    "{label}: payload {payload} expected DocumentProtected, got {err:?}"
                );
            } else {
                assert!(
                    matches!(
                        err,
                        CommandError::Rejected(StoreRejection::TrackedChangesUnsupported)
                    ),
                    "{label}: payload {payload} expected TrackedChangesUnsupported, got {err:?}"
                );
            }
        }
    }

    // On an unlocked/untracked master, empty/whitespace outputPath is BadRequest,
    // while `"outputPath": null` performs an in-place compile.
    sess.apply_lifecycle_op(
        &LifecycleOp::SetDocumentProtection {
            edit: DocumentProtectionEdit::None,
            enforced: false,
            formatting_restrictions: None,
        },
        TransactionOptions::interactive(),
    )
    .unwrap();
    sess.transact_story(
        StoryScope::Body,
        vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: false }],
        TransactionOptions::interactive(),
    )
    .unwrap();
    assert!(matches!(
        exec(&mut sess, "master.compileBook", json!({ "outputPath": "" })).unwrap_err(),
        CommandError::BadRequest(_)
    ));
    assert!(matches!(
        exec(
            &mut sess,
            "master.compileBook",
            json!({ "outputPath": "   " })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));
    let null_out = exec(
        &mut sess,
        "master.compileBook",
        json!({ "outputPath": null }),
    )
    .unwrap();
    assert_eq!(null_out.data["replacedActiveDocument"], json!(true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn convert_text_to_table_rejects_selection_spanning_subdoc() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSub1" Type="{}" Target="ch1.docx" TargetMode="External"/></Relationships>"#,
        rocx_store::REL_TYPE_SUBDOCUMENT
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{}" ><w:body>
                <w:p><w:r><w:t>A,B</w:t></w:r></w:p>
                <w:subDoc r:id="rIdSub1"/>
                <w:p><w:r><w:t>C,D</w:t></w:r></w:p>
                <w:p/>
            </w:body></w:document>"#,
        rocx_store::RELS_NS
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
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
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let paras = session.store().body().index().paragraphs().to_vec();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: paras[1],
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let err = exec(
        &mut session,
        "table.convertTextToTable",
        json!({ "separator": "comma" }),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::Rejected(rocx_store::StoreRejection::InvalidOperation(_))
    ));
}

#[test]
fn master_document_nested_relative_subdoc_and_junction_canonicalization() {
    let dir = temp_master_dir("nested_rel_subdoc");
    let chapters_dir = dir.join("chapters");
    let outside_dir = temp_master_dir("nested_rel_outside");
    std::fs::create_dir_all(&chapters_dir).unwrap();
    let nested_ch = chapters_dir.join("ch1.docx");
    let outside_ch = outside_dir.join("secret.docx");
    let master_path = dir.join("master.docx");
    let out_book = dir.join("compiled.docx");
    write_chapter_docx(&nested_ch, "Nested Chapter Body");
    write_chapter_docx(&outside_ch, "Outside Secret Body");

    let junc_dir = dir.join("junc_out");
    #[cfg(windows)]
    {
        let output = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_dir.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_dir, &junc_dir).unwrap();
    }

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut session = EditorSession::new_blank(crate::SessionConfig {
        sandbox,
        ..crate::SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // Verify canonicalized relative path uses native separators and rejects empty/./leading-slash segments.
    let resolved_nested =
        super::super::resolve_subdoc_candidate_path(&session, "chapters/ch1.docx").unwrap();
    #[cfg(windows)]
    assert!(
        !resolved_nested.to_string_lossy().contains('/'),
        "Windows verbatim path must not contain forward slashes: {}",
        resolved_nested.display()
    );
    let resolved_curdir =
        super::super::resolve_subdoc_candidate_path(&session, "chapters/./ch1.docx").unwrap();
    assert_eq!(resolved_curdir, resolved_nested);
    for bad_rel in [
        "chapters//ch1.docx",
        "\\ch1.docx",
        "/ch1.docx",
        "C:ch1.docx",
    ] {
        assert!(
            super::super::resolve_subdoc_candidate_path(&session, bad_rel).is_err(),
            "malformed relative subdoc `{bad_rel}` must be rejected"
        );
    }

    let ins = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "chapters/ch1.docx" }),
    )
    .unwrap();
    let rel_id = ins.data["relId"].as_str().unwrap().to_owned();
    let compiled = exec(
        &mut session,
        "master.compileBook",
        json!({ "outputPath": out_book.to_string_lossy() }),
    )
    .expect("nested relative chapters/ch1.docx compileBook must succeed in confined sandbox");
    assert_eq!(compiled.data["chapterCount"], json!(1));
    assert!(out_book.exists());

    exec(
        &mut session,
        "master.unlinkSubDocument",
        json!({ "relId": rel_id }),
    )
    .expect("nested relative chapters/ch1.docx unlinkSubDocument must succeed");

    // Junction path must fail via junction canonicalization escape check (not ERROR_INVALID_NAME).
    let junc_ins = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "junc_out/secret.docx" }),
    )
    .unwrap();
    let junc_rel = junc_ins.data["relId"].as_str().unwrap().to_owned();
    let junc_err = exec(&mut session, "master.compileBook", json!({})).unwrap_err();
    assert!(
        matches!(&junc_err, CommandError::SandboxViolation(msg) if msg.contains("outside confined read roots")),
        "expected junction canonicalization escape rejection, got {junc_err:?}"
    );
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": junc_rel }),
    )
    .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside_dir);
}
