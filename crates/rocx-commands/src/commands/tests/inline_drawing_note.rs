use super::*;

#[test]
fn inline_drawing_and_note_reference_preserve_utf16_formatting_offsets() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(&mut session, "edit.insertText", json!({ "text": "A" })).unwrap();

    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    exec(
        &mut session,
        "image.insert",
        json!({ "bytesBase64": png_b64, "contentType": "image/png" }),
    )
    .unwrap();
    // Advance caret past A (1) + inline Drawing (1) = offset 2.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "B" })).unwrap();

    let sel_b = DocumentSelection::new(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 2,
        },
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 3,
        },
    )
    .unwrap();
    session.set_selection(sel_b.clone()).unwrap();
    exec(&mut session, "text.bold", json!({})).unwrap();
    assert!(session.can_execute(&cmd("text.bold")).active);

    // Copy formatting from "B" (offset 2..3) and apply to "A" (offset 0..1).
    exec(&mut session, "edit.formatPainterToggle", json!({})).unwrap();
    let sel_a = DocumentSelection::new(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 0,
        },
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 1,
        },
    )
    .unwrap();
    session.set_selection(sel_a).unwrap();
    assert!(!session.can_execute(&cmd("text.bold")).active);
    exec(&mut session, "edit.formatPainterApply", json!({})).unwrap();
    assert!(session.can_execute(&cmd("text.bold")).active);

    // Insert a footnote reference atom at offset 3 and "C" at offset 4..5.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 3,
            },
        ))
        .unwrap();
    exec(&mut session, "insert.footnote", json!({ "text": "Ref" })).unwrap();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 4,
            },
        ))
        .unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "C" })).unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    exec(&mut session, "text.italic", json!({})).unwrap();
    assert!(session.can_execute(&cmd("text.italic")).active);
    session.set_selection(sel_b).unwrap();
    assert!(!session.can_execute(&cmd("text.italic")).active);

    // Paragraph containing <w:softHyphen/> counts softHyphen as 1 UTF-16 unit cleanly.
    let mut sh_session = build_session_with_body_xml(
        r#"<w:p><w:r><w:t>A</w:t><w:softHyphen/></w:r><w:r><w:t>B</w:t></w:r></w:p>"#,
        "",
    );
    let sh_part = sh_session.package().main_part_id().clone();
    let sh_p0 = sh_session.store().body().index().paragraphs()[0];
    sh_session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: sh_part.clone(),
                    paragraph_id: sh_p0,
                    utf16_offset: 2,
                },
                CaretPosition {
                    part_id: sh_part.clone(),
                    paragraph_id: sh_p0,
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
    exec(&mut sh_session, "text.bold", json!({})).unwrap();
    assert!(sh_session.can_execute(&cmd("text.bold")).active);
    sh_session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: sh_part.clone(),
                    paragraph_id: sh_p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: sh_part,
                    paragraph_id: sh_p0,
                    utf16_offset: 1,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert!(!sh_session.can_execute(&cmd("text.bold")).active);
}

#[test]
fn mutation_rollback_restores_proof_dictionaries_and_painter_skips_empty_numpr() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut session,
        "proof.addCustomWord",
        json!({ "word": "KeepCustom" }),
    )
    .unwrap();
    exec(
        &mut session,
        "proof.ignoreWord",
        json!({ "word": "KeepIgnore" }),
    )
    .unwrap();

    let _ = session.run_protected_mutation(cmd("test.err"), |s| {
        s.proof_mut().add_custom_word("DropErr");
        s.proof_mut().ignore_word("DropErrIgnore");
        Err(CommandError::BadRequest("simulated error".to_owned()))
    });
    assert!(!session.proof().custom_dictionary().contains("droperr"));
    assert!(!session.proof().ignored_words().contains("droperrignore"));

    let _ = session.run_protected_mutation(cmd("test.panic"), |s| {
        s.proof_mut().add_custom_word("DropPanic");
        s.proof_mut().ignore_word("DropPanicIgnore");
        panic!("simulated proof panic");
    });
    assert!(session.proof().custom_dictionary().contains("keepcustom"));
    assert!(session.proof().ignored_words().contains("keepignore"));
    assert!(!session.proof().custom_dictionary().contains("droppanic"));
    assert!(!session.proof().ignored_words().contains("droppanicignore"));

    // Format painter on a bulleted paragraph must not copy numPr or write empty <w:numPr/>.
    exec(&mut session, "edit.insertText", json!({ "text": "One" })).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(
        &mut session,
        "paragraph.listToggle",
        json!({ "kind": "bullet" }),
    )
    .unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut session, "paragraph.listToggle", json!({})).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Two" })).unwrap();
    let p1 = session.store().body().index().paragraphs()[1];

    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
    exec(&mut session, "text.bold", json!({})).unwrap();
    exec(&mut session, "edit.formatPainterToggle", json!({})).unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p1,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p1,
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
    exec(&mut session, "edit.formatPainterApply", json!({})).unwrap();
    assert!(session.can_execute(&cmd("text.bold")).active);
    let p1_elem = rocx_store::ops::find_element_in_part(session.package().main_part(), p1).unwrap();
    let ppr = p1_elem
        .children
        .iter()
        .filter_map(|c| match c {
            rocx_store::OoxmlNode::Element(el) if el.local_name.as_ref() == "pPr" => Some(el),
            _ => None,
        })
        .next();
    if let Some(ppr) = ppr {
        assert!(
                !ppr.children
                    .iter()
                    .any(|c| matches!(c, rocx_store::OoxmlNode::Element(el) if matches!(el.local_name.as_ref(), "numPr" | "tabs"))),
                "format painter must not synthesize numPr or tabs onto target paragraph"
            );
    }
}

#[test]
fn image_anchor_alignment_and_bounded_u32_validation() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let anchor_ok = exec(
        &mut session,
        "image.insert",
        json!({
            "bytesBase64": png_b64,
            "contentType": "image/png",
            "anchor": { "alignH": "right", "alignV": "bottom", "mode": "square" }
        }),
    )
    .unwrap();
    assert!(anchor_ok.changed);

    let anchor_bad = exec(
        &mut session,
        "image.insert",
        json!({
            "bytesBase64": png_b64,
            "contentType": "image/png",
            "anchor": { "alignH": "diagonal", "mode": "square" }
        }),
    )
    .expect_err("invalid alignH rejected");
    assert_eq!(
        anchor_bad.control_error_code(),
        ControlErrorCode::BadRequest
    );

    let neg_sz = exec(
        &mut session,
        "paragraph.borders",
        json!({
            "edges": [{ "edge": "bottom", "val": "single", "sizeEighthsPt": -1 }]
        }),
    )
    .expect_err("negative u32 border size rejected");
    assert_eq!(neg_sz.control_error_code(), ControlErrorCode::BadRequest);

    let tbl = exec(
        &mut session,
        "table.insert",
        json!({ "rows": 1, "cols": 1 }),
    )
    .unwrap();
    let overflow_sz = exec(
        &mut session,
        "table.cellBorders",
        json!({
            "cellIds": tbl.data["cellIds"],
            "borders": [{ "edge": "top", "val": "single", "sizeEighthsPt": 4_294_967_296_u64 }]
        }),
    )
    .expect_err("u32 overflow border size rejected");
    assert_eq!(
        overflow_sz.control_error_code(),
        ControlErrorCode::BadRequest
    );
}

#[test]
fn clipboard_and_search_commands_copy_cut_paste_find_replace_and_word_count() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    // Collapsed caret disables edit.copy / edit.cut, enables doc.find / doc.wordCount / edit.paste.
    assert!(!session.can_execute(&cmd("edit.copy")).enabled);
    assert!(!session.can_execute(&cmd("edit.cut")).enabled);
    assert!(session.can_execute(&cmd("edit.paste")).enabled);
    assert!(session.can_execute(&cmd("doc.find")).enabled);
    assert!(session.can_execute(&cmd("doc.wordCount")).enabled);

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "alpha beta alpha" }),
    )
    .unwrap();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 10,
                },
            )
            .unwrap(),
        )
        .unwrap();
    exec(&mut session, "text.bold", json!({ "value": true })).unwrap();
    assert!(session.can_execute(&cmd("edit.copy")).enabled);
    assert!(session.can_execute(&cmd("edit.cut")).enabled);

    let copied = exec(&mut session, "edit.copy", json!({})).unwrap();
    assert!(!copied.changed);
    assert_eq!(copied.data["plainText"], "beta");
    assert!(session.last_clipboard().is_some());

    let cut = exec(&mut session, "edit.cut", json!({})).unwrap();
    assert!(cut.changed);
    assert_eq!(para_text(&session, p0), "alpha  alpha");

    let pasted = exec(&mut session, "edit.paste", json!({})).unwrap();
    assert!(pasted.changed);
    assert_eq!(para_text(&session, p0), "alpha beta alpha");

    // doc.find + doc.replace + doc.replaceAll + doc.wordCount.
    let found = exec(&mut session, "doc.find", json!({ "query": "alpha" })).unwrap();
    assert_eq!(found.data["totalMatches"], 2);
    let replaced = exec(
        &mut session,
        "doc.replace",
        json!({ "query": "alpha", "replacement": "omega" }),
    )
    .unwrap();
    assert_eq!(replaced.data["replaced"], true);

    let all = exec(
        &mut session,
        "doc.replaceAll",
        json!({ "query": "omega", "replacement": "zeta" }),
    )
    .unwrap();
    assert_eq!(all.data["replacedCount"], 1);
    assert!(session.undo().is_some());

    let wc = exec(&mut session, "doc.wordCount", json!({})).unwrap();
    assert_eq!(wc.data["words"], 3);
}

#[test]
fn clipboard_and_search_commands_honor_tracking_readonly_and_locked_sdt() {
    let mut tracked = build_session_with_body_xml(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        "<w:trackRevisions/>",
    );
    assert!(tracked.can_execute(&cmd("edit.paste")).enabled);
    assert!(tracked.can_execute(&cmd("doc.replace")).enabled);
    assert!(tracked.can_execute(&cmd("doc.replaceAll")).enabled);
    assert_eq!(
        tracked.can_execute(&cmd("table.insert")).reason_key,
        Some("disabledReason.trackedOnly")
    );
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let err_png = exec(&mut tracked, "edit.paste", json!({ "pngBase64": png_b64 }))
        .expect_err("image paste must reject under trackRevisions");
    assert_eq!(
        err_png.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );

    let ro = build_session_with_body_xml(
        "<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>",
        "<w:documentProtection w:edit=\"readOnly\" w:enforcement=\"1\"/>",
    );
    assert_protected_clipboard_search(ro, "disabledReason.viewing");

    let locked = build_session_with_body_xml(
        "<w:sdt><w:sdtPr><w:lock w:val=\"contentLocked\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>",
        "",
    );
    assert_protected_clipboard_search(locked, "disabledReason.contentLocked");
}

#[test]
fn image_position_and_resize_with_position_commit_atomically() {
    let mut session = build_session_with_body_xml("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", "");
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = exec(
        &mut session,
        "image.insert",
        json!({
            "bytesBase64": png_b64,
            "contentType": "image/png",
            "widthEmu": 914_400,
            "heightEmu": 914_400,
            "anchor": {
                "mode": "square",
                "relativeFromH": "page",
                "offsetXEmu": 914_400,
                "relativeFromV": "page",
                "offsetYEmu": 914_400
            }
        }),
    )
    .unwrap();
    let drawing_id = img.data["drawingId"].as_u64().unwrap();
    exec(
        &mut session,
        "image.position",
        json!({
            "drawingId": drawing_id,
            "relativeFromH": "page",
            "offsetXEmu": 1_828_800,
            "relativeFromV": "page",
            "offsetYEmu": 2_743_200
        }),
    )
    .unwrap();
    let layout_after_pos = session.ensure_layout().unwrap();
    let d_after_pos = layout_after_pos.pages[0]
        .floating_anchors
        .iter()
        .find(|d| d.node_id.0 == drawing_id)
        .expect("floating drawing laid out");
    assert!((d_after_pos.rect.x0 - 144.0).abs() < 0.5);
    assert!((d_after_pos.rect.y0 - 216.0).abs() < 0.5);

    exec(
        &mut session,
        "image.resize",
        json!({
            "drawingId": drawing_id,
            "widthEmu": 2_743_200,
            "heightEmu": 1_828_800,
            "position": {
                "relativeFromH": "page",
                "offsetXEmu": 457_200,
                "relativeFromV": "page",
                "offsetYEmu": 914_400
            }
        }),
    )
    .unwrap();
    let layout_after_resize = session.ensure_layout().unwrap();
    let d_after_resize = layout_after_resize.pages[0]
        .floating_anchors
        .iter()
        .find(|d| d.node_id.0 == drawing_id)
        .unwrap();
    assert!((d_after_resize.rect.x0 - 36.0).abs() < 0.5);
    assert!((d_after_resize.rect.y0 - 72.0).abs() < 0.5);
    assert!((d_after_resize.rect.width() - 216.0).abs() < 0.5);
    assert!((d_after_resize.rect.height() - 144.0).abs() < 0.5);

    // Single undo reverts both resize and position atomically.
    exec(&mut session, "edit.undo", json!({})).unwrap();
    let layout_reverted = session.ensure_layout().unwrap();
    let d_reverted = layout_reverted.pages[0]
        .floating_anchors
        .iter()
        .find(|d| d.node_id.0 == drawing_id)
        .unwrap();
    assert!((d_reverted.rect.x0 - 144.0).abs() < 0.5);
    assert!((d_reverted.rect.y0 - 216.0).abs() < 0.5);
    assert!((d_reverted.rect.width() - 72.0).abs() < 0.5);
    assert!((d_reverted.rect.height() - 72.0).abs() < 0.5);
}

#[test]
fn ime_and_image_position_enforce_readonly_tracked_and_locked_sdt() {
    let mut tracked = build_session_with_body_xml(
        "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
        "<w:trackRevisions/>",
    );
    assert!(tracked.can_execute(&cmd("ime.start")).enabled);
    exec(&mut tracked, "ime.start", json!({})).unwrap();
    exec(
        &mut tracked,
        "ime.update",
        json!({ "text": "に", "cursorUtf16": 1 }),
    )
    .unwrap();
    assert!(tracked.ime().is_active());
    exec(&mut tracked, "ime.commit", json!({ "text": "日" })).unwrap();
    assert!(!tracked.ime().is_active());
    let p0 = tracked.store().body().index().paragraphs()[0];
    let para = rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
    assert_eq!(rocx_store::project_final_paragraph_text(para), "日Hello");
    let inv = rocx_review::RevisionInventory::scan(tracked.package()).unwrap();
    assert!(
        inv.groups
            .iter()
            .any(|g| g.primary_kind == rocx_contracts::RevisionKind::Insertion)
    );
    exec(&mut tracked, "edit.undo", json!({})).unwrap();
    let para_undone =
        rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(para_undone),
        "Hello"
    );
    assert_eq!(
        exec(
            &mut tracked,
            "image.position",
            json!({ "drawingId": 1, "relativeFromH": "page", "offsetXEmu": 0 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );

    let mut ro = build_session_with_body_xml(
        "<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>",
        "<w:documentProtection w:edit=\"readOnly\" w:enforcement=\"1\"/>",
    );
    assert_eq!(
        ro.can_execute(&cmd("ime.start")).reason_key,
        Some("disabledReason.viewing")
    );
    assert_eq!(
        exec(&mut ro, "ime.start", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );
    assert!(!ro.ime().is_active());
    assert_eq!(
        exec(
            &mut ro,
            "image.position",
            json!({ "drawingId": 1, "relativeFromH": "page", "offsetXEmu": 0 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );

    let mut locked = build_session_with_body_xml(
        "<w:sdt><w:sdtPr><w:lock w:val=\"contentLocked\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>",
        "",
    );
    assert_eq!(
        locked.can_execute(&cmd("ime.start")).reason_key,
        Some("disabledReason.contentLocked")
    );
    assert_eq!(
        exec(&mut locked, "ime.start", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );
    assert!(!locked.ime().is_active());
    assert_eq!(
        exec(&mut locked, "edit.insertText", json!({ "text": "" }))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );

    // Drawing inside a contentLocked SDT cannot be positioned even with explicit drawingId.
    let mut sdt_img = build_session_with_body_xml("<w:p><w:r><w:t>X</w:t></w:r></w:p>", "");
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = exec(
        &mut sdt_img,
        "image.insert",
        json!({
            "bytesBase64": png_b64,
            "contentType": "image/png",
            "widthEmu": 914_400,
            "heightEmu": 914_400,
            "anchor": {
                "mode": "square",
                "relativeFromH": "page",
                "offsetXEmu": 914_400,
                "relativeFromV": "page",
                "offsetYEmu": 914_400
            }
        }),
    )
    .unwrap();
    let _ = img.data["drawingId"].as_u64().unwrap();
    exec(&mut sdt_img, "edit.selectAll", json!({})).unwrap();
    exec(
        &mut sdt_img,
        "insert.contentControl",
        json!({ "kind": "richText", "inline": true, "lock": "contentLocked" }),
    )
    .unwrap();
    fn first_drawing_in_elem(elem: &rocx_store::OoxmlElement) -> Option<rocx_contracts::NodeId> {
        if elem.kind == rocx_store::NodeKind::Drawing {
            return Some(elem.id);
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && let Some(found) = first_drawing_in_elem(ce)
            {
                return Some(found);
            }
        }
        None
    }
    let locked_drawing_id = first_drawing_in_elem(
        &super::super::story_part(sdt_img.package(), &StoryScope::Body)
            .expect("body part")
            .root,
    )
    .expect("drawing inside locked SDT");
    assert_eq!(
        exec(
            &mut sdt_img,
            "image.position",
            json!({ "drawingId": locked_drawing_id.0, "relativeFromH": "page", "offsetXEmu": 0 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );
}
