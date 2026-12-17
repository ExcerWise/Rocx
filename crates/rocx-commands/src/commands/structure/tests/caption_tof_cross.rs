use super::*;

#[test]
fn caption_tof_cross_ref_and_update_all_commands_round_trip() {
    use crate::slots::slot_state;

    let mut session = new_normal_session();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "System Overview" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    )
    .unwrap();

    let cap_res = exec(
        &mut session,
        "insert.caption",
        json!({
            "anchorParagraphId": p0.0,
            "label": "Figure",
            "text": "Architecture",
            "separator": ": ",
            "position": "below"
        }),
    )
    .expect("insert.caption");
    let cap_id = rocx_contracts::NodeId(cap_res.data["captionParagraphId"].as_u64().unwrap());

    let tof_res = exec(
        &mut session,
        "insert.tableOfFigures",
        json!({
            "insertAfterParagraphId": p0.0,
            "label": "Figure",
            "includeLabelAndNumber": true,
            "hyperlink": true
        }),
    )
    .expect("insert.tableOfFigures");
    assert!(tof_res.data["tofId"].as_u64().is_some());

    let targets = exec(
        &mut session,
        "doc.crossReferenceTargets",
        json!({ "targetKind": "caption" }),
    )
    .expect("doc.crossReferenceTargets");
    let list = targets.data["targets"].as_array().expect("targets array");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["paragraphId"], cap_id.0);

    exec(
        &mut session,
        "insert.crossReference",
        json!({
            "targetKind": "caption",
            "paragraphId": cap_id.0,
            "insertAs": "labelAndNumber",
            "hyperlink": true
        }),
    )
    .expect("insert.crossReference");

    let upd = exec(&mut session, "fields.updateAll", json!({})).expect("fields.updateAll");
    assert!(upd.data.get("updatedCount").is_some());
    assert!(slot_state(&session, "insert.caption").enabled);
    assert!(slot_state(&session, "insert.tableOfFigures").enabled);
    assert!(slot_state(&session, "insert.crossReference").enabled);
    assert!(slot_state(&session, "fields.updateAll").enabled);

    // ReadOnly protection rejects mutations while allowing doc.crossReferenceTargets.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    assert!(
        exec(&mut session, "doc.crossReferenceTargets", json!({})).is_ok(),
        "readOnly must still allow doc.crossReferenceTargets"
    );
    for cmd_name in [
        "insert.caption",
        "insert.tableOfFigures",
        "insert.crossReference",
        "fields.updateAll",
    ] {
        let err =
            exec(&mut session, cmd_name, json!({})).expect_err("readOnly must reject mutation");
        assert!(matches!(
            err,
            CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));
    }
}

#[test]
fn cross_reference_all_kinds_update_all_undo_redo_and_rejections() {
    let mut s = new_normal_session();
    let p0 = s.store().body().index().paragraphs()[0];
    exec(&mut s, "edit.insertText", json!({ "text": "Heading One" })).unwrap();
    exec(&mut s, "style.apply", json!({ "styleId": "Heading1" })).unwrap();

    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    let p1 = s.store().body().index().paragraphs()[1];
    exec(&mut s, "edit.insertText", json!({ "text": "List Step" })).unwrap();
    exec(&mut s, "paragraph.listToggle", json!({ "kind": "ordered" })).unwrap();

    exec(&mut s, "insert.footnote", json!({ "text": "Ref note" })).unwrap();
    let fn_targets = exec(
        &mut s,
        "doc.crossReferenceTargets",
        json!({ "targetKind": "footnote" }),
    )
    .unwrap();
    let fn_id = fn_targets.data["targets"][0]["noteId"].as_i64().unwrap();
    exec(
        &mut s,
        "insert.bookmark",
        json!({ "paragraphId": p0.0, "start": 0, "end": 7, "name": "UserBm" }),
    )
    .unwrap();

    let cap = exec(
        &mut s,
        "insert.caption",
        json!({
            "anchorParagraphId": p1.0,
            "label": "Table",
            "text": "Metrics",
            "position": "below",
            "includeChapterNumber": true
        }),
    )
    .unwrap();
    let cap_id = cap.data["captionParagraphId"].as_u64().unwrap();

    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    let refs_pid = s
        .store()
        .body()
        .index()
        .paragraphs()
        .last()
        .copied()
        .unwrap();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        rocx_layout::CaretPosition {
            part_id: s.package().main_part_id().clone(),
            paragraph_id: refs_pid,
            utf16_offset: 0,
        },
    ))
    .unwrap();

    // Test caption labelAndNumber -> produces "Table 1" (not ": Metrics") and creates deterministic _RefLbl bookmark.
    let r_cap_lbl = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "caption", "paragraphId": cap_id, "insertAs": "labelAndNumber", "hyperlink": true }),
        )
        .unwrap();
    assert_eq!(r_cap_lbl.data["bookmarkCreated"], true);
    assert!(
        r_cap_lbl.data["instruction"]
            .as_str()
            .unwrap()
            .contains("REF _RefLbl")
    );

    // Heading full paragraph gets deterministic `_Ref...` (reused on subsequent refs), Bookmark uses `UserBm`.
    let r_hdg = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "heading", "paragraphId": p0.0, "insertAs": "pageNumber", "hyperlink": false }),
        )
        .unwrap();
    assert_eq!(r_hdg.data["bookmarkCreated"], true);
    let hdg_bm = r_hdg.data["bookmark"].as_str().unwrap().to_owned();
    assert_eq!(r_hdg.data["instruction"], format!("PAGEREF {hdg_bm}"));
    let r_pos = exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "heading", "paragraphId": p0.0, "insertAs": "aboveBelow" }),
    )
    .unwrap();
    assert_eq!(r_pos.data["bookmarkCreated"], false);
    assert_eq!(r_pos.data["bookmark"], hdg_bm);
    assert_eq!(r_pos.data["placeholder"], "above");

    let r_bm = exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "bookmark", "bookmark": "UserBm", "insertAs": "text" }),
    )
    .unwrap();
    assert_eq!(r_bm.data["placeholder"], "Heading");

    exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "numberedItem", "paragraphId": p1.0, "insertAs": "text" }),
    )
    .unwrap();
    let r_fn = exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "footnote", "noteId": fn_id, "insertAs": "noteNumber" }),
    )
    .unwrap();
    assert!(
        r_fn.data["instruction"]
            .as_str()
            .unwrap()
            .starts_with("NOTEREF _RefNote")
    );

    // Insert another caption above p0 BEFORE TOF so updateAll has stale TOC/TOF/SEQ/REF/Formula work to refresh.
    exec(
        &mut s,
        "insert.tableOfFigures",
        json!({ "label": "Table", "includeLabelAndNumber": false }),
    )
    .unwrap();
    exec(
            &mut s,
            "insert.caption",
            json!({ "anchorParagraphId": p0.0, "label": "Table", "text": "Early", "position": "above" }),
        )
        .unwrap();
    // Add a header with a PAGE field so updateAll updates Body + Header atomically under HistoryGroup.
    exec(
        &mut s,
        "insert.headerFooter",
        json!({ "action": "create", "kind": "header", "type": "default" }),
    )
    .unwrap();
    exec(
        &mut s,
        "insert.pageField",
        json!({ "kind": "page", "placeholder": "99" }),
    )
    .unwrap();

    // Update all fields in one undo step, then verify undo & redo restore pre/post update state cleanly.
    let before_pkg = s.package().clone();
    let upd = exec(&mut s, "fields.updateAll", json!({})).expect("updateAll");
    assert!(upd.changed);
    assert!(upd.data["updatedCount"].as_u64().unwrap() >= 2);
    let after_pkg = s.package().clone();
    assert_ne!(&before_pkg, &after_pkg);
    s.undo().expect("undo updateAll in 1 step");
    assert_eq!(s.package(), &before_pkg);
    s.redo().expect("redo updateAll in 1 step");
    assert_eq!(s.package(), &after_pkg);

    // Input validation rejections.
    assert!(exec(&mut s, "insert.caption", json!({ "position": "left" })).is_err());
    assert!(
        exec(
            &mut s,
            "insert.caption",
            json!({ "includeChapterLevel": 10 })
        )
        .is_err()
    );
    assert!(exec(&mut s, "insert.caption", json!({ "unknown": 1 })).is_err());
    assert!(exec(&mut s, "insert.tableOfFigures", json!({ "unknown": 1 })).is_err());
    assert!(
        exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "bad" })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "insert.crossReference",
            json!({ "insertAs": "bad" })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "bookmark" })
        )
        .is_err()
    );
    assert!(exec(&mut s, "fields.updateAll", json!({ "extra": true })).is_err());
}

#[test]
fn tof_omit_label_and_number_strips_prefixes_matching_layout_synthesis() {
    use rocx_contracts::NodeId;
    use rocx_store::{TransactionOptions, TreeDocOp};

    // Case 1: Space separator ("Figure 1 Architecture") + case-insensitive label ("figure")
    {
        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
        exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": p0.0,
                "label": "Figure",
                "text": "Architecture",
                "separator": " ",
                "position": "below"
            }),
        )
        .unwrap();
        let tof_res = exec(
            &mut session,
            "insert.tableOfFigures",
            json!({
                "insertAfterParagraphId": p0.0,
                "label": "figure",
                "includeLabelAndNumber": false,
                "hyperlink": false
            }),
        )
        .unwrap();
        let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

        let stored_before =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        let layout = session.ensure_print_layout_arc().unwrap();
        let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
        assert_eq!(synth_glyph_counts, vec!["Architecture".len()]);
        assert_eq!(stored_before, vec!["Architecture\t1".to_owned()]);

        exec(&mut session, "fields.updateAll", json!({})).unwrap();
        let stored_after =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        assert_eq!(stored_after, vec!["Architecture\t1".to_owned()]);
    }

    // Case 2: Dash separator with internal colon ("Figure 1 - A: B") must yield "A: B", not "B"
    {
        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
        exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": p0.0,
                "label": "Figure",
                "text": "A: B",
                "separator": " - ",
                "position": "below"
            }),
        )
        .unwrap();
        let tof_res = exec(
            &mut session,
            "insert.tableOfFigures",
            json!({
                "insertAfterParagraphId": p0.0,
                "label": "Figure",
                "includeLabelAndNumber": false,
                "hyperlink": false
            }),
        )
        .unwrap();
        let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

        let stored_before =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        let layout = session.ensure_print_layout_arc().unwrap();
        let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
        assert_eq!(synth_glyph_counts, vec!["A: B".len()]);
        assert_eq!(stored_before, vec!["A: B\t1".to_owned()]);

        exec(&mut session, "fields.updateAll", json!({})).unwrap();
        let stored_after =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        assert_eq!(stored_after, vec!["A: B\t1".to_owned()]);
    }

    // Case 3: Caption paragraph text has lowercase label ("figure 1 - Topic") while SEQ label is "Figure"
    {
        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
        let cap_res = exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": p0.0,
                "label": "Figure",
                "text": "Topic",
                "separator": " - ",
                "position": "below"
            }),
        )
        .unwrap();
        let cap_id = NodeId(cap_res.data["captionParagraphId"].as_u64().unwrap());
        // Replace leading "Figure" with lowercase "figure" in caption paragraph.
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::DeleteText {
                        paragraph_id: cap_id,
                        start: 0,
                        end: 6,
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: cap_id,
                        offset: 0,
                        text: "figure".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();

        let tof_res = exec(
            &mut session,
            "insert.tableOfFigures",
            json!({
                "insertAfterParagraphId": p0.0,
                "label": "Figure",
                "includeLabelAndNumber": false,
                "hyperlink": false
            }),
        )
        .unwrap();
        let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

        let stored_before =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        let layout = session.ensure_print_layout_arc().unwrap();
        let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
        assert_eq!(synth_glyph_counts, vec!["Topic".len()]);
        assert_eq!(stored_before, vec!["Topic\t1".to_owned()]);
    }
}

#[test]
fn concordance_auto_mark_respects_sandbox_caps_and_marks_atomically() {
    use crate::sandbox::PathSandbox;
    use rocx_contracts::EngineError;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rocx_conc_red_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let allowed_dir = root.join("allowed");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let conc_path = allowed_dir.join("terms.tsv");
    std::fs::write(&conc_path, "# comment\n\nRust\tProgramming:Rust\n").unwrap();
    let outside_path = outside_dir.join("evil.tsv");
    std::fs::write(&outside_path, "Rust\tEvil\n").unwrap();

    let cfg = SessionConfig {
        sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![]),
        ..SessionConfig::default()
    };
    let mut session =
        EditorSession::from_package(OoxmlPackage::new_blank(), None, cfg).expect("session");
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Rust and Rustacean and Rust." }),
    )
    .unwrap();

    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": outside_path.to_string_lossy() })
        ),
        Err(CommandError::SandboxViolation(_))
    ));

    let res = exec(
        &mut session,
        "index.applyConcordance",
        json!({ "path": conc_path.to_string_lossy() }),
    )
    .expect("concordance applied");
    assert_eq!(res.data["markedCount"], json!(2));

    let big_path = allowed_dir.join("huge.tsv");
    std::fs::write(&big_path, vec![b'a'; 1_048_577]).unwrap();
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": big_path.to_string_lossy() })
        ),
        Err(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
    ));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn concordance_auto_mark_rejects_unc_traversal_symlinks_caps_protected_and_skips_fields() {
    use crate::sandbox::PathSandbox;
    use rocx_contracts::EngineError;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rocx_conc_edge_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let allowed_dir = root.join("allowed");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let outside_file = outside_dir.join("secret.tsv");
    std::fs::write(&outside_file, "Rust\tSecret\n").unwrap();

    let make_session = |pkg: OoxmlPackage| {
        let cfg = SessionConfig {
            sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![]),
            ..SessionConfig::default()
        };
        EditorSession::from_package(pkg, None, cfg).expect("session")
    };

    let mut session = make_session(OoxmlPackage::new_blank());

    // UNC path rejected.
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": r"\\server\share\terms.tsv" })
        ),
        Err(CommandError::SandboxViolation(_))
    ));

    // Parent traversal `..` escaping sandbox rejected.
    let trav = allowed_dir.join("..").join("outside").join("secret.tsv");
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": trav.to_string_lossy() })
        ),
        Err(CommandError::SandboxViolation(_))
    ));

    // Symlink escaping sandbox AND in-sandbox leaf symlink rejected when OS supports symlinks.
    let good_conc = allowed_dir.join("terms.tsv");
    std::fs::write(&good_conc, "Alpha\tMainAlpha\nBeta\tMainBeta:SubBeta\n").unwrap();
    let escape_link = allowed_dir.join("escape_link.tsv");
    let leaf_link = allowed_dir.join("leaf_link.tsv");
    #[cfg(unix)]
    let linked_escape = std::os::unix::fs::symlink(&outside_file, &escape_link).is_ok();
    #[cfg(windows)]
    let linked_escape = std::os::windows::fs::symlink_file(&outside_file, &escape_link).is_ok();
    if linked_escape {
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": escape_link.to_string_lossy() })
            ),
            Err(CommandError::SandboxViolation(_))
        ));
    }
    #[cfg(unix)]
    let linked_leaf = std::os::unix::fs::symlink(&good_conc, &leaf_link).is_ok();
    #[cfg(windows)]
    let linked_leaf = std::os::windows::fs::symlink_file(&good_conc, &leaf_link).is_ok();
    if linked_leaf {
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": leaf_link.to_string_lossy() })
            ),
            Err(CommandError::SandboxViolation(_))
        ));
    }

    // Exact 2_000 rule cap succeeds, while 2_001 fails with ResourceLimitExceeded.
    let mut ok_2000 = String::new();
    for i in 0..2_000 {
        ok_2000.push_str(&format!("Term{i}\tEntry{i}\n"));
    }
    let max_ok_path = allowed_dir.join("rules2000.tsv");
    std::fs::write(&max_ok_path, ok_2000.as_bytes()).unwrap();
    let over_path = allowed_dir.join("rules2001.tsv");
    let mut bad_2001 = ok_2000;
    bad_2001.push_str("Term2000\tEntry2000\n");
    std::fs::write(&over_path, bad_2001.as_bytes()).unwrap();
    assert!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": max_ok_path.to_string_lossy() })
        )
        .is_ok()
    );
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": over_path.to_string_lossy() })
        ),
        Err(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
    ));

    // Body skipping: XE, TOC, INDEX, REF field, hyperlink, locked SDT, delText, vanish, and duplicate offset XE.
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p>
                        <w:r><w:t>Alpha</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> XE "MainAlpha" </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:t xml:space="preserve"> and Beta plus </w:t></w:r>
                        <w:hyperlink w:anchor="bm"><w:r><w:t>Alpha</w:t></w:r></w:hyperlink>
                        <w:r><w:rPr><w:vanish/></w:rPr><w:t>Alpha</w:t></w:r>
                        <w:del w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>Alpha</w:delText></w:r></w:del>
                    </w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="2"/><w:lock w:val="contentLocked"/></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="3"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c "2" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Alpha 1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let pkg_from_xml = |doc_xml: &str| {
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    };
    let pkg = pkg_from_xml(&xml);
    let mut skip_session = make_session(pkg);
    let pre_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
    )
    .unwrap();

    // Only "Beta" in editable paragraph 0 should be marked (Alpha already has MainAlpha at offset 5, and other Alphas are hyperlink/vanish/del/locked/INDEX).
    let conc_res = exec(
        &mut skip_session,
        "index.applyConcordance",
        json!({ "path": good_conc.to_string_lossy() }),
    )
    .expect("concordance on mixed doc");
    assert_eq!(conc_res.data["markedCount"], json!(1));

    // Atomic single-transaction undo & redo.
    skip_session.undo().unwrap();
    let after_undo_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert_eq!(after_undo_xml, pre_xml);
    skip_session.redo().unwrap();
    let post_redo_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(post_redo_xml.contains("MainBeta:SubBeta"));

    // markAll single-transaction undo & redo (trailing space separates from "Alpha").
    exec(
        &mut skip_session,
        "edit.insertText",
        json!({ "text": "Gamma Gamma " }),
    )
    .unwrap();
    let ma = exec(
        &mut skip_session,
        "insert.markIndexEntry",
        json!({ "mainEntry": "Gamma", "markAll": true }),
    )
    .expect("markAll");
    assert_eq!(ma.data["markedCount"], json!(2));
    skip_session.undo().unwrap();

    // ReadOnly document protection blocks all Index/TC/XE/Concordance mutations before disk read.
    exec(
        &mut skip_session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    for (cmd, params) in [
        (
            "index.applyConcordance",
            json!({ "path": good_conc.to_string_lossy() }),
        ),
        ("insert.markIndexEntry", json!({ "mainEntry": "Blocked" })),
        (
            "insert.markTcEntry",
            json!({ "text": "Blocked", "level": 1 }),
        ),
        ("insert.index", json!({ "columns": 2 })),
    ] {
        let err = exec(&mut skip_session, cmd, params)
            .expect_err("ReadOnly must reject Index/TC/XE commands");
        assert!(
            matches!(
                err,
                CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
            ),
            "unexpected error for {cmd}: {err:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}
