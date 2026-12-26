use super::*;

#[test]
fn split_view_heights_clamp_ratios_and_route_active_pane_focus() {
    use crate::state::SplitPaneFocus;

    // 0.0 and NaN safely default to 0.50; 0.20..=0.80 clamp; small/zero viewports stay non-negative.
    assert_eq!(
        super::super::compute_split_heights(806.0, 0.0, 6.0),
        (400.0, 400.0)
    );
    assert_eq!(
        super::super::compute_split_heights(806.0, f32::NAN, 6.0),
        (400.0, 400.0)
    );
    assert_eq!(
        super::super::compute_split_heights(806.0, 0.20, 6.0),
        (160.0, 640.0)
    );
    assert_eq!(
        super::super::compute_split_heights(806.0, 0.50, 6.0),
        (400.0, 400.0)
    );
    assert_eq!(
        super::super::compute_split_heights(806.0, 0.80, 6.0),
        (640.0, 160.0)
    );
    assert_eq!(
        super::super::compute_split_heights(806.0, 1.0, 6.0),
        (640.0, 160.0)
    );
    assert_eq!(
        super::super::compute_split_heights(4.0, 0.50, 6.0),
        (0.0, 0.0)
    );
    assert_eq!(
        super::super::compute_split_heights(0.0, 0.50, 6.0),
        (0.0, 0.0)
    );

    // Scroll handle routing switches active pane without disturbing opposite pane offset.
    let top_scroll = gpui_kit::ScrollHandle::new();
    let bottom_scroll = gpui_kit::ScrollHandle::new();
    top_scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-120.0)));
    bottom_scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-480.0)));

    let routed_top = super::super::select_split_scroll_handle(
        true,
        SplitPaneFocus::Top,
        &top_scroll,
        &bottom_scroll,
    );
    assert_eq!(f32::from(routed_top.offset().y), -120.0);

    let routed_bottom = super::super::select_split_scroll_handle(
        true,
        SplitPaneFocus::Bottom,
        &top_scroll,
        &bottom_scroll,
    );
    assert_eq!(f32::from(routed_bottom.offset().y), -480.0);
    routed_bottom.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-600.0)));
    assert_eq!(f32::from(top_scroll.offset().y), -120.0);
    assert_eq!(f32::from(bottom_scroll.offset().y), -600.0);
}

#[test]
fn split_bottom_pane_geometry_and_textbox_badges_respect_bottom_dimensions_and_bands() {
    use std::collections::BTreeMap;

    use rocx_contracts::PageSpreadMode;

    use crate::ui::canvas::{DocumentViewportGeometry, RULER_THICKNESS_PX, ViewportLayoutConfig};
    use crate::ui::canvas_interaction::extract_visible_textbox_badges;

    let bot_scroll = gpui_kit::ScrollHandle::new();
    assert_eq!(
        super::super::resolve_split_bottom_dimensions(&bot_scroll, 980.0, 600.0, true),
        (980.0 + RULER_THICKNESS_PX, 300.0)
    );
    assert_eq!(
        super::super::resolve_split_bottom_dimensions(&bot_scroll, 980.0, 600.0, false),
        (980.0, 300.0)
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let header_p = session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("insert.headerFooter").unwrap(),
            serde_json::json!({
                "action": "enter",
                "kind": "header",
                "type": "default",
                "sectionIndex": 0,
                "createIfMissing": true
            }),
        ))
        .is_ok();
    assert!(header_p);
    let h_tb1 = session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("insert.textBox").unwrap(),
            serde_json::json!({ "widthEmu": 914_400, "heightEmu": 228_600, "text": "Header box" }),
        ))
        .unwrap();
    let h_tb2 = session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("insert.textBox").unwrap(),
            serde_json::json!({ "widthEmu": 914_400, "heightEmu": 228_600 }),
        ))
        .unwrap();
    let h_id1 = h_tb1.data["drawingId"].as_u64().unwrap();
    let h_id2 = h_tb2.data["drawingId"].as_u64().unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("shape.linkTextBox").unwrap(),
            serde_json::json!({ "sourceDrawingId": h_id1, "targetDrawingId": h_id2 }),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("insert.headerFooter").unwrap(),
            serde_json::json!({ "action": "close" }),
        ))
        .unwrap();
    let b_tb1 = session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("insert.textBox").unwrap(),
            serde_json::json!({ "widthEmu": 914_400, "heightEmu": 457_200, "text": "Body box" }),
        ))
        .unwrap();
    let b_tb2 = session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("insert.textBox").unwrap(),
            serde_json::json!({ "widthEmu": 914_400, "heightEmu": 457_200 }),
        ))
        .unwrap();
    let b_id1 = b_tb1.data["drawingId"].as_u64().unwrap();
    let b_id2 = b_tb2.data["drawingId"].as_u64().unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("shape.linkTextBox").unwrap(),
            serde_json::json!({ "sourceDrawingId": b_id1, "targetDrawingId": b_id2 }),
        ))
        .unwrap();

    let layout = session.ensure_layout().unwrap().clone();
    let full_geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let full_band: BTreeMap<usize, (f64, f64)> = full_geom
        .pages
        .iter()
        .map(|p| (p.page_index, (p.visible_y_min_pt, p.visible_y_max_pt)))
        .collect();
    let full_badges = extract_visible_textbox_badges(&layout, &[0], &full_band, 1.0);
    assert!(full_badges.iter().any(|b| b.drawing_id.0 == h_id1));
    assert!(full_badges.iter().any(|b| b.drawing_id.0 == b_id1));

    // Simulate Hide Whitespace / banded bottom-pane geometry clipping header margin out.
    let hide_cfg = ViewportLayoutConfig {
        spread_mode: PageSpreadMode::SinglePage,
        hide_whitespace: true,
        is_rtl: false,
        forced_columns: None,
    };
    let bot_geom =
        DocumentViewportGeometry::from_layout_with_config(&layout, 1020.0, 1.0, 1.0, hide_cfg);
    assert!((bot_geom.total_width_px - 1020.0).abs() < 1e-6);
    let bot_band: BTreeMap<usize, (f64, f64)> = bot_geom
        .pages
        .iter()
        .map(|p| (p.page_index, (p.visible_y_min_pt, p.visible_y_max_pt)))
        .collect();
    let bot_badges = extract_visible_textbox_badges(&layout, &[0], &bot_band, 1.0);
    assert!(
        !bot_badges
            .iter()
            .any(|b| b.drawing_id.0 == h_id1 || b.drawing_id.0 == h_id2),
        "off-band header linked textbox badges must be excluded when header margin is clipped"
    );
    assert!(
        bot_badges.iter().any(|b| b.drawing_id.0 == b_id1),
        "in-band body linked textbox badge must be retained"
    );
}

#[test]
fn read_mode_blocks_canvas_editing_and_escape_exits_full_screen() {
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-read-mode-escape-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert!(!super::super::canvas_interaction::is_canvas_read_only(
        &state.session
    ));
    assert!(super::super::canvas::canvas_accepts_text_input(
        &state.session
    ));

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::WebLayout);
    state.sync_chrome_from_session();

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    state.sync_chrome_from_session();
    assert!(super::super::canvas_interaction::is_canvas_read_only(
        &state.session
    ));
    assert!(!super::super::canvas::canvas_accepts_text_input(
        &state.session
    ));
    assert_eq!(
        state.chrome.pre_read_view_mode,
        rocx_contracts::DocumentViewMode::WebLayout
    );

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintPreview);
    state.sync_chrome_from_session();
    assert!(super::super::canvas_interaction::is_canvas_read_only(
        &state.session
    ));
    assert!(!super::super::canvas::canvas_accepts_text_input(
        &state.session
    ));

    // Escape exits Full-Screen first, then ReadMode/PrintPreview restoring pre_read_view_mode.
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    state.session.set_full_screen(true);
    state.sync_chrome_from_session();
    let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;

    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.full_screen());
    assert!(!state.chrome.full_screen);
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::ReadMode
    );

    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::WebLayout
    );
}

#[test]
fn split_view_suspends_in_read_and_preview_and_restores_in_edit_modes() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!super::super::is_split_view_rendered(&session));

    session.set_split_view(true);
    assert!(super::super::is_split_view_rendered(&session));

    for suspended in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::Outline,
    ] {
        session.set_view_mode(suspended);
        assert!(session.split_view());
        assert!(
            !super::super::is_split_view_rendered(&session),
            "{suspended:?}"
        );
    }

    for editable in [
        rocx_contracts::DocumentViewMode::PrintLayout,
        rocx_contracts::DocumentViewMode::WebLayout,
        rocx_contracts::DocumentViewMode::Draft,
    ] {
        session.set_view_mode(editable);
        assert!(session.split_view());
        assert!(
            super::super::is_split_view_rendered(&session),
            "{editable:?}"
        );
    }

    assert!(
        (super::super::compute_split_ratio_from_pointer(100.0, 800.0, 500.0) - 0.50).abs() < 1e-6
    );
    assert!(
        (super::super::compute_split_ratio_from_pointer(100.0, 800.0, 50.0) - 0.20).abs() < 1e-6
    );
    assert!(
        (super::super::compute_split_ratio_from_pointer(100.0, 800.0, 1200.0) - 0.80).abs() < 1e-6
    );
    assert!(
        (super::super::compute_split_ratio_from_pointer(100.0, 0.0, 500.0) - 0.50).abs() < 1e-6
    );
    assert!(
        (super::super::compute_split_ratio_from_pointer(100.0, 800.0, f32::NAN) - 0.50).abs()
            < 1e-6
    );

    // Side-by-side split suspends in Read/Preview/Outline and restores in editable modes.
    let mut sbs_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(
        super::super::rendered_split_view_mode(&sbs_session),
        rocx_contracts::SplitViewMode::None
    );
    sbs_session.set_split_view_mode(rocx_contracts::SplitViewMode::SideBySide);
    assert_eq!(
        super::super::rendered_split_view_mode(&sbs_session),
        rocx_contracts::SplitViewMode::SideBySide
    );
    for suspended in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::Outline,
    ] {
        sbs_session.set_view_mode(suspended);
        assert_eq!(
            super::super::rendered_split_view_mode(&sbs_session),
            rocx_contracts::SplitViewMode::None
        );
    }
    sbs_session.set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    assert_eq!(
        super::super::rendered_split_view_mode(&sbs_session),
        rocx_contracts::SplitViewMode::SideBySide
    );

    let sec_scroll = gpui_kit::ScrollHandle::new();
    assert_eq!(
        super::super::resolve_split_side_by_side_dimensions(
            &sec_scroll,
            super::super::SideBySideFallbackDims {
                container_w_px: 1006.0,
                split_ratio: 0.50,
                splitter_px: 6.0,
                primary_vp_w: 462.0,
                primary_vp_h: 700.0,
                show_ruler: true,
            },
        ),
        (
            500.0
                - crate::ui::canvas::RULER_THICKNESS_PX
                - crate::ui::canvas::SCROLLBAR_THICKNESS_PX,
            700.0
        )
    );
    assert_eq!(
        super::super::resolve_split_side_by_side_dimensions(
            &sec_scroll,
            super::super::SideBySideFallbackDims {
                container_w_px: 1006.0,
                split_ratio: 0.30,
                splitter_px: 6.0,
                primary_vp_w: 280.0,
                primary_vp_h: 700.0,
                show_ruler: false,
            },
        ),
        (700.0 - crate::ui::canvas::SCROLLBAR_THICKNESS_PX, 700.0)
    );
    assert_eq!(
        super::super::resolve_split_side_by_side_dimensions(
            &sec_scroll,
            super::super::SideBySideFallbackDims {
                container_w_px: 0.0,
                split_ratio: 0.50,
                splitter_px: 6.0,
                primary_vp_w: 400.0,
                primary_vp_h: 0.0,
                show_ruler: true,
            },
        ),
        (400.0, 1.0)
    );

    // Disabling DesktopPublishing closes SideBySide split mode cleanly.
    let profile =
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-sbs-feature-visibility-test"));
    let mut sbs_state = DocumentWindowState::from_startup(
        sbs_session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    sbs_state.chrome.feature_visibility = crate::feature_groups::FeatureVisibility::minimal();
    sbs_state.reconcile_hidden_features();
    assert_eq!(
        sbs_state.session.split_view_mode(),
        rocx_contracts::SplitViewMode::None
    );
    assert!(!sbs_state.chrome.split_view);
}

#[test]
fn escape_priority_closes_dialog_find_fullscreen_readmode_in_order() {
    use crate::state::ActivePanel;
    use crate::ui::ribbon::NavigationTabKind;

    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-escape-priority-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state
        .session
        .set_chrome_mode(rocx_commands::ChromeMode::ClassicMenus);
    state.sync_chrome_from_session();
    assert!(super::super::should_activate_classic_f10(&state.chrome));

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::Draft);
    state.sync_chrome_from_session();
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    state.session.set_full_screen(true);
    state.sync_chrome_from_session();
    assert!(!super::super::should_activate_classic_f10(&state.chrome));

    state.chrome.active_panel = ActivePanel::Navigation;
    let mut nav_tab = NavigationTabKind::Find;
    state.chrome.active_dialog = ActiveDialog::About;

    // 1. Modal dialog closes first.
    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(state.chrome.active_panel, ActivePanel::Navigation);
    assert!(state.session.full_screen());

    // 2. Find navigation pane closes second.
    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::None);
    assert!(state.session.full_screen());

    // 3. Full-Screen exits third.
    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.full_screen());
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::ReadMode
    );

    // 4. ReadMode exits fourth, restoring Draft.
    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::Draft
    );
    assert!(super::super::should_activate_classic_f10(&state.chrome));

    // 5. Nothing left to exit -> returns false.
    assert!(!super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
}

#[test]
fn print_preview_enforces_print_layout_strips_marks_restores_prior_view_and_skips_persisting() {
    let root = std::env::temp_dir().join("rocx-print-preview-state-test");
    let _ = std::fs::remove_dir_all(&root);
    let profile = ProfilePaths::from_root(root.clone());
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    state.chrome.show_paragraph_marks = true;
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::WebLayout);
    state.sync_chrome_from_session();

    // Normal mode preserves paragraph marks.
    assert!(super::super::canvas_paint_options(&state).show_formatting_marks);

    // Enter PrintPreview from WebLayout.
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintPreview);
    state.sync_chrome_from_session();
    assert_eq!(
        state.chrome.print_preview.previous_view_mode,
        rocx_contracts::DocumentViewMode::WebLayout
    );
    assert!(!super::super::should_activate_classic_f10(&state.chrome));

    // PaintOptions strip formatting marks, squiggles, and selection.
    let opts = super::super::canvas_paint_options(&state);
    assert!(!opts.show_formatting_marks);
    assert!(!opts.include_proofing_squiggles);
    assert!(opts.include_selection_highlights.is_empty());

    // Persisting settings while in PrintPreview must NOT save PrintPreview as startup view_mode.
    state.sync_and_persist_settings().unwrap();
    assert_eq!(
        state.settings.view_mode,
        rocx_contracts::DocumentViewMode::WebLayout
    );
    let reloaded = DesktopSettings::load(&state.profile.settings_path()).unwrap();
    assert_eq!(
        reloaded.view_mode,
        rocx_contracts::DocumentViewMode::WebLayout
    );

    // Escape exits PrintPreview and restores WebLayout.
    let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;
    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::WebLayout
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn backstage_template_paths_places_normal_first_and_synthesizes_embedded_fallback_when_absent() {
    use std::path::PathBuf;

    let absent = super::super::order_backstage_template_paths(&[
        PathBuf::from("Alpha.dotx"),
        PathBuf::from("Beta.dotx"),
    ]);
    assert_eq!(
        absent,
        vec![
            None,
            Some(PathBuf::from("Alpha.dotx")),
            Some(PathBuf::from("Beta.dotx")),
        ]
    );

    let with_normal = super::super::order_backstage_template_paths(&[
        PathBuf::from("Alpha.dotx"),
        PathBuf::from("Normal.dotx"),
        PathBuf::from("Zeta.dotx"),
    ]);
    assert_eq!(
        with_normal,
        vec![
            Some(PathBuf::from("Normal.dotx")),
            Some(PathBuf::from("Alpha.dotx")),
            Some(PathBuf::from("Zeta.dotx")),
        ]
    );
}

#[test]
fn backstage_template_card_subtitle_formats_builtin_gallery_metadata_and_preserves_custom_paths() {
    use std::path::PathBuf;

    let templates = PathBuf::from("Profile").join("Templates");
    let en_resume = templates.join("en").join("Modern-Resume.dotx");
    assert_eq!(
        super::super::backstage_template_card_subtitle(&en_resume, "en"),
        "Career · Letter"
    );

    let de_resume = templates.join("de").join("Moderner-Lebenslauf.dotx");
    assert_eq!(
        super::super::backstage_template_card_subtitle(&de_resume, "de"),
        "Karriere · A4"
    );

    let ja_cert = templates.join("ja").join("表彰状.dotx");
    assert_eq!(
        super::super::backstage_template_card_subtitle(&ja_cert, "ja"),
        "表彰 · A4 横"
    );

    let custom = templates.join("en").join("MyCustom.dotx");
    assert_eq!(
        super::super::backstage_template_card_subtitle(&custom, "en"),
        custom.display().to_string()
    );
}

#[test]
fn live_preview_paint_and_tile_caches_remain_isolated_from_committed_tiles() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, RevisionId};

    use crate::tile_cache::{PagePaintCache, TileCache, TileKey};
    use crate::ui::live_preview::{LivePreviewState, LivePreviewTarget};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Live preview cache isolation" }),
        ))
        .expect("insert text");
    session.ensure_layout().expect("layout");

    let committed_rev = session.snapshot().revision;
    let committed_layout = session.cached_layout().cloned().expect("layout");
    let mut committed_paint = PagePaintCache::default();
    let paint_opts =
        crate::ui::print_preview::print_preview_paint_options(super::super::Rgba8::WHITE);
    committed_paint
        .ensure_painted(
            committed_rev,
            &committed_layout,
            session.package(),
            session.fonts(),
            &paint_opts,
        )
        .expect("paint committed");
    let committed_hash = committed_paint.page_hashes()[0];
    let mut committed_tiles = TileCache::default();
    let committed_key = TileKey {
        page_index: 0,
        content_hash: committed_hash,
        scale_key_milli: 1000,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    let dummy_rgba = image::RgbaImage::from_raw(2, 2, vec![255; 16]).expect("rgba");
    let dummy_img = std::sync::Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(
        dummy_rgba,
    )]));
    committed_tiles.insert_image(committed_key, 16, dummy_img);

    let mut live_preview = LivePreviewState::default();
    assert!(live_preview.apply(
        &session,
        LivePreviewTarget::TextColor {
            hex: Some("C00000".to_owned()),
        },
    ));
    let prev_pkg = live_preview.preview_package.as_ref().expect("preview pkg");
    let prev_layout = live_preview
        .preview_layout
        .as_ref()
        .expect("preview layout");
    let mut preview_paint = PagePaintCache::default();
    preview_paint
        .ensure_painted(
            RevisionId(live_preview.preview_generation),
            prev_layout,
            prev_pkg,
            session.fonts(),
            &paint_opts,
        )
        .expect("paint preview");
    assert_ne!(preview_paint.page_hashes()[0], committed_hash);

    let mut preview_tiles = TileCache::with_budget(16 * 1024 * 1024);
    assert!(live_preview.clear());
    preview_paint.clear();
    preview_tiles.clear();

    // Committed tiles and hashes stay completely warm for instant restoration.
    assert!(committed_tiles.contains(&committed_key));
    assert_eq!(committed_paint.page_hashes()[0], committed_hash);
}

#[test]
fn root_workspace_view_shortcuts_ignore_open_backstage_and_dialogs() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let profile =
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-root-shortcut-guard-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    let ks_fullscreen = Keystroke {
        modifiers: ctrl_shift,
        key: "j".to_owned(),
        key_char: None,
    };
    let ks_print_preview = Keystroke {
        modifiers: ctrl_shift,
        key: "o".to_owned(),
        key_char: None,
    };

    // Closed Backstage & no dialog -> both workspace shortcuts resolve.
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_fullscreen,
            KeyPlatform::Windows
        ),
        Some("view.fullScreen")
    );
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_print_preview,
            KeyPlatform::Windows
        ),
        Some("view.printPreview")
    );

    // Open Backstage -> both blocked.
    state.chrome.backstage_open = true;
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_fullscreen,
            KeyPlatform::Windows
        ),
        None
    );
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_print_preview,
            KeyPlatform::Windows
        ),
        None
    );

    // Closed Backstage + open modal dialog -> both blocked.
    state.chrome.backstage_open = false;
    state.chrome.active_dialog = ActiveDialog::About;
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_fullscreen,
            KeyPlatform::Windows
        ),
        None
    );
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_print_preview,
            KeyPlatform::Windows
        ),
        None
    );
    state.chrome.active_dialog = ActiveDialog::FindReplace { replace: false };
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_print_preview,
            KeyPlatform::Windows
        ),
        None
    );

    // Non-root shortcuts (e.g., Ctrl+B) are ignored regardless of dialog state.
    state.chrome.active_dialog = ActiveDialog::None;
    let ks_bold = Keystroke {
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        key: "b".to_owned(),
        key_char: None,
    };
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_bold,
            KeyPlatform::Windows
        ),
        None
    );
}
