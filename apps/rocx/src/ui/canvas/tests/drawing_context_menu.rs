use super::*;

#[test]
fn drawing_context_menu_slots_branch_and_enable_correctly_for_shape_and_picture() {
    use crate::chrome_router::HostChromeRouter;
    use crate::state::DesktopChromeState;

    assert_eq!(
        super::super::drawing_context_menu_slots(true),
        &["shape.properties", "shape.resize", "shape.delete"]
    );
    assert_eq!(
        super::super::drawing_context_menu_slots(false),
        &["image.resize", "image.crop", "image.delete"]
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").unwrap(),
            json!({ "preset": "rect" }),
        ))
        .unwrap();
    let shape_id = NodeId(res.data["drawingId"].as_u64().unwrap());
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(shape_id));
    session.set_selection(sel).unwrap();

    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    for slot_id in super::super::drawing_context_menu_slots(true) {
        assert!(
            HostChromeRouter::slot_state(&session, &chrome, slot_id).enabled,
            "shape context menu slot `{slot_id}` must be enabled"
        );
    }
    for slot_id in super::super::drawing_context_menu_slots(false) {
        assert!(
            !HostChromeRouter::slot_state(&session, &chrome, slot_id).enabled,
            "picture context menu slot `{slot_id}` must be disabled for shape"
        );
    }
}

#[test]
fn embedded_object_suppresses_transform_handles_on_frame() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let geom = super::super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let rect = kurbo::Rect::new(100.0, 120.0, 260.0, 180.0);
    let mut frame = super::super::CanvasRenderFrame {
        geometry: geom,
        tiles: Vec::new(),
        active_page_index: 0,
        visible_pages: vec![0],
        selection_rects: Vec::new(),
        caret_rect: None,
        ime_rects: Vec::new(),
        selected_drawing: Some((NodeId(99), 0, rect, false)),
        selected_drawing_is_shape: false,
        selected_drawing_is_embedded_object: false,
        selected_drawing_crop: rocx_layout::CropRectFraction::default(),
        selected_drawing_rotation_deg: 0.0,
        selected_drawing_unrotated_rect: None,
        image_crop_mode: false,
        redaction_area_draw_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: Vec::new(),
        textbox_badges: Vec::new(),
        inspector_highlights: Vec::new(),
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };
    assert!(frame.drawing_handles_enabled());
    assert!(!frame.visible_drawing_handles(rect, false).is_empty());
    assert!(
        frame
            .hit_test_selected_drawing_handle(0, (rect.x1, rect.y1))
            .is_some(),
        "regular drawing should hit SE corner handle"
    );

    frame.selected_drawing_is_embedded_object = true;
    assert!(!frame.drawing_handles_enabled());
    assert!(frame.visible_drawing_handles(rect, false).is_empty());
    assert!(
        frame
            .hit_test_selected_drawing_handle(0, (rect.x1, rect.y1))
            .is_none(),
        "<w:object> must suppress transform handles and handle hit-testing"
    );
}

#[test]
fn resolve_redaction_preview_rects_covers_text_and_page_rect_marks() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Sensitive secret token" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("redact.findAndMark").unwrap(),
            serde_json::json!({ "query": "secret", "style": "black" }),
        ))
        .unwrap();
    session
            .execute_command(CommandRequest::new(
                CommandId::new("redact.addRect").unwrap(),
                serde_json::json!({ "pageIndex": 0, "xPt": 72.0, "yPt": 200.0, "widthPt": 100.0, "heightPt": 20.0, "style": "white" }),
            ))
            .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let rects = super::super::resolve_redaction_preview_rects(
        &layout,
        session.package(),
        session.redaction_marks(),
    );
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[0].0, 0);
    assert_eq!(rects[0].2, rocx_contracts::RedactionStyle::Black);
    assert_eq!(rects[1].2, rocx_contracts::RedactionStyle::White);
}

#[test]
fn resolve_redaction_preview_rects_covers_inline_block_node_spacers() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.barcode").unwrap(),
            serde_json::json!({
                "symbology": "qrCode",
                "payload": "SECRET-QR",
                "ecLevel": "M",
                "fgHex": "112233",
                "bgHex": "FFFFFF",
                "showHumanText": false,
                "widthEmu": 1_828_800,
                "heightEmu": 1_828_800,
            }),
        ))
        .unwrap();
    assert!(session.selection().selected_drawing().is_some());
    session
        .execute_command(CommandRequest::new(
            CommandId::new("redact.addSelection").unwrap(),
            serde_json::json!({ "style": "black" }),
        ))
        .unwrap();
    assert_eq!(session.redaction_marks().len(), 1);
    assert!(matches!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::BlockNode { .. }
    ));

    let layout = session.ensure_layout().unwrap().clone();
    let rects = super::super::resolve_redaction_preview_rects(
        &layout,
        session.package(),
        session.redaction_marks(),
    );
    assert_eq!(
        rects.len(),
        1,
        "inline drawing BlockNode mark must resolve its spacer rect for live preview"
    );
    assert!(rects[0].1.width() > 50.0 && rects[0].1.height() > 50.0);
}

#[test]
fn patch_tile_image_in_slices_updates_matching_key_only() {
    use crate::tile_cache::{ScheduledTile, TileKey, rgba_tile_into_render_image};
    use rocx_render::{RgbaTile, TileRequest};

    let key_a = TileKey {
        page_index: 0,
        content_hash: 11,
        scale_key_milli: 1000,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    let key_b = TileKey { col: 1, ..key_a };
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 8,
        height_px: 8,
    };
    let mut slices = vec![super::super::PaintTileSlice {
        scheduled: ScheduledTile {
            key: key_a,
            request: req,
            screen_x_px: 0.0,
            screen_y_px: 0.0,
            screen_width_px: 8.0,
            screen_height_px: 8.0,
        },
        image: None,
    }];
    let img = rgba_tile_into_render_image(RgbaTile {
        width_px: 8,
        height_px: 8,
        pixels: vec![255; 8 * 8 * 4],
    })
    .expect("render image");

    assert!(!super::super::patch_tile_image_in_slices(
        &mut slices,
        key_b,
        &img
    ));
    assert!(slices[0].image.is_none());
    assert!(super::super::patch_tile_image_in_slices(
        &mut slices,
        key_a,
        &img
    ));
    assert!(slices[0].image.is_some());
}

#[test]
fn issue4_hf_dim_rect_covers_full_body_width_and_leaves_header_footer_normal() {
    let content = kurbo::Rect::new(72.0, 72.0, 540.0, 720.0);
    assert!(super::super::compute_hf_dim_body_rect_pt(612.0, content, false).is_none());
    let dim = super::super::compute_hf_dim_body_rect_pt(612.0, content, true).expect("dim rect");
    assert_eq!(dim, kurbo::Rect::new(0.0, 72.0, 612.0, 720.0));
    // Header [0..72) and Footer [720..792) remain completely outside the dimmed band.
    assert!(dim.y0 >= 72.0);
    assert!(dim.y1 <= 720.0);
}

#[test]
fn issue13_default_paste_shortcut_uses_setting_and_keeps_paste_plain_invariant() {
    let mut paste_req = CommandRequest::new(
        CommandId::new("edit.paste").unwrap(),
        json!({ "mode": "keepSourceFormatting" }),
    );
    super::super::resolve_default_paste_shortcut_request(
        &mut paste_req,
        crate::profile::DefaultPasteMode::MergeFormatting,
    );
    assert_eq!(paste_req.params["mode"], "mergeFormatting");

    let mut plain_req = CommandRequest::new(
        CommandId::new("edit.paste").unwrap(),
        json!({ "mode": "keepTextOnly" }),
    );
    super::super::resolve_default_paste_shortcut_request(
        &mut plain_req,
        crate::profile::DefaultPasteMode::MergeFormatting,
    );
    assert_eq!(
        plain_req.params["mode"], "keepTextOnly",
        "Ctrl+Shift+V (keepTextOnly) must stay keepTextOnly regardless of default paste setting"
    );
}

#[test]
fn fit_width_zoom_fits_inside_usable_viewport_without_scrollbar_overflow() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
    let layout = session.ensure_layout().expect("layout").clone();
    for raw_scroll_area_w in [520.0_f64, 820.0, 1180.0, 1600.0] {
        let usable_vp_w = raw_scroll_area_w - super::super::SCROLLBAR_THICKNESS_PX;
        let res = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.zoom_fit_width").expect("cmd"),
                json!({ "viewportWidthPt": usable_vp_w }),
            ))
            .expect("fit width");
        let zoom = res.data["zoom"].as_f64().expect("zoom");
        let geom = DocumentViewportGeometry::from_layout_with_config(
            &layout,
            usable_vp_w,
            zoom,
            1.0,
            super::super::ViewportLayoutConfig::default(),
        );
        assert!(
            geom.total_width_px <= usable_vp_w + 0.5,
            "total_width_px ({}) exceeded usable_vp_w ({usable_vp_w}) at scroll_area_w={raw_scroll_area_w}, zoom={zoom}",
            geom.total_width_px
        );
        assert!(
            geom.total_width_px <= raw_scroll_area_w - super::super::SCROLLBAR_THICKNESS_PX + 0.5
        );
    }
}

#[test]
fn is_canvas_dispatch_allowed_blocks_hidden_feature_shortcuts_and_dialogs() {
    use crate::keymap_bridge::KeyDispatch;
    use crate::state::ActiveDialog;

    let minimal = crate::feature_groups::FeatureVisibility::minimal();
    let full = crate::feature_groups::FeatureVisibility::all_enabled();

    let track_cmd = CommandRequest::new(
        CommandId::new("review.toggleTrackChanges").expect("cmd"),
        json!({}),
    );
    let track_dispatch = KeyDispatch::Shortcut(track_cmd);
    assert!(!super::super::is_canvas_dispatch_allowed(
        &track_dispatch,
        &minimal
    ));
    assert!(super::super::is_canvas_dispatch_allowed(
        &track_dispatch,
        &full
    ));

    let equation_dlg = KeyDispatch::HostDialog {
        trigger: "ui.openEquation",
        dialog: ActiveDialog::Equation,
    };
    assert!(!super::super::is_canvas_dispatch_allowed(
        &equation_dlg,
        &minimal
    ));
    assert!(super::super::is_canvas_dispatch_allowed(
        &equation_dlg,
        &full
    ));

    let find_dlg = KeyDispatch::HostDialog {
        trigger: "ui.openFind",
        dialog: ActiveDialog::FindReplace { replace: false },
    };
    assert!(super::super::is_canvas_dispatch_allowed(
        &find_dlg, &minimal
    ));
}

#[test]
fn page_border_comment_icons_anchor_at_right_edge_stack_and_stay_visible_when_narrow() {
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

    let make_thread =
        |id: &str, author: &str, text: &str, color: u8, done: bool| rocx_review::CommentThread {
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
            done,
            anchored_part: Some(part_id.clone()),
            anchor_page: None,
            anchor_y_pt: None,
            author_color: rocx_contracts::AuthorColorIndex(color),
        };
    let threads = vec![
        make_thread("1", "Alice", "First comment", 0, false),
        make_thread("2", "Bob", "Second comment", 1, true),
        make_thread("3", "Carol", "Third comment", 2, false),
        make_thread("4", "Alice", "Page 2 comment", 0, false),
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
    let wide_geom = DocumentViewportGeometry::from_layout(layout, 1280.0, 1.0, 1.0);
    let wide_icons = super::super::layout_page_border_comment_icons(
        &threads,
        &anchors,
        &wide_geom,
        rocx_contracts::MarkupViewMode::SimpleMarkup,
        &default_filter,
        Some("2"),
    );
    assert_eq!(wide_icons.len(), 4);
    assert!(!wide_icons[0].active);
    assert!(wide_icons[1].active);
    assert!(wide_icons[1].resolved);
    for pair in wide_icons.windows(2) {
        if pair[0].page_index == pair[1].page_index {
            assert!(
                pair[0].icon_y_px + pair[0].icon_size_px <= pair[1].icon_y_px,
                "overlapping icons: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }
    }
    for icon in &wide_icons {
        let page = wide_geom.page_screen_rect(icon.page_index).unwrap();
        let page_right = page.screen_x_px + page.screen_width_px;
        assert!((icon.icon_x_px + icon.icon_size_px * 0.5 - page_right).abs() < 1.0);
        assert!(icon.icon_x_px + icon.icon_size_px <= wide_geom.total_width_px);
    }

    // Narrow viewport still renders page-border comment icons clamped cleanly inside viewport.
    let narrow_geom = DocumentViewportGeometry::from_layout(layout, 660.0, 1.0, 1.0);
    let narrow_icons = super::super::layout_page_border_comment_icons(
        &threads,
        &anchors,
        &narrow_geom,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &default_filter,
        None,
    );
    assert_eq!(narrow_icons.len(), 4);
    for icon in &narrow_icons {
        assert!(icon.icon_x_px >= 0.0);
        assert!(icon.icon_x_px + icon.icon_size_px <= narrow_geom.total_width_px);
    }

    // Hidden in NoMarkup / Original and when show_comments is false, and respects author filter.
    assert!(
        super::super::layout_page_border_comment_icons(
            &threads,
            &anchors,
            &wide_geom,
            rocx_contracts::MarkupViewMode::NoMarkup,
            &default_filter,
            None,
        )
        .is_empty()
    );
    assert!(
        super::super::layout_page_border_comment_icons(
            &threads,
            &anchors,
            &wide_geom,
            rocx_contracts::MarkupViewMode::Original,
            &default_filter,
            None,
        )
        .is_empty()
    );
    let hide_comments = rocx_contracts::MarkupFilter {
        show_comments: false,
        ..rocx_contracts::MarkupFilter::default()
    };
    assert!(
        super::super::layout_page_border_comment_icons(
            &threads,
            &anchors,
            &wide_geom,
            rocx_contracts::MarkupViewMode::SimpleMarkup,
            &hide_comments,
            None,
        )
        .is_empty()
    );
    let mut hide_bob = rocx_contracts::MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    let filtered = super::super::layout_page_border_comment_icons(
        &threads,
        &anchors,
        &wide_geom,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &hide_bob,
        None,
    );
    assert_eq!(filtered.len(), 3);
    assert!(filtered.iter().all(|i| i.author != "Bob"));
}

#[test]
fn context_menu_snapshot_exposes_edit_and_remove_comment_with_author_check() {
    use crate::ui::canvas_interaction::is_comment_authored_by_current_user;

    assert!(is_comment_authored_by_current_user("Alice", "alice"));
    assert!(is_comment_authored_by_current_user("  Alice  ", "Alice"));
    assert!(!is_comment_authored_by_current_user("Bob", "Alice"));
    assert!(!is_comment_authored_by_current_user("", "Alice"));
    assert!(!is_comment_authored_by_current_user("Alice", ""));

    let comments_inner = r#"
            <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Own note</w:t></w:r></w:p></w:comment>
            <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Other note</w:t></w:r></w:p></w:comment>
            <w:comment w:id="3" w:author="Alice"><w:p><w:r><w:t>Point note</w:t></w:r></w:p></w:comment>
            <w:comment w:id="4" w:author="Alice"><w:p><w:r><w:t>Multi note</w:t></w:r></w:p></w:comment>
        "#;
    let mut session = build_commented_test_session(
        r#"<w:p>
                <w:r><w:t xml:space="preserve">Plain </w:t></w:r>
                <w:commentRangeStart w:id="1"/>
                <w:r><w:t xml:space="preserve">own span </w:t></w:r>
                <w:commentRangeEnd w:id="1"/>
                <w:r><w:commentReference w:id="1"/></w:r>
                <w:commentRangeStart w:id="2"/>
                <w:r><w:t xml:space="preserve">other span</w:t></w:r>
                <w:commentRangeEnd w:id="2"/>
                <w:r><w:commentReference w:id="2"/></w:r>
                <w:r><w:t xml:space="preserve"> </w:t></w:r>
                <w:commentRangeStart w:id="3"/>
                <w:commentRangeEnd w:id="3"/>
                <w:r><w:commentReference w:id="3"/></w:r>
                <w:r><w:t xml:space="preserve">end </w:t></w:r>
                <w:commentRangeStart w:id="4"/>
                <w:r><w:t>multi start</w:t></w:r>
            </w:p>
            <w:p>
                <w:r><w:t>multi end</w:t></w:r>
                <w:commentRangeEnd w:id="4"/>
                <w:r><w:commentReference w:id="4"/></w:r>
            </w:p>"#,
        "",
        comments_inner,
        "Alice",
    );

    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 2),
        None,
        false,
        false,
        false,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 9),
        Some("1"),
        true,
        true,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 18),
        Some("2"),
        false,
        false,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 26),
        Some("3"),
        true,
        true,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 1, 3),
        Some("4"),
        true,
        true,
        true,
    );

    let mut ro_session = build_commented_test_session(
        r#"<w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Locked</w:t></w:r><w:commentRangeEnd w:id="1"/></w:p>"#,
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        comments_inner,
        "Alice",
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut ro_session, 0, 2),
        Some("1"),
        true,
        false,
        false,
    );

    let mut co_session = build_commented_test_session(
        r#"<w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Mine</w:t></w:r><w:commentRangeEnd w:id="1"/><w:commentRangeStart w:id="2"/><w:r><w:t>Theirs</w:t></w:r><w:commentRangeEnd w:id="2"/></w:p>"#,
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
        comments_inner,
        "Alice",
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut co_session, 0, 2),
        Some("1"),
        true,
        true,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut co_session, 0, 7),
        Some("2"),
        false,
        false,
        true,
    );
}

#[test]
fn split_pane_ruler_ids_for_page_and_scroll_resolution() {
    use crate::state::SplitPaneFocus;

    assert_ne!(
        super::super::ruler_tab_cycler_element_id(SplitPaneFocus::Top),
        super::super::ruler_tab_cycler_element_id(SplitPaneFocus::Bottom)
    );
    assert_ne!(
        super::super::horizontal_ruler_element_id(SplitPaneFocus::Top),
        super::super::horizontal_ruler_element_id(SplitPaneFocus::Bottom)
    );
    assert_ne!(
        super::super::vertical_ruler_element_id(SplitPaneFocus::Top),
        super::super::vertical_ruler_element_id(SplitPaneFocus::Bottom)
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    assert!(layout.pages.len() >= 2);
    let state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-split-pane-ruler-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let base_ruler = RulerState::from_state(&state, &layout).expect("ruler");
    let page1_ruler = base_ruler.for_page(&layout, 1);
    assert_eq!(page1_ruler.page_index, 1);
    assert_eq!(page1_ruler.page_width_pt, layout.pages[1].width_pt);
    assert_eq!(page1_ruler.page_height_pt, layout.pages[1].height_pt);
    assert_eq!(
        base_ruler.for_page(&layout, 999).page_index,
        base_ruler.page_index
    );

    let geom = super::super::DocumentViewportGeometry::from_layout(&layout, 500.0, 1.0, 1.0);
    // When caret page (0) is visible at top scroll (0.0), keep page 0.
    assert_eq!(
        super::super::resolve_pane_ruler_page_index(&geom, 0.0, 600.0, 0),
        0
    );
    // When scrolled directly onto page 1 while caret remains on page 0, resolve page 1.
    let p1_top = geom.pages[1].screen_y_px;
    assert_eq!(
        super::super::resolve_pane_ruler_page_index(&geom, -p1_top, 600.0, 0),
        1
    );
    // Non-finite inputs and empty geometry safely clamp to page 0.
    assert_eq!(
        super::super::resolve_pane_ruler_page_index(&geom, f64::NAN, f64::INFINITY, 0),
        0
    );
    let mut empty_geom = geom.clone();
    empty_geom.pages.clear();
    assert_eq!(
        super::super::resolve_pane_ruler_page_index(&empty_geom, 0.0, 400.0, 0),
        0
    );
}
