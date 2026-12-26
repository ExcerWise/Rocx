use super::*;

#[test]
fn master_doc_create_split_merge_insert_at_selection_and_uri_sandbox_resolution() {
    let guard = MasterTestDirGuard::new("create_split_merge_uri");
    let root_dir = guard.path();
    let book_dir = root_dir.join("book");
    let shared_dir = root_dir.join("shared");
    std::fs::create_dir_all(&book_dir).unwrap();
    std::fs::create_dir_all(&shared_dir).unwrap();

    let outside_dir = temp_master_dir("outside_uri_escape");
    let outside_docx = outside_dir.join("secret.docx");
    write_headed_chapter_docx(&outside_docx, "Secret", &["Outside"]);

    // 1. URI %20, file:///, and ../ inside sandbox read root.
    let ch_space_path = book_dir.join("Chapter One.docx");
    let ch_sibling_path = shared_dir.join("Sibling Ch.docx");
    let ch_file_uri_path = book_dir.join("Uri Chapter.docx");
    write_headed_chapter_docx(&ch_space_path, "Space Chapter", &["Body A", "Body B"]);
    write_headed_chapter_docx(&ch_sibling_path, "Sibling Chapter", &["Sibling body"]);
    write_headed_chapter_docx(&ch_file_uri_path, "URI Chapter", &["URI body"]);

    let mut session = new_confined_master_session(root_dir);
    let master_path = book_dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // Insert two paragraphs and test atSelection=true between them.
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Para One" }),
    )
    .unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Para Two" }),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    move_caret_to_para(&mut session, p0, 0);

    let ins_at_sel = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "Chapter%20One.docx", "atSelection": true }),
    )
    .unwrap();
    let subdoc_node_id = rocx_contracts::NodeId(ins_at_sel.data["nodeId"].as_u64().unwrap());
    let body_elem = crate::commands::outline::find_body_element(session.package()).unwrap();
    let second_child = body_elem.children[1].as_element().unwrap();
    assert!(
        second_child
            .children
            .iter()
            .any(|c| c.id() == subdoc_node_id),
        "atSelection must insert <w:p><w:subDoc/></w:p> right after p0"
    );

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "../shared/Sibling%20Ch.docx" }),
    )
    .unwrap();
    let file_uri = rocx_store::encode_subdoc_target_uri(&format!(
        "file:///{}",
        ch_file_uri_path
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    ));
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": file_uri }),
    )
    .unwrap();

    // Hostile URI / traversal outside sandbox must fail.
    for bad in [
        "../../outside.docx",
        "http://evil.com/ch.docx",
        r"\\server\share\ch.docx",
        "not_docx.txt",
    ] {
        assert!(
            exec(
                &mut session,
                "master.insertSubDocument",
                json!({ "targetPath": bad })
            )
            .is_err(),
            "hostile target `{bad}` must reject"
        );
    }

    // Expand all 3 URI-encoded chapters cleanly.
    let exp = exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert_eq!(exp.data["chapterCount"], json!(3));

    // Split first subdocument before its 2nd paragraph ("Body A").
    let first_rel = session.master_expansion_state().entries[0].rel_id.clone();
    let first_p0 = session.master_expansion_state().entries[0].owned_block_ids[0];
    let first_p1 = session.master_expansion_state().entries[0].owned_block_ids[1];
    assert!(
        exec(
            &mut session,
            "master.splitSubDocument",
            json!({ "relId": first_rel, "splitBeforeNodeId": first_p0 }),
        )
        .is_err(),
        "splitting at first block must fail"
    );
    let split_res = exec(
        &mut session,
        "master.splitSubDocument",
        json!({ "relId": first_rel, "splitBeforeNodeId": first_p1 }),
    )
    .unwrap();
    let split_new_rel = split_res.data["newRelId"].as_str().unwrap().to_owned();
    let split_disk_path =
        std::path::PathBuf::from(split_res.data["resolvedPath"].as_str().unwrap());
    assert!(split_disk_path.exists());
    assert_eq!(session.master_expansion_state().entries.len(), 4);

    // Non-contiguous merge must reject; contiguous merge of first two must succeed.
    let third_rel = session.master_expansion_state().entries[2].rel_id.clone();
    assert!(
        exec(
            &mut session,
            "master.mergeSubDocuments",
            json!({ "relIds": [first_rel.clone(), third_rel] }),
        )
        .is_err()
    );
    let merge_res = exec(
        &mut session,
        "master.mergeSubDocuments",
        json!({ "relIds": [first_rel.clone(), split_new_rel] }),
    )
    .unwrap();
    assert_eq!(merge_res.data["count"], json!(3));
    assert!(
        split_disk_path.exists(),
        "absorbed .docx must remain untouched on disk"
    );
    assert!(read_docx_all_text(&ch_space_path).contains("Body A"));
    assert!(read_docx_all_text(&ch_space_path).contains("Body B"));

    // Collapse and test master.createSubDocument on Heading 1 + body paragraph (non-colliding).
    exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": true }),
    )
    .unwrap();

    let p_end = *session.store().body().index().paragraphs().last().unwrap();
    move_caret_to_para(&mut session, p_end, 0);
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Chapter Alpha" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    )
    .unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut session, "style.apply", json!({ "styleId": "Normal" })).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Alpha details" }),
    )
    .unwrap();

    let paras_now = session.store().body().index().paragraphs().to_vec();
    let h_alpha = paras_now[paras_now.len() - 2];
    move_caret_to_para(&mut session, h_alpha, 0);
    let created1 = exec(&mut session, "master.createSubDocument", json!({})).unwrap();
    assert_eq!(created1.data["targetPath"], json!("Chapter_Alpha.docx"));
    assert!(book_dir.join("Chapter_Alpha.docx").exists());
    assert!(read_docx_all_text(&book_dir.join("Chapter_Alpha.docx")).contains("Alpha details"));

    // Second createSubDocument with same heading produces Chapter_Alpha_2.docx.
    let p_end2 = *session.store().body().index().paragraphs().last().unwrap();
    move_caret_to_para(&mut session, p_end2, 0);
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Chapter Alpha" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    )
    .unwrap();
    let h_alpha2 = *session.store().body().index().paragraphs().last().unwrap();
    move_caret_to_para(&mut session, h_alpha2, 0);
    let created2 = exec(&mut session, "master.createSubDocument", json!({})).unwrap();
    assert_eq!(created2.data["targetPath"], json!("Chapter_Alpha_2.docx"));
    assert!(book_dir.join("Chapter_Alpha_2.docx").exists());

    // Expanded createSubDocument + undo/redo roundtrip.
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    let p0_exp = session.store().body().index().paragraphs()[0];
    move_caret_to_para(&mut session, p0_exp, 0);
    let created_exp = exec(
        &mut session,
        "master.createSubDocument",
        json!({ "startBlockId": p0_exp.0, "endBlockId": p0_exp.0 }),
    )
    .unwrap();
    let exp_count = created_exp.data["count"].as_u64().unwrap();
    assert!(session.undo().is_some());
    assert_eq!(
        session.master_expansion_state().entries.len() as u64,
        exp_count - 1
    );
    assert!(session.redo().is_some());
    assert_eq!(
        session.master_expansion_state().entries.len() as u64,
        exp_count
    );

    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn master_convert_to_master_non_destructive_preserves_review_markup_and_enforces_guards() {
    let guard = MasterTestDirGuard::new("convert_to_master");
    let dir = guard.path();
    let out_dir = dir.join("converted");
    let outside_dir = dir.join("outside_escape");
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let source_path = dir.join("source_book.docx");
    let body_xml = r#"
            <w:p><w:r><w:t>Preamble Title</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
            <w:p>
                <w:commentRangeStart w:id="1"/>
                <w:r><w:t>Reviewed text </w:t></w:r>
                <w:ins w:id="2" w:author="Reviewer" w:date="2026-01-01T00:00:00Z"><w:r><w:t>inserted</w:t></w:r></w:ins>
                <w:commentRangeEnd w:id="1"/>
                <w:r><w:commentReference w:id="1"/></w:r>
            </w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
            <w:p><w:r><w:t>Second chapter content</w:t></w:r></w:p>
        "#;
    let comments_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="1" w:author="Reviewer" w:date="2026-01-01T00:00:00Z" w:initials="R"><w:p><w:r><w:t>Check wording</w:t></w:r></w:p></w:comment></w:comments>"#;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{}"/></Types>"#,
        rocx_store::CONTENT_TYPE_COMMENTS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{}" Target="comments.xml"/></Relationships>"#,
        rocx_store::REL_TYPE_COMMENTS
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings_xml =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let source_bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ])
    .unwrap();
    std::fs::write(&source_path, &source_bytes).unwrap();

    let sandbox = crate::sandbox::PathSandbox::confined(
        vec![dir.to_path_buf()],
        vec![dir.to_path_buf(), out_dir.clone()],
    );
    let cfg = SessionConfig {
        sandbox,
        ..SessionConfig::default()
    };
    let (source_pkg, _) =
        OoxmlPackage::from_bytes(&source_bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session =
        EditorSession::from_package(source_pkg, Some(source_path.clone()), cfg).unwrap();
    // Verify conversion works even in read-only viewing mode AND with trackRevisions active.
    session.set_viewing_mode(true);
    assert!(session.can_execute(&cmd("master.convertToMaster")).enabled);

    let rev_before = session.snapshot().revision;
    let outcome = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": out_dir.to_string_lossy(),
            "folderLayout": "subdocsInSubfolder",
            "subfolderName": "chapters",
            "masterFilename": "BookMaster.docx",
            "prefix": "part_",
            "splitStartBlocks": [1, 3],
            "keepPreambleInMaster": true,
        }),
    )
    .unwrap();

    assert!(!outcome.changed);
    assert_eq!(session.snapshot().revision, rev_before);
    assert!(!rocx_store::package_has_subdocs(session.package()));
    assert_eq!(std::fs::read(&source_path).unwrap(), source_bytes);
    assert_eq!(outcome.data["subdocCount"], json!(2));
    assert_eq!(outcome.data["preambleBlocks"], json!(1));

    let master_out = out_dir.join("BookMaster.docx");
    let sub1_out = out_dir.join("chapters").join("part_01_Chapter_One.docx");
    let sub2_out = out_dir.join("chapters").join("part_02_Chapter_Two.docx");
    assert!(master_out.exists());
    assert!(sub1_out.exists());
    assert!(sub2_out.exists());

    let (master_pkg, _) = OoxmlPackage::from_bytes(
        &std::fs::read(&master_out).unwrap(),
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    rocx_store::validate_package_invariants(&master_pkg).unwrap();
    let links = rocx_store::list_master_subdocs(&master_pkg);
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].target_path, "chapters/part_01_Chapter_One.docx");
    assert_eq!(links[1].target_path, "chapters/part_02_Chapter_Two.docx");

    let sub1_bytes = std::fs::read(&sub1_out).unwrap();
    let (sub1_pkg, _) = OoxmlPackage::from_bytes(&sub1_bytes, &ResourceLimits::DEFAULT).unwrap();
    rocx_store::validate_package_invariants(&sub1_pkg).unwrap();
    let sub1_doc_xml = rocx_store::serialize_ooxml_element(&sub1_pkg.main_part().root)
        .expect("serialize sub1 document");
    let sub1_text = read_docx_all_text(&sub1_out);
    assert!(sub1_text.contains("Chapter One"));
    assert!(sub1_text.contains("Reviewed text"));
    assert!(
        sub1_pkg
            .part(&rocx_contracts::PartId::new("word/comments.xml").unwrap())
            .is_some(),
        "subdocument 1 must preserve word/comments.xml"
    );
    assert!(
        sub1_doc_xml.contains("<w:ins"),
        "subdocument 1 must preserve tracked insertion"
    );

    // Overwrite protection rejects re-running without overwriteExisting: true
    let collide_err = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": out_dir.to_string_lossy(),
            "folderLayout": "subdocsInSubfolder",
            "subfolderName": "chapters",
            "masterFilename": "BookMaster.docx",
            "prefix": "part_",
            "splitStartBlocks": [1, 3],
            "keepPreambleInMaster": true,
        }),
    )
    .expect_err("must reject existing output without overwriteExisting");
    assert_eq!(collide_err.control_error_code(), ControlErrorCode::Rejected);

    // Explicit overwriteExisting: true + keepPreambleInMaster: false + subdocFilenames works
    let overwrite_ok = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": out_dir.to_string_lossy(),
            "folderLayout": "subdocsInSubfolder",
            "subfolderName": "chapters",
            "masterFilename": "BookMaster.docx",
            "splitStartBlocks": [1, 3],
            "keepPreambleInMaster": false,
            "overwriteExisting": true,
            "subdocFilenames": ["Custom_One.docx", "Custom_Two.docx"],
        }),
    )
    .unwrap();
    assert_eq!(overwrite_ok.data["preambleBlocks"], json!(0));
    assert!(out_dir.join("chapters").join("Custom_One.docx").exists());

    // Source collision rejected even with overwriteExisting: true
    let src_collide = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": dir.to_string_lossy(),
            "masterFilename": "source_book.docx",
            "splitStartBlocks": [1, 3],
            "overwriteExisting": true,
        }),
    )
    .expect_err("must never overwrite active source document");
    assert_eq!(src_collide.control_error_code(), ControlErrorCode::Rejected);

    // Sandbox escape outside write_roots rejected
    let escape_dir = guard
        .path()
        .parent()
        .unwrap()
        .join("outside_sandbox_target");
    let sandbox_err = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": escape_dir.to_string_lossy(),
            "masterFilename": "Master.docx",
            "splitStartBlocks": [1, 3],
        }),
    )
    .expect_err("must reject targetDir outside sandbox");
    assert_eq!(sandbox_err.control_error_code(), ControlErrorCode::Rejected);
}

#[test]
fn master_apply_template_to_all_dotx_updates_master_and_unlocked_skips_locked_and_readonly() {
    let guard = MasterTestDirGuard::new("apply_tpl_dotx");
    let dir = guard.path();

    let tpl_path = dir.join("Corporate.dotx");
    let dotx_bytes = build_custom_dotx_bytes("Facet", "224466", "BrandAccent", 11906, 16838);
    std::fs::write(&tpl_path, &dotx_bytes).unwrap();

    let ch1_path = dir.join("ch1_unlocked.docx");
    let ch2_path = dir.join("ch2_locked.docx");
    let ch3_path = dir.join("ch3_readonly.docx");
    write_headed_chapter_docx(&ch1_path, "Chapter 1", &["Unlocked body."]);
    write_headed_chapter_docx(&ch2_path, "Chapter 2", &["Locked body."]);
    write_headed_chapter_docx(&ch3_path, "Chapter 3", &["Readonly body."]);

    let ch2_orig_bytes = std::fs::read(&ch2_path).unwrap();
    let ch3_orig_bytes = std::fs::read(&ch3_path).unwrap();
    let _read_only = ReadOnlyFixture::new(&ch3_path);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    assert!(
        !session
            .can_execute(&rocx_contracts::CommandId::new("master.applyTemplateToAll").unwrap())
            .enabled,
        "command must be disabled before inserting subdocuments"
    );

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1_unlocked.docx" }),
    )
    .unwrap();
    let ins2 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2_locked.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch3_readonly.docx" }),
    )
    .unwrap();
    let ch2_rel = ins2.data["relId"].as_str().unwrap().to_owned();
    exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": ch2_rel, "locked": true }),
    )
    .unwrap();

    assert!(
        session
            .can_execute(&rocx_contracts::CommandId::new("master.applyTemplateToAll").unwrap())
            .enabled
    );

    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({
            "templatePath": tpl_path.to_string_lossy(),
            "overwriteExistingStyles": true,
            "copyTheme": true,
            "applyPageSetup": true,
            "attachTemplate": true,
            "updateStylesOnOpen": true,
            "applyToMaster": true,
        }),
    )
    .expect("applyTemplateToAll should succeed");

    assert_eq!(res.data["masterUpdated"], json!(true));
    assert_eq!(res.data["updatedSubdocs"], json!(["ch1_unlocked.docx"]));
    assert_eq!(
        res.data["skippedLocked"],
        json!(["ch2_locked.docx", "ch3_readonly.docx"])
    );
    assert_eq!(res.data["failedSubdocs"], json!([]));
    assert!(res.data["stylesImported"].as_u64().unwrap_or(0) >= 1);
    assert!(res.data["stylesUpdated"].as_u64().unwrap_or(0) >= 1);

    // Master updated in session & <w:subDoc> links preserved.
    assert_eq!(
        style_color_val(session.package(), "Heading1").as_deref(),
        Some("224466")
    );
    assert!(rocx_store::get_style(session.package(), "BrandAccent").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(session.package()).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("90C226")
    );
    assert_eq!(
        package_pg_sz(session.package()),
        Some(("11906".to_owned(), "16838".to_owned()))
    );
    assert!(package_settings_has_child(
        session.package(),
        "attachedTemplate"
    ));
    assert!(package_settings_has_child(
        session.package(),
        "updateStylesOnOpen"
    ));
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 3);

    // Unlocked ch1 on disk updated with styles, theme, pgSz, attachedTemplate, updateStylesOnOpen.
    let ch1_bytes = std::fs::read(&ch1_path).unwrap();
    let (ch1_pkg, _) = OoxmlPackage::from_bytes(&ch1_bytes, &ResourceLimits::default()).unwrap();
    assert_eq!(
        style_color_val(&ch1_pkg, "Heading1").as_deref(),
        Some("224466")
    );
    assert!(rocx_store::get_style(&ch1_pkg, "BrandAccent").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(&ch1_pkg).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("90C226")
    );
    assert_eq!(
        package_pg_sz(&ch1_pkg),
        Some(("11906".to_owned(), "16838".to_owned()))
    );
    assert!(package_settings_has_child(&ch1_pkg, "attachedTemplate"));
    assert!(package_settings_has_child(&ch1_pkg, "updateStylesOnOpen"));

    // Locked and OS read-only subdocs remain byte-for-byte untouched on disk.
    assert_eq!(std::fs::read(&ch2_path).unwrap(), ch2_orig_bytes);
    assert_eq!(std::fs::read(&ch3_path).unwrap(), ch3_orig_bytes);
}

#[test]
fn master_apply_template_to_all_sync_from_master_does_not_modify_master_or_attach_template() {
    let guard = MasterTestDirGuard::new("sync_from_master");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    write_headed_chapter_docx(&ch1_path, "Chapter 1", &["Chapter body."]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    exec(
        &mut session,
        "design.applyTheme",
        json!({ "theme": "Integral" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.modify",
        json!({
            "styleId": "Heading1",
            "rPr": [{ "local_name": "color", "attributes": { "val": "AA1122" } }]
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.create",
        json!({
            "styleId": "MasterSyncStyle",
            "name": "MasterSyncStyle",
            "kind": "paragraph",
            "rPr": [{ "local_name": "color", "attributes": { "val": "AA1122" } }]
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();

    let rev_before = session.snapshot().revision;
    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({ "attachTemplate": true }),
    )
    .expect("sync from master should succeed");

    assert_eq!(res.data["masterUpdated"], json!(false));
    assert_eq!(res.data["updatedSubdocs"], json!(["ch1.docx"]));
    assert_eq!(session.snapshot().revision, rev_before);
    assert!(!package_settings_has_child(
        session.package(),
        "attachedTemplate"
    ));

    let ch1_bytes = std::fs::read(&ch1_path).unwrap();
    let (ch1_pkg, _) = OoxmlPackage::from_bytes(&ch1_bytes, &ResourceLimits::default()).unwrap();
    assert_eq!(
        style_color_val(&ch1_pkg, "Heading1").as_deref(),
        Some("AA1122")
    );
    assert!(rocx_store::get_style(&ch1_pkg, "MasterSyncStyle").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(&ch1_pkg).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("1CADE4")
    );
    assert!(!package_settings_has_child(&ch1_pkg, "attachedTemplate"));
}

#[test]
fn master_apply_template_to_all_expanded_preserves_subdocs_comments_and_tracked_changes() {
    let guard = MasterTestDirGuard::new("apply_tpl_expanded");
    let dir = guard.path();

    let tpl_path = dir.join("CorpExpanded.dotx");
    let dotx_bytes = build_custom_dotx_bytes("Facet", "336699", "ExpandedAccent", 11906, 16838);
    std::fs::write(&tpl_path, &dotx_bytes).unwrap();

    // Build ch1 with a comment and a tracked insertion (<w:ins>), with track_revisions disabled
    // afterwards so the package remains writable by master commands.
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .unwrap();
        let mut s =
            EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
        exec(
            &mut s,
            "edit.insertText",
            json!({ "text": "Tracked base text" }),
        )
        .unwrap();
        let p_id = super::super::super::outline::find_body_element(s.package())
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("p"))
            .unwrap()
            .id;
        move_caret_to_para(&mut s, p_id, 0);
        exec(&mut s, "comment.create", json!({ "text": "Review note" })).unwrap();
        exec(
            &mut s,
            "review.toggleTrackChanges",
            json!({ "enabled": true }),
        )
        .unwrap();
        move_caret_to_para(&mut s, p_id, 7);
        exec(&mut s, "edit.insertText", json!({ "text": "INSERTED " })).unwrap();
        exec(
            &mut s,
            "review.toggleTrackChanges",
            json!({ "enabled": false }),
        )
        .unwrap();
        std::fs::write(&ch1_path, s.package().to_bytes().unwrap()).unwrap();
    }
    write_headed_chapter_docx(&ch2_path, "Chapter 2", &["Second chapter"]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert!(session.is_master_expanded());

    // Make ch1 dirty in expanded view before applying the template.
    let ch1_para_id = session.master_expansion_state().entries[0].owned_block_ids[0];
    move_caret_to_para(&mut session, ch1_para_id, 0);
    exec(&mut session, "edit.insertText", json!({ "text": "DIRTY " })).unwrap();
    assert!(session.master_expansion_state().entries[0].dirty);

    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({
            "templatePath": tpl_path.to_string_lossy(),
            "updateStylesOnOpen": true,
        }),
    )
    .expect("applyTemplateToAll in expanded mode should succeed");
    assert_eq!(res.data["masterUpdated"], json!(true));
    assert_eq!(res.data["updatedSubdocs"], json!(["ch1.docx", "ch2.docx"]));
    assert!(session.is_master_expanded());
    assert!(session.master_expansion_state().entries[0].dirty);

    // Collapse with saveChanges: true and verify updated template survived in both Master and dirty ch1!
    exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": true }),
    )
    .unwrap();
    assert!(!session.is_master_expanded());
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 2);
    assert_eq!(
        style_color_val(session.package(), "Heading1").as_deref(),
        Some("336699")
    );
    assert!(package_settings_has_child(
        session.package(),
        "attachedTemplate"
    ));

    let ch1_disk_bytes = std::fs::read(&ch1_path).unwrap();
    let (ch1_disk_pkg, _) =
        OoxmlPackage::from_bytes(&ch1_disk_bytes, &ResourceLimits::default()).unwrap();
    assert_eq!(
        style_color_val(&ch1_disk_pkg, "Heading1").as_deref(),
        Some("336699")
    );
    assert!(rocx_store::get_style(&ch1_disk_pkg, "ExpandedAccent").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(&ch1_disk_pkg).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("90C226")
    );
    assert!(package_settings_has_child(
        &ch1_disk_pkg,
        "attachedTemplate"
    ));
    assert!(package_settings_has_child(
        &ch1_disk_pkg,
        "updateStylesOnOpen"
    ));
    let ch1_main_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(ch1_disk_pkg.main_part()).unwrap())
            .unwrap();
    assert!(ch1_main_xml.contains("DIRTY "));
    assert!(ch1_main_xml.contains("<w:ins"));
    assert!(
        ch1_disk_pkg
            .part(&rocx_contracts::PartId::new("word/comments.xml").unwrap())
            .is_some()
    );
}

#[test]
fn master_apply_template_to_all_rejects_sandbox_escapes_bad_params_and_protected_subdocs() {
    let guard = MasterTestDirGuard::new("apply_tpl_errors");
    let dir = guard.path();
    let outside_dir = temp_master_dir("apply_tpl_outside");
    let outside_tpl = outside_dir.join("Outside.dotx");
    let outside_sub = outside_dir.join("outside_sub.docx");
    std::fs::write(
        &outside_tpl,
        build_custom_dotx_bytes("Facet", "224466", "OutsideStyle", 11906, 16838),
    )
    .unwrap();
    write_headed_chapter_docx(&outside_sub, "Outside", &["Untouched"]);
    let outside_sub_orig = std::fs::read(&outside_sub).unwrap();

    let txt_path = dir.join("not_a_template.txt");
    std::fs::write(&txt_path, b"plain text").unwrap();

    let protected_sub = dir.join("protected.docx");
    {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .unwrap();
        let mut s =
            EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
        exec(
            &mut s,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforcement": true }),
        )
        .unwrap();
        std::fs::write(&protected_sub, s.package().to_bytes().unwrap()).unwrap();
    }
    let protected_orig = std::fs::read(&protected_sub).unwrap();

    let tpl_path = dir.join("Valid.dotx");
    std::fs::write(
        &tpl_path,
        build_custom_dotx_bytes("Facet", "224466", "ValidAccent", 11906, 16838),
    )
    .unwrap();

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // Reject when no subdocuments exist.
    assert!(exec(&mut session, "master.applyTemplateToAll", json!({})).is_err());

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": outside_sub.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "missing.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "protected.docx" }),
    )
    .unwrap();

    // Reject unknown key and empty templatePath.
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "bogusKey": true })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "templatePath": "   " })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));

    // Reject out-of-sandbox templatePath.
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "templatePath": outside_tpl.to_string_lossy() })
        )
        .unwrap_err(),
        CommandError::SandboxViolation(_)
    ));

    // Reject non-OOXML templatePath.
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "templatePath": txt_path.to_string_lossy() })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));

    // Valid templatePath reports out-of-sandbox & missing subdocs in failedSubdocs,
    // protected subdoc in skippedLocked, and leaves outside & protected files untouched.
    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({ "templatePath": tpl_path.to_string_lossy() }),
    )
    .unwrap();
    assert_eq!(res.data["updatedSubdocs"], json!([]));
    assert_eq!(res.data["skippedLocked"], json!(["protected.docx"]));
    let failed = res.data["failedSubdocs"].as_array().unwrap();
    assert_eq!(failed.len(), 2);
    assert_eq!(std::fs::read(&outside_sub).unwrap(), outside_sub_orig);
    assert_eq!(std::fs::read(&protected_sub).unwrap(), protected_orig);

    let _ = std::fs::remove_dir_all(&outside_dir);
}
