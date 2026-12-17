use super::*;

#[test]
fn click_in_header_switches_story_scope_cleanly() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.headerFooter").unwrap(),
            json!({ "kind": "header", "type": "default" }),
        ))
        .unwrap();
    let main_id = session.package().main_part_id().clone();
    let header_rel_id = session
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .find(|r| r.rel_type == rocx_store::REL_TYPE_HEADER)
        .expect("header relationship")
        .id
        .clone();
    let header_story = rocx_store::StoryScope::HeaderFooter {
        rel_id: header_rel_id,
    };
    session
        .set_story_and_collapse(header_story.clone())
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Header Text" }),
        ))
        .unwrap();
    session
        .set_story_and_collapse(rocx_store::StoryScope::Body)
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let header_box = &layout.pages[0].headers[0];
    let pt = (
        header_box.rect.x0 + 8.0,
        (header_box.rect.y0 + header_box.rect.y1) * 0.5,
    );

    assert!(super::super::hit_test_and_select_at_page_point(
        &mut session,
        0,
        pt,
        false
    ));
    assert_eq!(session.selection().story(), &header_story);

    let body_para_box = match &layout.pages[0].columns[0].blocks[0] {
        BlockBox::Paragraph(p) => p,
        BlockBox::Table(_) | BlockBox::SubDocument(_) => panic!("expected body paragraph"),
    };
    let body_pt = (
        body_para_box.content_rect.x0 + 4.0,
        body_para_box.content_rect.y0 + 4.0,
    );
    assert!(super::super::hit_test_and_select_at_page_point(
        &mut session,
        0,
        body_pt,
        false
    ));
    assert_eq!(session.selection().story(), &rocx_store::StoryScope::Body);
}

#[test]
fn drawing_resize_crop_rotate_and_anchor_handles_emit_commands_cleanly() {
    let mut img = image::RgbaImage::new(4, 4);
    for px_mut in img.pixels_mut() {
        *px_mut = image::Rgba([0, 128, 255, 255]);
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytes": png_bytes,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": {
                    "mode": "square",
                    "relativeH": "column",
                    "relativeV": "paragraph",
                    "offsetHEmu": 0,
                    "offsetVEmu": 0
                }
            }),
        ))
        .unwrap();
    let drawing_id = NodeId(out.data["drawingId"].as_u64().unwrap());
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let (_page_idx, rect, is_floating) =
        super::super::selected_drawing_rect(&layout, drawing_id).expect("drawing in layout");
    assert!(is_floating);

    assert_eq!(
        super::super::hit_test_drawing_handle(rect, is_floating, (rect.x1, rect.y1), 1.0),
        Some(super::super::DrawingHandleKind::BottomRight)
    );
    assert_eq!(
        super::super::hit_test_drawing_handle(
            rect,
            is_floating,
            ((rect.x0 + rect.x1) * 0.5, rect.y0 - 18.0),
            1.0
        ),
        Some(super::super::DrawingHandleKind::Rotate)
    );

    let preview = super::super::preview_drawing_drag(
        rect,
        super::super::DrawingHandleKind::BottomRight,
        (36.0, 18.0),
    );
    assert!((preview.width() - (rect.width() + 36.0)).abs() < 0.01);
    assert!((preview.height() - (rect.height() + 18.0)).abs() < 0.01);

    assert!(
        super::super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::super::DrawingHandleKind::BottomRight,
            rect,
            (36.0, 18.0),
        )
        .unwrap()
    );
    let _ = session.ensure_layout().unwrap();
    let layout_after_resize = session.cached_layout().unwrap().clone();
    let (_p_res, rect_after_resize, _) =
        super::super::selected_drawing_rect(&layout_after_resize, drawing_id).unwrap();
    assert!(
        super::super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::super::DrawingHandleKind::Rotate,
            rect_after_resize,
            (20.0, 0.0),
        )
        .unwrap()
    );
    assert!(
        super::super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::super::DrawingHandleKind::CropLeft,
            rect_after_resize,
            (14.4, 0.0),
        )
        .unwrap()
    );
    assert!(
        super::super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::super::DrawingHandleKind::Anchor,
            rect_after_resize,
            (24.0, 36.0),
        )
        .unwrap()
    );

    let _ = session.ensure_layout().unwrap();
    let layout2 = session.cached_layout().unwrap().clone();
    let (_p2, rect2, _) = super::super::selected_drawing_rect(&layout2, drawing_id).unwrap();
    assert!(rect2.width() > rect.width() + 20.0);
}

#[test]
fn ctrl_click_hyperlink_sanitizes_urls_and_handles_internal_bookmarks() {
    assert_eq!(
        super::super::resolve_safe_click_link("https://example.com/docs"),
        Some(super::super::SafeClickLink::ExternalUrl(
            "https://example.com/docs".to_owned()
        ))
    );
    assert_eq!(
        super::super::resolve_safe_click_link("mailto:test@example.com"),
        Some(super::super::SafeClickLink::ExternalUrl(
            "mailto:test@example.com".to_owned()
        ))
    );
    assert_eq!(
        super::super::resolve_safe_click_link("javascript:alert(1)"),
        None
    );
    assert_eq!(
        super::super::resolve_safe_click_link("ftp://example.com/file"),
        None
    );
    assert_eq!(
        super::super::resolve_safe_click_link("#TargetSection"),
        Some(super::super::SafeClickLink::InternalBookmark(
            "TargetSection".to_owned()
        ))
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Jump " }),
        ))
        .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.store().body().target_part_id().clone();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "TargetAnchor" }),
        ))
        .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.bookmark").unwrap(),
            json!({ "name": "sec2", "paragraphId": p1.0, "start": 0, "end": 6 }),
        ))
        .unwrap();

    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.hyperlink").unwrap(),
            json!({ "anchor": "sec2" }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let line0 = match &layout.pages[0].columns[0].blocks[0] {
        BlockBox::Paragraph(p) => &p.lines[0],
        BlockBox::Table(_) | BlockBox::SubDocument(_) => panic!("expected para"),
    };
    let run0 = &line0.runs[0];
    let link_pt = (run0.x_pt + 2.0, run0.baseline_y_pt - 2.0);
    let clicked = super::super::click_link_at_page_point(&mut session, 0, link_pt);
    assert_eq!(
        clicked,
        Some(super::super::SafeClickLink::InternalBookmark(
            "sec2".to_owned()
        ))
    );
    assert_eq!(session.selection().focus().paragraph_id, p1);
}

#[test]
fn context_menu_snapshot_includes_proofing_suggestions_custom_word_and_table_actions() {
    let dir = std::env::temp_dir().join(format!("rocx-ctx-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 1, "cols": 1 }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "tthe" }),
        ))
        .unwrap();

    let snap = super::super::build_context_menu_snapshot(&mut session);
    assert!(snap.in_table);
    assert_eq!(snap.spelling_word.as_deref(), Some("tthe"));
    assert!(!snap.suggestions.is_empty());

    let saved_word = crate::profile::add_and_save_custom_word(&profile, "tthe", &mut session)
        .expect("custom word persisted");
    assert_eq!(saved_word, "tthe");
    let dict_disk = std::fs::read_to_string(profile.custom_dictionary_path()).unwrap();
    assert!(dict_disk.contains("tthe"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn on_key_down_defers_printable_text_to_input_handler_and_gates_accepts_text_input() {
    let plain_a = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers::default(),
        key: "a".to_owned(),
        key_char: Some("a".to_owned()),
    };
    assert_eq!(
        super::super::classify_canvas_keydown(&plain_a, rocx_commands::KeyPlatform::Windows, false,),
        super::super::CanvasKeyDownHandling::LetInputHandlerDeliver
    );

    let alt_gr_e = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            control: true,
            alt: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "e".to_owned(),
        key_char: Some("€".to_owned()),
    };
    assert_eq!(
        super::super::classify_canvas_keydown(
            &alt_gr_e,
            rocx_commands::KeyPlatform::Windows,
            false,
        ),
        super::super::CanvasKeyDownHandling::LetInputHandlerDeliver
    );

    let ctrl_b = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            control: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "b".to_owned(),
        key_char: None,
    };
    assert!(matches!(
        super::super::classify_canvas_keydown(&ctrl_b, rocx_commands::KeyPlatform::Windows, false,),
        super::super::CanvasKeyDownHandling::Handle(crate::keymap_bridge::KeyDispatch::Shortcut(_))
    ));

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(super::super::canvas_accepts_text_input(&session));

    let tracked = build_canvas_test_session_xml(
        "<w:p><w:r><w:t>Tracked</w:t></w:r></w:p>",
        "<w:trackRevisions/>",
    );
    assert!(super::super::canvas_accepts_text_input(&tracked));

    let tracked_prot = build_canvas_test_session_xml(
        "<w:p><w:r><w:t>TrackedProt</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    assert!(super::super::canvas_accepts_text_input(&tracked_prot));

    for blocked in ["readOnly", "comments", "forms"] {
        let prot = build_canvas_test_session_xml(
            "<w:p><w:r><w:t>Blocked</w:t></w:r></w:p>",
            &format!(r#"<w:documentProtection w:edit="{blocked}" w:enforcement="1"/>"#),
        );
        assert!(
            !super::super::canvas_accepts_text_input(&prot),
            "{blocked} protection must disable canvas text/IME input"
        );
    }

    let mut forms_mixed = build_canvas_test_session_xml(
        r#"<w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>LockedSec</w:t></w:r></w:p>
               <w:p><w:r><w:t>OpenFormSec</w:t></w:r></w:p>
               <w:sectPr><w:formProt w:val="0"/></w:sectPr>"#,
        r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#,
    );
    assert!(!super::super::canvas_accepts_text_input(&forms_mixed));
    let forms_paras = forms_mixed.store().body().index().paragraphs().to_vec();
    let forms_part = forms_mixed.package().main_part_id().clone();
    forms_mixed
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: forms_part,
                paragraph_id: forms_paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(super::super::canvas_accepts_text_input(&forms_mixed));

    let locked = build_canvas_test_session_xml(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        "",
    );
    assert!(!super::super::canvas_accepts_text_input(&locked));
}

#[test]
fn shared_context_menu_snapshot_reflects_post_render_right_click_updates() {
    let cell = std::rc::Rc::new(std::cell::RefCell::new(
        super::super::CanvasContextMenuSnapshot::default(),
    ));
    let deferred_reader = std::rc::Rc::clone(&cell);
    assert!(deferred_reader.borrow().spelling_word.is_none());

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "tthe" }),
        ))
        .unwrap();
    *cell.borrow_mut() = super::super::build_context_menu_snapshot(&mut session);

    let observed = deferred_reader.borrow().clone();
    assert_eq!(observed.spelling_word.as_deref(), Some("tthe"));
    assert!(!observed.suggestions.is_empty());
}

#[test]
fn alt_shift_x_o_and_f9_dispatch_across_selection_collapsed_explicit_and_readonly() {
    use crate::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
    use crate::state::ActiveDialog;

    let alt_shift = gpui_kit::Modifiers {
        alt: true,
        shift: true,
        ..gpui_kit::Modifiers::default()
    };
    let _ = assert_alt_shift_f9_route(
        alt_shift,
        "x",
        super::super::CanvasShortcutRoute::ActivateSlot("insert.markIndexEntry"),
    );
    let _ = assert_alt_shift_f9_route(
        alt_shift,
        "o",
        super::super::CanvasShortcutRoute::ActivateSlot("insert.markTcEntry"),
    );
    let f9_req = assert_alt_shift_f9_route(
        gpui_kit::Modifiers::default(),
        "f9",
        super::super::CanvasShortcutRoute::RunCommand,
    );

    // Explicit params must preserve direct command execution instead of opening dialogs.
    let explicit_xe = CommandRequest::new(
        CommandId::new("insert.markIndexEntry").unwrap(),
        json!({ "mainEntry": "Alpha" }),
    );
    let explicit_tc = CommandRequest::new(
        CommandId::new("insert.markTcEntry").unwrap(),
        json!({ "text": "Chapter One", "level": 2, "identifier": "C" }),
    );
    assert_eq!(
        super::super::classify_canvas_shortcut_route(&explicit_xe),
        super::super::CanvasShortcutRoute::RunCommand
    );
    assert_eq!(
        super::super::classify_canvas_shortcut_route(&explicit_tc),
        super::super::CanvasShortcutRoute::RunCommand
    );
    let check_doc = CommandRequest::new(CommandId::new("proof.checkDocument").unwrap(), json!({}));
    let thesaurus =
        CommandRequest::new(CommandId::new("proof.thesaurusLookup").unwrap(), json!({}));
    let thesaurus_word = CommandRequest::new(
        CommandId::new("proof.thesaurusLookup").unwrap(),
        json!({ "word": "happy" }),
    );
    assert_eq!(
        super::super::classify_canvas_shortcut_route(&check_doc),
        super::super::CanvasShortcutRoute::ActivateSlot("tools.spelling")
    );
    assert_eq!(
        super::super::classify_canvas_shortcut_route(&thesaurus),
        super::super::CanvasShortcutRoute::ActivateSlot("tools.thesaurus")
    );
    assert_eq!(
        super::super::classify_canvas_shortcut_route(&thesaurus_word),
        super::super::CanvasShortcutRoute::RunCommand
    );

    // Collapsed caret: Alt+Shift+X and Alt+Shift+O open their respective dialogs cleanly.
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Selected Heading" }),
        ))
        .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-m17-shortcut-dispatch")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut cb = NoopChromeCallbacks;

    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.markIndexEntry", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.markIndexEntry",
            dialog: ActiveDialog::MarkIndexEntry,
        }
    );
    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.markTcEntry",
            dialog: ActiveDialog::MarkTocEntry,
        }
    );

    // Selected text: both slots open dialogs (and F9 updates fields directly).
    let p0 = state.session.ordered_selection().start.paragraph_id;
    let part_id = state.session.package().main_part_id().clone();
    state
        .session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 8,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.markTcEntry",
            dialog: ActiveDialog::MarkTocEntry,
        }
    );
    assert!(state.session.execute_command(explicit_tc).unwrap().changed);
    assert!(state.session.execute_command(f9_req).is_ok());

    // Tracked changes protection blocks MarkIndexEntry/MarkTocEntry cleanly via track-changes guard.
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "trackedChanges", "enforced": true }),
        ))
        .unwrap();
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.trackedOnly",
            ..
        }
    ));
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markIndexEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.trackedOnly",
            ..
        }
    ));

    // ReadMode / PrintPreview viewer canvas guard blocks Alt+Shift+X, Alt+Shift+O, and F9.
    assert!(!super::super::is_canvas_read_only(&state.session));
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    assert!(super::super::is_canvas_read_only(&state.session));
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);

    // ReadOnly document protection blocks empty-param slot activation cleanly.
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markIndexEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.viewing",
            ..
        }
    ));
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.viewing",
            ..
        }
    ));
}

#[test]
fn alt_equals_windows_routes_insert_equation_to_slot_while_explicit_runs_command() {
    use crate::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
    use crate::state::ActiveDialog;

    let alt = gpui_kit::Modifiers {
        alt: true,
        ..gpui_kit::Modifiers::default()
    };
    let req = assert_alt_shift_f9_route(
        alt,
        "=",
        super::super::CanvasShortcutRoute::ActivateSlot("insert.equation"),
    );
    assert_eq!(req.command.as_str(), "insert.equation");

    let explicit = CommandRequest::new(
        CommandId::new("insert.equation").unwrap(),
        json!({ "latex": "x^2" }),
    );
    assert_eq!(
        super::super::classify_canvas_shortcut_route(&explicit),
        super::super::CanvasShortcutRoute::RunCommand
    );

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-alt-eq-dialog-route")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut cb = NoopChromeCallbacks;
    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.equation", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.equation",
            dialog: ActiveDialog::Equation,
        }
    );
    assert!(super::super::should_select_sdt_control_on_canvas_click(
        "checkbox"
    ));
    assert!(super::super::should_select_sdt_control_on_canvas_click(
        "plainText"
    ));
    assert!(!super::super::should_select_sdt_control_on_canvas_click(
        "legacyCheckBox"
    ));
    assert!(!super::super::should_select_sdt_control_on_canvas_click(
        "legacyDropDown"
    ));
    assert!(!super::super::should_select_sdt_control_on_canvas_click(
        "legacyTextInput"
    ));
}

#[test]
fn drawing_drag_delta_uses_mouse_down_start_point_without_teleport() {
    let rect = kurbo::Rect::new(100.0, 120.0, 220.0, 200.0);
    // Click interior of floating image during anchor drag and move by (+1, +1) pt.
    let interior_start = (142.0, 165.0);
    let delta = super::super::compute_drawing_drag_delta(interior_start, (143.0, 166.0));
    assert_eq!(delta, (1.0, 1.0));
    let preview =
        super::super::preview_drawing_drag(rect, super::super::DrawingHandleKind::Anchor, delta);
    assert!((preview.x0 - 101.0).abs() < 1e-6);
    assert!((preview.y0 - 121.0).abs() < 1e-6);

    // Click CropLeft handle (inset +10pt from rect.x0) and move (+6, 0) pt.
    let crop_start = (110.0, 160.0);
    let crop_delta = super::super::compute_drawing_drag_delta(crop_start, (116.0, 160.0));
    assert_eq!(crop_delta, (6.0, 0.0));
}

#[test]
fn cross_story_drawing_click_switches_story_scope_between_body_and_header() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let body_img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400
            }),
        ))
        .unwrap();
    let body_drawing_id = rocx_contracts::NodeId(body_img.data["drawingId"].as_u64().unwrap());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.headerFooter").unwrap(),
            json!({ "kind": "header", "type": "default" }),
        ))
        .unwrap();
    let hdr_part = session
        .package()
        .parts()
        .keys()
        .find(|p| p.as_str().contains("header"))
        .unwrap()
        .clone();
    let hdr_story = super::super::part_id_to_story_scope(session.package(), &hdr_part).unwrap();
    let hdr_p0 = {
        let part = session.package().part(&hdr_part).unwrap();
        part.root
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::Paragraph)
            .expect("header paragraph")
            .id
    };
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            hdr_story,
            rocx_layout::CaretPosition {
                part_id: hdr_part.clone(),
                paragraph_id: hdr_p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let hdr_img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 457_200,
                "heightEmu": 457_200
            }),
        ))
        .unwrap();
    let hdr_drawing_id = rocx_contracts::NodeId(hdr_img.data["drawingId"].as_u64().unwrap());

    // Move caret back into Body.
    let body_part = session.package().main_part_id().clone();
    let body_p0 = session.store().body().index().paragraphs()[0];
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: body_part.clone(),
                paragraph_id: body_p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let (_hp, hdr_rect, _) = super::super::selected_drawing_rect(&layout, hdr_drawing_id).unwrap();
    let hdr_hit = super::super::hit_test_drawing_at_page_point(
        &layout,
        0,
        (hdr_rect.x0 + 4.0, hdr_rect.y0 + 4.0),
    )
    .expect("hit header drawing");
    assert_eq!(hdr_hit.drawing_id, hdr_drawing_id);
    assert_eq!(hdr_hit.part_id, hdr_part);

    assert!(super::super::select_drawing_at_hit(&mut session, &hdr_hit));
    assert!(matches!(
        session.selection().story(),
        rocx_store::StoryScope::HeaderFooter { .. }
    ));
    assert_eq!(session.selection().focus().part_id, hdr_part);
    assert_eq!(session.selection().selected_drawing(), Some(hdr_drawing_id));

    let (_bp, body_rect, _) =
        super::super::selected_drawing_rect(&layout, body_drawing_id).unwrap();
    let body_hit = super::super::hit_test_drawing_at_page_point(
        &layout,
        0,
        (body_rect.x0 + 4.0, body_rect.y0 + 4.0),
    )
    .expect("hit body drawing");
    assert!(super::super::select_drawing_at_hit(&mut session, &body_hit));
    assert_eq!(session.selection().story(), &rocx_store::StoryScope::Body);
    assert_eq!(session.selection().focus().part_id, body_part);
    assert_eq!(
        session.selection().selected_drawing(),
        Some(body_drawing_id)
    );
}
