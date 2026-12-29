use super::*;

#[test]
fn crop_preserves_other_edges_and_floating_top_left_resize_repositions_atomically() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 1_270_000,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 1_270_000,
                    "relativeFromV": "page",
                    "offsetYEmu": 1_270_000
                }
            }),
        ))
        .unwrap();
    let drawing_id = rocx_contracts::NodeId(img.data["drawingId"].as_u64().unwrap());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.crop").unwrap(),
            json!({
                "drawingId": drawing_id.0,
                "left": 0,
                "top": 10_000,
                "right": 20_000,
                "bottom": 15_000
            }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout0 = session.cached_layout().unwrap().clone();
    let (_, rect0, is_floating) =
        super::super::selected_drawing_rect(&layout0, drawing_id).unwrap();
    assert!(is_floating);

    assert!(
        super::super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::super::DrawingHandleKind::CropLeft,
            rect0,
            (rect0.width() * 0.25, 0.0),
        )
        .unwrap()
    );
    let part_main = session
        .package()
        .part(session.package().main_part_id())
        .unwrap();
    let drawing_el = rocx_store::ops::find_element_in_part(part_main, drawing_id).unwrap();
    fn find_src_rect_attrs(el: &rocx_store::OoxmlElement) -> Option<(i32, i32, i32, i32)> {
        if el.kind == rocx_store::NodeKind::PictureSrcRect || el.local_name.as_ref() == "srcRect" {
            let get = |k: &str| {
                el.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == k)
                    .and_then(|a| a.value.parse::<i32>().ok())
                    .unwrap_or(0)
            };
            return Some((get("l"), get("t"), get("r"), get("b")));
        }
        for ch in &el.children {
            if let Some(ce) = ch.as_element()
                && let Some(found) = find_src_rect_attrs(ce)
            {
                return Some(found);
            }
        }
        None
    }
    let (l, t, r, b) = find_src_rect_attrs(drawing_el).expect("srcRect present");
    assert!(l > 0);
    assert_eq!(t, 10_000);
    assert_eq!(r, 20_000);
    assert_eq!(b, 15_000);

    let _ = session.ensure_layout().unwrap();
    let layout_crop = session.cached_layout().unwrap().clone();
    let (_, rect_after_crop, _) =
        super::super::selected_drawing_rect(&layout_crop, drawing_id).unwrap();
    assert!((rect_after_crop.width() - rect0.width() * 0.75).abs() < 0.5);
    assert!((rect_after_crop.height() - rect0.height()).abs() < 0.5);
    assert!((rect_after_crop.x0 - (rect0.x0 + rect0.width() * 0.25)).abs() < 0.5);
    assert!((rect_after_crop.x1 - rect0.x1).abs() < 0.5);

    // TopLeft drag by (+20, +15) moves origin to (rect_after_crop.x0 + 20, rect_after_crop.y0 + 15) and keeps bottom-right fixed.
    assert!(
        super::super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::super::DrawingHandleKind::TopLeft,
            rect_after_crop,
            (20.0, 15.0),
        )
        .unwrap()
    );
    let _ = session.ensure_layout().unwrap();
    let layout1 = session.cached_layout().unwrap().clone();
    let (_, rect1, _) = super::super::selected_drawing_rect(&layout1, drawing_id).unwrap();
    assert!((rect1.x0 - (rect_after_crop.x0 + 20.0)).abs() < 0.5);
    assert!((rect1.y0 - (rect_after_crop.y0 + 15.0)).abs() < 0.5);
    assert!((rect1.x1 - rect_after_crop.x1).abs() < 0.5);
    assert!((rect1.y1 - rect_after_crop.y1).abs() < 0.5);

    // First undo restores post-crop bounds; second undo restores pre-crop bounds.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout2 = session.cached_layout().unwrap().clone();
    let (_, rect2, _) = super::super::selected_drawing_rect(&layout2, drawing_id).unwrap();
    assert!((rect2.x0 - rect_after_crop.x0).abs() < 0.5);
    assert!((rect2.y0 - rect_after_crop.y0).abs() < 0.5);
    assert!((rect2.width() - rect_after_crop.width()).abs() < 0.5);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout3 = session.cached_layout().unwrap().clone();
    let (_, rect3, _) = super::super::selected_drawing_rect(&layout3, drawing_id).unwrap();
    assert!((rect3.x0 - rect0.x0).abs() < 0.5);
    assert!((rect3.y0 - rect0.y0).abs() < 0.5);
    assert!((rect3.width() - rect0.width()).abs() < 0.5);
}

#[test]
fn nested_hyperlink_context_menu_lookup_aligns_with_final_markup_utf16_offsets() {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId9" Type="{}" Target="https://example.com/a" TargetMode="External"/><Relationship Id="rId10" Type="{}" Target="https://example.com/b" TargetMode="External"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_HYPERLINK,
        rocx_store::REL_TYPE_HYPERLINK,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p><w:del><w:r><w:delText>SKIP</w:delText></w:r></w:del><w:r><w:t>ab</w:t><w:noBreakHyphen/><w:sym w:font="Wingdings" w:char="F04A"/></w:r><w:ins><w:hyperlink r:id="rId9"><w:r><w:t>LINK</w:t></w:r></w:hyperlink></w:ins><w:sdt><w:sdtContent><w:hyperlink r:id="rId10"><w:r><w:t>SDT</w:t></w:r></w:hyperlink></w:sdtContent></w:sdt></w:p></w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let bytes = rocx_store::write_zip_deterministic(&[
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
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    let p_el = rocx_store::ops::find_element_in_part(session.package().part(&part_id).unwrap(), p0)
        .unwrap()
        .clone();
    let final_text = rocx_store::project_final_paragraph_text(&p_el);
    // `ab` (2) + noBreakHyphen (1) + sym (1) + `LINK` (4) + `SDT` (3) = 11 UTF-16 units (`SKIP` excluded).
    assert_eq!(final_text.encode_utf16().count(), 11);

    // Offset 2 is before hyperlink; offset 5 is inside `<w:ins><w:hyperlink>`; offset 10 is inside `<w:sdt><w:hyperlink>`.
    assert_eq!(find_hyperlink_in_element_for_test(&p_el, 2), None);
    let id1 = find_hyperlink_in_element_for_test(&p_el, 5).expect("ins hyperlink");
    let id2 = find_hyperlink_in_element_for_test(&p_el, 10).expect("sdt hyperlink");
    assert_ne!(id1, id2);

    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 5,
            },
        ))
        .unwrap();
    let snap = super::super::build_context_menu_snapshot(&mut session);
    assert!(snap.has_hyperlink);
    assert_eq!(snap.hyperlink_id, Some(id1));
}

#[test]
fn paste_preparation_aborts_on_oversized_or_invalid_clipboard_without_falling_back_to_stale_session()
 {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_last_clipboard(Some(rocx_commands::ClipboardPayload {
        plain_text: Some("STALE".to_owned()),
        word_html: None,
        ooxml_fragment: None,
        png_bytes: None,
    }));

    for kind in [0u8, 1u8] {
        let mut req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
        let mut chrome = crate::state::DesktopChromeState::from_settings(
            &crate::profile::DesktopSettings::default(),
        );
        let mut clip = FailingClipboard { kind };
        let status =
            super::super::prepare_paste_with_backend(&session, &mut req, &mut clip, &mut chrome);
        assert_eq!(status, super::super::PastePrepareResult::Abort);
        assert!(chrome.last_status_banner.is_some());
        assert_eq!(
            chrome.last_status_banner_kind,
            crate::state::StatusBannerKind::Error
        );
    }

    let mut req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
    let mut chrome = crate::state::DesktopChromeState::from_settings(
        &crate::profile::DesktopSettings::default(),
    );
    let mut unavailable = FailingClipboard { kind: 2 };
    let status =
        super::super::prepare_paste_with_backend(&session, &mut req, &mut unavailable, &mut chrome);
    assert_eq!(status, super::super::PastePrepareResult::FallbackHost);
    assert!(chrome.last_status_banner.is_none());
}

#[test]
fn ruler_with_cached_style_cascade_matches_standalone_builder() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-ruler-cascade-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.indent").unwrap(),
            json!({ "leftTwips": 720, "firstLineTwips": 360 }),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let pkg = state.session.package();
    let theme = rocx_layout::ThemeCatalog::from_package(pkg);
    let compat = rocx_layout::CompatibilityProfile::from_package(pkg);
    let cascade = rocx_layout::StyleCascade::from_package(pkg, &theme, &compat);
    assert_eq!(
        RulerState::from_state(&state, &layout),
        RulerState::from_state_with_cascade(&state, &layout, &cascade)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn gutter_pointer_drag_projection_keeps_rotate_anchor_and_text_select_moving() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello Gutter Drag" }),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let page0 = geom.page_screen_rect(0).unwrap();

    // Rotate handle dragged above page top edge into the gray gutter (`y < 0`) stays unclamped.
    let rotate_drag = super::super::CanvasPointerDrag::Drawing {
        drawing_id: rocx_contracts::NodeId(10),
        page_index: 0,
        handle: super::super::DrawingHandleKind::Rotate,
        initial_rect: kurbo::Rect::new(40.0, 4.0, 140.0, 84.0),
        unrotated_rect: kurbo::Rect::new(40.0, 4.0, 140.0, 84.0),
        base_rotation_deg: 0.0,
        start_page_pt: (90.0, -14.0),
        raw_delta_pt: (0.0, 0.0),
        current_delta_pt: (0.0, 0.0),
        is_floating: true,
        constrain_proportions: false,
    };
    let gutter_top_pt = (page0.screen_x_px + 95.0, page0.screen_y_px - 24.0);
    assert!(
        geom.window_to_page_point((0.0, 0.0), (0.0, 0.0), gutter_top_pt)
            .is_none()
    );
    let (rot_page, rot_pt) =
        super::super::project_drag_target_point(&geom, (0.0, 0.0), &rotate_drag, gutter_top_pt)
            .expect("rotate drag in gutter must project");
    assert_eq!(rot_page, 0);
    assert!(rot_pt.1 < 0.0);
    assert_eq!(
        super::super::compute_drawing_drag_delta((90.0, -14.0), rot_pt),
        (5.0, -10.0)
    );

    // Anchor handle dragged left of left margin into gray gutter (`x < 0`) stays unclamped.
    let anchor_drag = super::super::CanvasPointerDrag::Drawing {
        drawing_id: rocx_contracts::NodeId(11),
        page_index: 0,
        handle: super::super::DrawingHandleKind::Anchor,
        initial_rect: kurbo::Rect::new(6.0, 40.0, 106.0, 140.0),
        unrotated_rect: kurbo::Rect::new(6.0, 40.0, 106.0, 140.0),
        base_rotation_deg: 0.0,
        start_page_pt: (-8.0, 40.0),
        raw_delta_pt: (0.0, 0.0),
        current_delta_pt: (0.0, 0.0),
        is_floating: true,
        constrain_proportions: false,
    };
    let gutter_left_pt = (page0.screen_x_px - 20.0, page0.screen_y_px + 60.0);
    assert!(
        geom.window_to_page_point((0.0, 0.0), (0.0, 0.0), gutter_left_pt)
            .is_none()
    );
    let (anc_page, anc_pt) =
        super::super::project_drag_target_point(&geom, (0.0, 0.0), &anchor_drag, gutter_left_pt)
            .expect("anchor drag in gutter must project");
    assert_eq!(anc_page, 0);
    assert!(anc_pt.0 < 0.0);

    // TextSelect drag beyond right gutter clamps to page edge and extends selection.
    let p0 = session.store().body().index().paragraphs()[0];
    let anchor = rocx_layout::CaretPosition {
        part_id: session.package().main_part_id().clone(),
        paragraph_id: p0,
        utf16_offset: 0,
    };
    let text_drag = super::super::CanvasPointerDrag::TextSelect {
        anchor: anchor.clone(),
    };
    let gutter_right_pt = (
        page0.screen_x_px + page0.screen_width_px + 80.0,
        page0.screen_y_px + 80.0,
    );
    assert!(
        geom.window_to_page_point((0.0, 0.0), (0.0, 0.0), gutter_right_pt)
            .is_none()
    );
    let (sel_page, sel_pt) =
        super::super::project_drag_target_point(&geom, (0.0, 0.0), &text_drag, gutter_right_pt)
            .expect("text select beyond margin must project");
    assert_eq!(sel_page, 0);
    assert!((sel_pt.0 - page0.width_pt).abs() < 1e-6);
    assert!(super::super::extend_selection_during_drag(
        &mut session,
        &anchor,
        sel_page,
        sel_pt
    ));
    assert!(!session.selection().is_collapsed());
}

#[test]
fn gpui_fallback_injects_empty_plain_text_and_gutter_click_cancels_ime() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello" }),
        ))
        .unwrap();
    session.set_last_clipboard(Some(rocx_commands::ClipboardPayload {
        plain_text: Some("STALE_INTERNAL".to_owned()),
        word_html: None,
        ooxml_fragment: None,
        png_bytes: None,
    }));
    let state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-fallback")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    // None or empty OS clipboard injects `plainText: ""` so stale internal clipboard is ignored.
    for empty_opt in [None, Some(String::new())] {
        let mut req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
        super::super::apply_gpui_text_fallback(&state, &mut req, empty_opt);
        assert_eq!(req.params["plainText"], json!(""));
    }

    // Matching text preserves rich `last_clipboard` (leaves `plainText` unset).
    let mut same_req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
    super::super::apply_gpui_text_fallback(
        &state,
        &mut same_req,
        Some("STALE_INTERNAL".to_owned()),
    );
    assert!(same_req.params.get("plainText").is_none());

    // Different external text injects the new string.
    let mut ext_req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
    super::super::apply_gpui_text_fallback(&state, &mut ext_req, Some("EXTERNAL".to_owned()));
    assert_eq!(ext_req.params["plainText"], json!("EXTERNAL"));

    // Gutter click cancels active IME composition cleanly; pure selection move preserves paint cache.
    let mut ime_session = state.session;
    let _ = crate::ime_bridge::DocumentImeController::replace_and_mark_text_in_range(
        &mut ime_session,
        None,
        "か",
        None,
    )
    .unwrap();
    assert!(ime_session.ime().is_active());
    assert!(super::super::cancel_ime_for_gutter_click(&mut ime_session));
    assert!(!ime_session.ime().is_active());

    let rev_before = ime_session.snapshot().revision;
    assert!(
        crate::ime_bridge::DocumentImeController::set_selected_text_range(&mut ime_session, 0..2)
    );
    assert_eq!(ime_session.snapshot().revision, rev_before);
    let mut caret_cache = crate::ui::status_bar::CaretFormattingCache::default();
    let (_, fmt) = caret_cache.sync(&ime_session);
    assert!(!fmt.font_family.is_empty());
}

#[test]
fn margin_comment_balloons_stack_without_overlap_mirror_for_rtl_and_hide_in_no_markup() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    let part_id = session.package().main_part_id().clone();
    let para_id = session.store().body().index().paragraphs()[0];
    let layout = session.ensure_layout().unwrap();
    assert_eq!(layout.pages.len(), 2);

    let geometry = DocumentViewportGeometry::from_layout(layout, 1200.0, 1.0, 1.0);

    let make_thread = |id: &str, author: &str, text: &str, color: u8| rocx_review::CommentThread {
        root: rocx_review::CommentEntry {
            id: id.to_owned(),
            para_id: None,
            author: author.to_owned(),
            initials: None,
            date: None,
            text: text.to_owned(),
            ..rocx_review::CommentEntry::default()
        },
        replies: Vec::new(),
        done: false,
        anchored_part: Some(part_id.clone()),
        anchor_page: None,
        anchor_y_pt: None,
        author_color: rocx_contracts::AuthorColorIndex(color),
    };
    let threads = vec![
        make_thread("1", "Alice", "First comment on page 0", 0),
        make_thread("2", "Bob", "Second comment on page 0", 1),
        make_thread("3", "Carol", "Third comment on page 0", 2),
        make_thread("4", "Alice", "Fourth comment on page 1", 0),
    ];
    let anchors = vec![
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "1".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "2".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "3".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            1,
            rocx_layout::PageCommentAnchor {
                comment_id: "4".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
    ];

    let default_filter = rocx_contracts::MarkupFilter::default();
    let ltr: Vec<super::super::CanvasCommentBalloon> = super::super::layout_margin_comment_balloons(
        &threads,
        &anchors,
        &geometry,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &default_filter,
        Some("2"),
        false,
    );
    assert_eq!(ltr.len(), 4);
    assert!(!ltr[0].active);
    assert!(ltr[1].active);
    for pair in ltr.windows(2) {
        assert!(
            pair[0].card_y_px + pair[0].card_height_px + 4.0 <= pair[1].card_y_px,
            "overlapping balloons: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }
    for balloon in &ltr {
        let page = geometry.page_screen_rect(balloon.page_index).unwrap();
        assert!(balloon.card_x_px > page.screen_x_px + page.screen_width_px);
        assert!(balloon.card_x_px + balloon.card_width_px <= geometry.total_width_px);
    }

    let rtl = super::super::layout_margin_comment_balloons(
        &threads,
        &anchors,
        &geometry,
        rocx_contracts::MarkupViewMode::SimpleMarkup,
        &default_filter,
        None,
        true,
    );
    assert_eq!(rtl.len(), 4);
    for balloon in &rtl {
        let page = geometry.page_screen_rect(balloon.page_index).unwrap();
        assert!(balloon.card_x_px + balloon.card_width_px < page.screen_x_px);
        assert!(balloon.card_x_px >= 0.0);
    }

    assert!(
        super::super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geometry,
            rocx_contracts::MarkupViewMode::NoMarkup,
            &default_filter,
            None,
            false,
        )
        .is_empty()
    );
    assert!(
        super::super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geometry,
            rocx_contracts::MarkupViewMode::Original,
            &default_filter,
            None,
            false,
        )
        .is_empty()
    );
    let hide_comments = rocx_contracts::MarkupFilter {
        show_comments: false,
        ..rocx_contracts::MarkupFilter::default()
    };
    assert!(
        super::super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geometry,
            rocx_contracts::MarkupViewMode::AllMarkup,
            &hide_comments,
            None,
            false,
        )
        .is_empty()
    );

    let narrow_geom = DocumentViewportGeometry::from_layout(layout, 660.0, 1.0, 1.0);
    assert!(
        super::super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &narrow_geom,
            rocx_contracts::MarkupViewMode::AllMarkup,
            &default_filter,
            None,
            false,
        )
        .is_empty()
    );

    let mut hide_bob = rocx_contracts::MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    let filtered = super::super::layout_margin_comment_balloons(
        &threads,
        &anchors,
        &geometry,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &hide_bob,
        None,
        false,
    );
    assert_eq!(filtered.len(), 3);
    assert!(filtered.iter().all(|b| b.author != "Bob"));
}

#[test]
fn context_menu_snapshot_exposes_review_comment_and_accept_reject_actions() {
    let mut normal = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>"#,
        "",
    );
    normal.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let para_id = normal.store().body().index().paragraphs()[0];
    let part_id = normal.package().main_part_id().clone();

    normal
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para_id,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    let snap_plain = super::super::build_context_menu_snapshot(&mut normal);
    assert!(snap_plain.can_add_comment);
    assert_eq!(snap_plain.active_revision_group_id, None);
    assert!(!snap_plain.can_accept_change);
    assert!(!snap_plain.can_reject_change);

    normal
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para_id,
                utf16_offset: 8,
            },
        ))
        .unwrap();
    let snap_tracked = super::super::build_context_menu_snapshot(&mut normal);
    assert!(snap_tracked.can_add_comment);
    assert!(snap_tracked.active_revision_group_id.is_some());
    assert!(snap_tracked.can_accept_change);
    assert!(snap_tracked.can_reject_change);

    let mut comments_only = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t>CommentAllowed</w:t></w:r></w:p>"#,
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
    );
    let snap_comments = super::super::build_context_menu_snapshot(&mut comments_only);
    assert!(snap_comments.can_add_comment);
    assert_eq!(snap_comments.active_revision_group_id, None);

    let mut read_only = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>"#,
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
    );
    let snap_ro = super::super::build_context_menu_snapshot(&mut read_only);
    assert!(!snap_ro.can_add_comment);

    let mut tracked_only = build_canvas_test_session_xml(
        r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>TrackedProt</w:t></w:r></w:ins></w:p>"#,
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    tracked_only.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let snap_tc = super::super::build_context_menu_snapshot(&mut tracked_only);
    assert!(snap_tc.can_add_comment);
    assert!(snap_tc.active_revision_group_id.is_some());
    assert!(!snap_tc.can_accept_change);
    assert!(!snap_tc.can_reject_change);

    // Locked content control revision surfaces group id but disables accept/reject.
    let mut locked_rev = build_canvas_test_session_xml(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:del w:id="9" w:author="Bob" w:date="2026-11-22T10:00:00Z"><w:r><w:delText>LockedDel</w:delText></w:r></w:del></w:p></w:sdtContent></w:sdt>"#,
        "",
    );
    locked_rev.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let snap_locked = super::super::build_context_menu_snapshot(&mut locked_rev);
    assert!(snap_locked.active_revision_group_id.is_some());
    assert!(!snap_locked.can_accept_change);
    assert!(!snap_locked.can_reject_change);

    // Default NoMarkup session still exposes tracked insertion under caret and resolves via groupId.
    let mut no_markup_ins = build_canvas_test_session_xml(
        r#"<w:p><w:ins w:id="5" w:author="Alice"><w:r><w:t>InsText</w:t></w:r></w:ins></w:p>"#,
        "",
    );
    let snap_nm = super::super::build_context_menu_snapshot(&mut no_markup_ins);
    let gid = snap_nm
        .active_revision_group_id
        .expect("tracked insertion detected at caret");
    assert!(snap_nm.can_accept_change);
    assert!(snap_nm.can_reject_change);
    let accepted = no_markup_ins
        .execute_command(CommandRequest::new(
            CommandId::new("review.acceptChange").unwrap(),
            json!({ "groupId": gid }),
        ))
        .expect("accept by groupId");
    assert!(accepted.changed);
    let snap_after = super::super::build_context_menu_snapshot(&mut no_markup_ins);
    assert_eq!(snap_after.active_revision_group_id, None);
}

#[test]
fn a11y_snapshot_cache_invalidates_on_markup_mode_and_filter_changes_at_same_revision() {
    let mut session = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t xml:space="preserve">Keep </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-11-22T10:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>new</w:t></w:r></w:ins></w:p>"#,
        "",
    );
    let rev = session.snapshot().revision;
    let cache = std::cell::RefCell::new(None);
    let visible_pages = [0usize];

    session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let geom_all = {
        let layout = session.ensure_layout().expect("all markup layout");
        DocumentViewportGeometry::from_layout(layout, 1024.0, 1.0, 1.0)
    };
    let all_snap = super::super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_all,
        1.0,
        (0.0, 0.0),
    );
    assert_eq!(all_snap.runs[0].utf8_text, "Keep old new");

    // Switching to Original invalidates cached layout; resolving before re-layout must clear
    // the stale cached snapshot and wait cleanly for the fresh layout.
    session.set_markup_mode(rocx_contracts::MarkupViewMode::Original);
    let dirty_snap = super::super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_all,
        1.0,
        (0.0, 0.0),
    );
    assert!(dirty_snap.runs.is_empty());
    assert!(cache.borrow().is_none());

    // Resolving Original after layout at identical revision and same-page geometry rebuilds cache.
    let geom_orig = {
        let layout = session.ensure_layout().expect("original layout");
        DocumentViewportGeometry::from_layout(layout, 1024.0, 1.0, 1.0)
    };
    assert_eq!(session.snapshot().revision, rev);
    assert_eq!(geom_orig.pages.len(), geom_all.pages.len());
    let orig_snap = super::super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_orig,
        1.0,
        (0.0, 0.0),
    );
    assert_eq!(orig_snap.runs[0].utf8_text, "Keep old ");
    assert!(cache.borrow().is_some());

    // Switching back to AllMarkup and hiding Bob's deletion must also invalidate cache.
    session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let mut filter = rocx_contracts::MarkupFilter::default();
    filter.hidden_authors.insert("Bob".to_owned());
    session.set_markup_filter(filter);
    let geom_filtered = {
        let layout = session.ensure_layout().expect("filtered layout");
        DocumentViewportGeometry::from_layout(layout, 1024.0, 1.0, 1.0)
    };
    let filtered_snap = super::super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_filtered,
        1.0,
        (0.0, 0.0),
    );
    assert_eq!(filtered_snap.runs[0].utf8_text, "Keep new");

    // Changing only origin must hit the cache and shift bounds by the delta.
    let shifted_snap = super::super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_filtered,
        1.0,
        (20.0, -40.0),
    );
    assert_eq!(
        shifted_snap.runs[0].bounds_px.unwrap().origin.x,
        filtered_snap.runs[0].bounds_px.unwrap().origin.x + gpui_kit::px(20.0)
    );
    assert_eq!(
        shifted_snap.runs[0].bounds_px.unwrap().origin.y,
        filtered_snap.runs[0].bounds_px.unwrap().origin.y + gpui_kit::px(-40.0)
    );
    let (_, cached_origin, _) = cache.borrow().clone().unwrap();
    assert_eq!(cached_origin, (0.0, 0.0));
}
