use super::*;

#[test]
fn control_drain_invalidates_caches_when_revision_zero_document_replaced() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-ui-inv-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let doc_b = dir.join("b.docx");

    let mut writer = EditorSession::new_blank(SessionConfig::default()).unwrap();
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Opened Page B" }),
        ))
        .unwrap();
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": doc_b.to_string_lossy(), "format": "docx" }),
        ))
        .unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let rev_a = session.snapshot().revision;
    let layout_a = session.ensure_layout().unwrap().clone();
    let mut paint_cache = PagePaintCache::default();
    let opts = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        ..PaintOptions::default()
    };
    paint_cache
        .ensure_painted(rev_a, &layout_a, session.package(), session.fonts(), &opts)
        .unwrap();
    let before_hashes = paint_cache.page_hashes().to_vec();

    let before = ControlPollMarker::capture(&session);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.open").unwrap(),
            json!({ "path": doc_b.to_string_lossy() }),
        ))
        .unwrap();
    assert_eq!(session.snapshot().revision, rev_a);
    assert!(should_invalidate_after_control_drain(&before, &session));

    paint_cache.clear();
    let rev_b = session.snapshot().revision;
    let layout_b = session.ensure_layout().unwrap().clone();
    paint_cache
        .ensure_painted(rev_b, &layout_b, session.package(), session.fonts(), &opts)
        .unwrap();
    assert_ne!(paint_cache.page_hashes(), before_hashes.as_slice());

    let before_new = ControlPollMarker::capture(&session);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.newBlank").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(session.snapshot().revision, rev_b);
    assert!(should_invalidate_after_control_drain(&before_new, &session));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thumbnail_planning_and_lookup_use_paint_list_hash_and_drop_stale_images() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Thumbnail Test" }),
        ))
        .unwrap();
    let rev = session.snapshot().revision;
    let layout = session.ensure_layout().unwrap().clone();
    let mut paint_cache = PagePaintCache::default();
    let opts = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        ..PaintOptions::default()
    };
    paint_cache
        .ensure_painted(rev, &layout, session.package(), session.fonts(), &opts)
        .unwrap();

    let layout_hash = layout.pages[0].content_hash();
    let (page_list, list_hash) = paint_cache.page(0).expect("painted page");
    assert_ne!(
        layout_hash, list_hash,
        "PageLayout::content_hash and PageDisplayList::content_hash differ"
    );

    let mut thumb_cache = ThumbnailCache::default();
    let show_marks = false;

    // Planning schedules page 0 with `list_hash` even though `layout_hash != list_hash`.
    let plans = plan_missing_thumbnails(
        0..layout.pages.len(),
        paint_cache.page_hashes(),
        &thumb_cache,
        show_marks,
    );
    assert_eq!(
        plans,
        vec![ThumbnailRasterPlan {
            page_index: 0,
            list_hash
        }]
    );

    // Rasterize real vello_cpu thumbnail and accept under `list_hash`.
    let key = ThumbnailKey::new(0, list_hash, show_marks);
    assert!(thumb_cache.mark_in_flight(key));
    let req = TileRequest {
        scale_factor: 0.2,
        origin_px: (0, 0),
        width_px: 32,
        height_px: 44,
    };
    let rendered = rasterize_page_tile(
        &page_list,
        &req,
        &FontRegistryGlyphProvider(session.fonts()),
    )
    .expect("rasterize thumbnail");
    let img = rgba_tile_into_render_image(rendered).expect("convert thumbnail");
    assert!(thumb_cache.accept_rasterized(
        key,
        Some(Arc::clone(&img)),
        paint_cache.page_hashes(),
        show_marks,
    ));
    assert!(!thumb_cache.is_in_flight(&key));

    let items = build_thumbnail_items_with_hashes(
        &layout,
        0..layout.pages.len(),
        paint_cache.page_hashes(),
        &thumb_cache,
        show_marks,
    );
    assert_eq!(items.len(), 1);
    assert!(items[0].image.is_some());

    // Stale completion for an outdated hash is rejected cleanly.
    let stale_key = ThumbnailKey::new(0, list_hash ^ 0xFF, show_marks);
    thumb_cache.mark_in_flight(stale_key);
    assert!(!thumb_cache.accept_rasterized(
        stale_key,
        Some(make_synthetic_thumb(7)),
        paint_cache.page_hashes(),
        show_marks,
    ));
    assert!(!thumb_cache.is_in_flight(&stale_key));
    assert!(thumb_cache.take_pending_gpu_drops().is_empty());

    // Pruning drops replaced/stale images into pending GPU drops for `window.drop_image`.
    let replaced = make_synthetic_thumb(99);
    assert!(thumb_cache.accept_rasterized(
        key,
        Some(Arc::clone(&replaced)),
        paint_cache.page_hashes(),
        show_marks,
    ));
    let drops = thumb_cache.take_pending_gpu_drops();
    assert_eq!(drops.len(), 1);
    assert!(Arc::ptr_eq(&drops[0], &img));

    thumb_cache.prune_stale(&[list_hash + 1], show_marks);
    assert!(thumb_cache.is_empty());
    let pruned = thumb_cache.take_pending_gpu_drops();
    assert_eq!(pruned.len(), 1);
    assert!(Arc::ptr_eq(&pruned[0], &replaced));
}

#[test]
fn thumbnail_sidebar_uncapped_virtualizes_pages_past_32_and_distinguishes_formatting_marks() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let base_layout = session.ensure_layout().unwrap().clone();
    let template_page = Arc::clone(&base_layout.pages[0]);
    let layout_200 = rocx_layout::DocumentLayout {
        pages: Arc::from(vec![template_page; 200]),
        ..base_layout.clone()
    };
    let hashes: Vec<u64> = (0..200).map(|i| 5000 + i as u64).collect();

    // Scroll to page 150 (well past the former 32-page cap).
    let scroll_y = 150.0_f32 * THUMBNAIL_ITEM_HEIGHT_PX;
    let range = visible_thumbnail_range(
        layout_200.pages.len(),
        scroll_y,
        736.0,
        THUMBNAIL_ITEM_HEIGHT_PX,
        THUMBNAIL_OVERSCAN_ROWS,
    );
    assert!(range.contains(&150));
    assert!(range.start >= 146 && range.end <= 158);

    let mut thumb_cache = ThumbnailCache::default();
    let key_150_off = ThumbnailKey::new(150, hashes[150], false);
    let key_150_on = ThumbnailKey::new(150, hashes[150], true);
    let img_off = make_synthetic_thumb(11);
    let img_on = make_synthetic_thumb(22);
    thumb_cache.insert(key_150_off, Arc::clone(&img_off));
    thumb_cache.insert(key_150_on, Arc::clone(&img_on));

    // Only missing pages inside `range` are planned for rasterization.
    let plans = plan_missing_thumbnails(range.clone(), &hashes, &thumb_cache, false);
    assert!(!plans.is_empty());
    assert!(plans.iter().all(|p| range.contains(&p.page_index)));
    assert!(!plans.iter().any(|p| p.page_index == 150));

    // Items built for `range` include page 150 with its `show_formatting_marks = false` image.
    let items_off =
        build_thumbnail_items_with_hashes(&layout_200, range.clone(), &hashes, &thumb_cache, false);
    assert_eq!(items_off.len(), range.len());
    let item_150_off = items_off
        .iter()
        .find(|item| item.page_index == 150)
        .expect("page 150 item");
    assert!(Arc::ptr_eq(
        item_150_off.image.as_ref().expect("cached img off"),
        &img_off
    ));

    // Switching `show_formatting_marks = true` picks the distinct cached image.
    let items_on =
        build_thumbnail_items_with_hashes(&layout_200, range.clone(), &hashes, &thumb_cache, true);
    let item_150_on = items_on
        .iter()
        .find(|item| item.page_index == 150)
        .expect("page 150 item");
    assert!(Arc::ptr_eq(
        item_150_on.image.as_ref().expect("cached img on"),
        &img_on
    ));

    // Virtual spacer geometry keeps exact total height for all 200 pages.
    let (top_px, bottom_px) = virtual_thumbnail_spacers(200, &range, THUMBNAIL_ITEM_HEIGHT_PX);
    let rendered_px = (range.len() as f32) * THUMBNAIL_ITEM_HEIGHT_PX;
    assert!((top_px + rendered_px + bottom_px - 200.0 * THUMBNAIL_ITEM_HEIGHT_PX).abs() < 0.1);
}

#[test]
fn navigation_pane_inner_width_and_overscan_respect_dock_detached_and_cache_cap() {
    use rocx_contracts::PaneDockSide;

    use crate::state::ActivePanel;
    use crate::ui::side_panes::{
        DEFAULT_PANE_WIDTH_PX, DetachedPaneState, DetachedWindowBounds, PaneDockLayout,
    };

    let mut layout = PaneDockLayout::default();
    assert!(
        (navigation_pane_inner_width_px(&layout, (1400.0, 900.0)) - (DEFAULT_PANE_WIDTH_PX - 1.0))
            .abs()
            < 0.01
    );

    layout.left = ActivePanel::Navigation;
    layout.left_width_px = 400.0;
    assert!((navigation_pane_inner_width_px(&layout, (1400.0, 900.0)) - 399.0).abs() < 0.01);
    assert_eq!(thumbnail_columns_for_width(389.0), 2);
    assert_eq!(thumbnail_columns_for_width(399.0), 3);

    // Dual-pane viewport clamping narrows Navigation dock when opposite dock also takes budget.
    layout.right = ActivePanel::Styles;
    layout.right_width_px = 520.0;
    let clamped_left = navigation_pane_inner_width_px(&layout, (1000.0, 900.0));
    assert!(clamped_left < 399.0);

    // Docked right & detached navigation widths.
    layout = PaneDockLayout {
        right: ActivePanel::Navigation,
        right_width_px: 520.0,
        ..PaneDockLayout::default()
    };
    assert!((navigation_pane_inner_width_px(&layout, (1400.0, 900.0)) - 519.0).abs() < 0.01);
    assert_eq!(thumbnail_columns_for_width(519.0), 4);

    layout = PaneDockLayout {
        detached: Some(DetachedPaneState {
            panel: ActivePanel::Navigation,
            bounds: DetachedWindowBounds::new(20.0, 20.0, 420.0, 600.0),
            previous_dock: PaneDockSide::Left,
        }),
        ..PaneDockLayout::default()
    };
    assert!((navigation_pane_inner_width_px(&layout, (1400.0, 900.0)) - 418.0).abs() < 0.01);

    // Verify overscan scaling keeps visible + overscan window <= MAX_CACHED_THUMBNAILS (64)
    // even on a 1400px tall viewport across 1..=4 columns.
    let stride = THUMBNAIL_ITEM_HEIGHT_PX + THUMBNAIL_ROW_GAP_PX;
    for cols in 1..=4 {
        let overscan = thumbnail_overscan_rows_for_columns(cols);
        let win = visible_thumbnail_grid_range(200, 1000.0, 1400.0, stride, overscan, cols);
        assert!(
            win.len() <= MAX_CACHED_THUMBNAILS,
            "cols={cols}: window len {} exceeded cache cap {MAX_CACHED_THUMBNAILS}",
            win.len()
        );
    }
}

#[test]
fn thumbnail_sidebar_multi_column_virtualization_aligns_rows_and_spacers() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let base_layout = session.ensure_layout().unwrap().clone();
    let template_page = Arc::clone(&base_layout.pages[0]);
    let layout_200 = rocx_layout::DocumentLayout {
        pages: Arc::from(vec![template_page; 200]),
        ..base_layout
    };
    let hashes: Vec<u64> = (0..200).map(|i| 8000 + i as u64).collect();
    let mut thumb_cache = ThumbnailCache::default();
    thumb_cache.insert(
        ThumbnailKey::new(150, hashes[150], false),
        make_synthetic_thumb(33),
    );

    let row_stride = THUMBNAIL_ITEM_HEIGHT_PX + THUMBNAIL_ROW_GAP_PX;
    for cols in [2_usize, 3, 4] {
        let target_row = 150 / cols;
        let scroll_y = (target_row as f32) * row_stride;
        let overscan = thumbnail_overscan_rows_for_columns(cols);
        let range = visible_thumbnail_grid_range(
            layout_200.pages.len(),
            scroll_y,
            576.0,
            row_stride,
            overscan,
            cols,
        );
        assert!(range.contains(&150));
        assert_eq!(range.start % cols, 0);

        let items = build_thumbnail_items_with_hashes(
            &layout_200,
            range.clone(),
            &hashes,
            &thumb_cache,
            false,
        );
        assert_eq!(items.len(), range.len());
        assert!(
            items
                .iter()
                .any(|it| it.page_index == 150 && it.image.is_some())
        );

        let total_rows = layout_200.pages.len().div_ceil(cols);
        let start_row = range.start / cols;
        let end_row = range.end.div_ceil(cols);
        let (top_px, bottom_px) =
            virtual_thumbnail_grid_spacers(layout_200.pages.len(), &range, row_stride, cols);
        let rendered_px = ((end_row - start_row) as f32) * row_stride;
        assert!((top_px + rendered_px + bottom_px - (total_rows as f32) * row_stride).abs() < 0.1);
    }
}

#[test]
fn chrome_activation_updates_template_state_and_surfaces_error_and_disabled_banners() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-activate-tpl-{nanos}"));
    let profile_dir = dir.join("profile");
    std::fs::create_dir_all(&profile_dir).unwrap();
    let profile = ProfilePaths::from_root(profile_dir);
    std::fs::create_dir_all(profile.templates_dir()).unwrap();

    // Write an updated .dotx template outside trusted templates_dir (PromptUserLocal).
    let outside_tpl = dir.join("Outside.dotx");
    let tpl_base = rocx_store::embedded_default_normal_dotx();
    let tpl_updated = {
        let mut tpl_store = rocx_store::TreePackageStore::new(tpl_base.clone());
        let mut custom_style = rocx_store::StyleDefinition::new(
            rocx_store::StyleKind::Paragraph,
            "CustomBannerStyle",
            "Custom Banner Style",
        );
        custom_style.based_on = Some("Normal".to_owned());
        tpl_store
            .apply_style_op(rocx_store::StyleOp::CreateStyle(custom_style))
            .unwrap();
        tpl_store.package().clone()
    };
    std::fs::write(&outside_tpl, tpl_updated.to_bytes().unwrap()).unwrap();

    // Create document attached to `outside_tpl` via `new_document_from_template`.
    let doc_pkg =
        rocx_store::new_document_from_template(&tpl_base, Some(&outside_tpl), false).unwrap();
    let session = EditorSession::from_package(doc_pkg, None, SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::RequiresUserConsent {
            raw_target: outside_tpl.to_string_lossy().into_owned(),
            local_path: outside_tpl.clone(),
        },
        false,
    );

    let mut cb = NoopChromeCallbacks;

    // Without `confirm: true`, `HostChromeRouter::activate_slot` returns Error and surfaces banner.
    let unconfirmed_res =
        HostChromeRouter::activate_slot(&mut state, "file.updateAttachedTemplate", None, &mut cb);
    assert!(matches!(
        unconfirmed_res,
        ChromeActivationResult::Error { .. }
    ));
    assert!(!apply_chrome_activation_outcome(
        &mut state,
        "file.updateAttachedTemplate",
        &unconfirmed_res
    ));
    assert!(state.chrome.last_status_banner.is_some());

    // Disabled slot surfaces localized disabled banner.
    let disabled_res =
        HostChromeRouter::activate_slot(&mut state, "table.deleteRow", None, &mut cb);
    assert!(matches!(
        disabled_res,
        ChromeActivationResult::Disabled { .. }
    ));
    apply_chrome_activation_outcome(&mut state, "table.deleteRow", &disabled_res);
    assert!(state.chrome.last_status_banner.is_some());

    // Wired design.themes slot activates cleanly.
    let theme_res =
        HostChromeRouter::activate_slot(&mut state, "design.themes", Some(json!("Facet")), &mut cb);
    assert!(matches!(
        theme_res,
        ChromeActivationResult::Executed { changed: true, .. }
    ));

    // Backstage payload passes `confirm: true` (+ `templatesDir`), succeeds, clears consent & banner.
    let payload = backstage_update_template_payload(&profile, state.session.sandbox());
    assert_eq!(payload["confirm"], json!(true));
    let ok_res = HostChromeRouter::activate_slot(
        &mut state,
        "file.updateAttachedTemplate",
        Some(payload),
        &mut cb,
    );
    assert!(matches!(
        ok_res,
        ChromeActivationResult::Executed { changed: true, .. }
    ));
    assert!(apply_chrome_activation_outcome(
        &mut state,
        "file.updateAttachedTemplate",
        &ok_res
    ));
    assert_eq!(
        state.template_update,
        TemplateUpdateOutcome::NoAttachedTemplate
    );
    assert!(state.dismissed_banners.template_consent);
    assert!(state.chrome.last_status_banner.is_none());
    assert!(rocx_store::get_style(state.session.package(), "CustomBannerStyle").is_some());

    // F10 activates Classic menus only when no modal dialog or Backstage is open.
    state.chrome.chrome_mode = rocx_commands::ChromeMode::ClassicMenus;
    state.chrome.backstage_open = false;
    state.chrome.active_dialog = ActiveDialog::None;
    assert!(super::super::should_activate_classic_f10(&state.chrome));
    state.chrome.active_dialog = ActiveDialog::Print;
    assert!(!super::super::should_activate_classic_f10(&state.chrome));
    state.chrome.active_dialog = ActiveDialog::None;
    state.chrome.backstage_open = true;
    assert!(!super::super::should_activate_classic_f10(&state.chrome));

    // Disabled import stays blocked without launching file picker and records reason.
    let mut ro_pkg = state.session.package().clone();
    rocx_store::ensure_settings_part(&mut ro_pkg).unwrap();
    let prot = rocx_store::OoxmlElement {
        id: rocx_contracts::NodeId(0),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: Arc::from("documentProtection"),
        meta: None,
        attributes: Box::new([
            rocx_store::OoxmlAttribute::new(
                rocx_store::XmlNamespace::Wml,
                Arc::from("edit"),
                Some(Arc::from("w")),
                "readOnly",
            ),
            rocx_store::OoxmlAttribute::new(
                rocx_store::XmlNamespace::Wml,
                Arc::from("enforcement"),
                Some(Arc::from("w")),
                "1",
            ),
        ]),
        children: Box::new([]),
    };
    rocx_store::upsert_settings_element(&mut ro_pkg, "documentProtection", Some(prot)).unwrap();
    let ro_bytes = ro_pkg.to_bytes().unwrap();
    let (ro_reloaded, _) =
        rocx_store::OoxmlPackage::from_bytes(&ro_bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    let ro_session =
        EditorSession::from_package(ro_reloaded, None, SessionConfig::default()).unwrap();
    let mut ro_state = DocumentWindowState::from_startup(
        ro_session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert!(!super::super::can_open_import_styles_picker(&mut ro_state));
    assert!(ro_state.chrome.last_status_banner.is_some());

    for locale in rocx_i18n::Locale::ALL {
        let cat = rocx_i18n::catalog(locale);
        let msg = cat.translate("desktop.layoutUnavailable");
        assert!(cat.get("desktop.layoutUnavailable").is_some() && !msg.starts_with("??"));
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn form_validate_all_slot_sets_status_banner_and_keeps_it_through_activation_outcome() {
    let dir = std::env::temp_dir().join("rocx-validate-all-banner-test");
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(&dir);
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "plainText",
                "alias": "ContactEmail",
                "required": true,
                "validation": { "type": "email" },
                "inline": false
            }),
        ))
        .unwrap();

    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut cb = NoopChromeCallbacks;
    let res = HostChromeRouter::activate_slot(&mut state, "form.validateAll", None, &mut cb);
    assert!(matches!(
        res,
        ChromeActivationResult::Executed {
            slot_id: "form.validateAll",
            changed: false
        }
    ));
    let err_banner = state
        .chrome
        .last_status_banner
        .clone()
        .expect("form.validateAll must surface error status banner");
    assert!(err_banner.contains('1') && err_banner.contains("ContactEmail"));
    assert_eq!(
        state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Error
    );

    let _ = super::super::apply_chrome_activation_outcome(&mut state, "form.validateAll", &res);
    assert_eq!(
        state.chrome.last_status_banner.as_deref(),
        Some(err_banner.as_str())
    );
    assert_eq!(
        state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Error
    );

    let sdt_id = rocx_store::list_document_content_controls(state.session.package())[0].sdt_id;
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.setContentControlValue").unwrap(),
            json!({ "sdtId": sdt_id.0, "value": "alice@example.org" }),
        ))
        .unwrap();
    let ok_res = HostChromeRouter::activate_slot(&mut state, "form.validateAll", None, &mut cb);
    let ok_banner = state
        .chrome
        .last_status_banner
        .clone()
        .expect("valid form.validateAll must surface passed status banner");
    assert!(ok_banner.contains('1') && ok_banner != err_banner);
    assert_eq!(
        state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Success
    );
    let _ = super::super::apply_chrome_activation_outcome(&mut state, "form.validateAll", &ok_res);
    assert_eq!(
        state.chrome.last_status_banner.as_deref(),
        Some(ok_banner.as_str())
    );
    assert_eq!(
        state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Success
    );

    let disabled_res = ChromeActivationResult::Disabled {
        slot_id: "edit.copy",
        reason_key: "",
        reason: "Disabled test".to_owned(),
    };
    let _ = super::super::apply_chrome_activation_outcome(&mut state, "edit.copy", &disabled_res);
    assert_eq!(
        state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Warning
    );

    let error_res = ChromeActivationResult::Error {
        slot_id: "edit.copy",
        message: "Error test".to_owned(),
    };
    let _ = super::super::apply_chrome_activation_outcome(&mut state, "edit.copy", &error_res);
    assert_eq!(
        state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Error
    );

    let executed_res = ChromeActivationResult::Executed {
        slot_id: "edit.copy",
        changed: false,
    };
    let _ = super::super::apply_chrome_activation_outcome(&mut state, "edit.copy", &executed_res);
    assert!(state.chrome.last_status_banner.is_none());
    assert_eq!(
        state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Error
    );
    assert!(super::super::should_scroll_after_navigation_slot(
        "form.nextField"
    ));
    assert!(super::super::should_scroll_after_navigation_slot(
        "form.prevField"
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backstage_open_close_focus_transitions_focus_root_on_open_and_canvas_on_close() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    let mut loaded = true;

    // Clicking File opens Backstage on Overview and requests root focus so Esc arrives reliably.
    chrome.backstage_section = crate::state::BackstageSection::Export;
    let on_open = select_ribbon_tab_state(&mut chrome, "file", &mut loaded);
    assert!(chrome.backstage_open);
    assert_eq!(
        chrome.backstage_section,
        crate::state::BackstageSection::Overview
    );
    assert!(!loaded);
    assert_eq!(on_open, Some(BackstageFocusTarget::WorkspaceRoot));

    // Pressing Esc from Export closes Backstage, resets section to Overview, and restores canvas focus.
    chrome.backstage_section = crate::state::BackstageSection::Export;
    let (handled_esc, on_esc) = handle_workspace_escape_state(&mut chrome);
    assert!(handled_esc);
    assert!(!chrome.backstage_open);
    assert_eq!(
        chrome.backstage_section,
        crate::state::BackstageSection::Overview
    );
    assert_eq!(on_esc, Some(BackstageFocusTarget::Canvas));

    // Re-open via File, switch to Export, then close by selecting Tools tab -> resets section and restores canvas focus.
    let _ = select_ribbon_tab_state(&mut chrome, "file", &mut loaded);
    assert!(chrome.backstage_open);
    chrome.backstage_section = crate::state::BackstageSection::Export;
    let on_tab_click = select_ribbon_tab_state(&mut chrome, "tools", &mut loaded);
    assert!(!chrome.backstage_open);
    assert_eq!(
        chrome.backstage_section,
        crate::state::BackstageSection::Overview
    );
    assert_eq!(chrome.active_ribbon_tab, "tools");
    assert_eq!(on_tab_click, Some(BackstageFocusTarget::Canvas));

    // Selecting another tab when Backstage is already closed returns no forced focus switch.
    assert_eq!(
        select_ribbon_tab_state(&mut chrome, "home", &mut loaded),
        None
    );

    // Esc still dismisses transient non-recovery/non-unsaved dialogs when Backstage is closed.
    chrome.active_dialog = ActiveDialog::About;
    let (handled_dlg, dlg_focus) = handle_workspace_escape_state(&mut chrome);
    assert!(handled_dlg);
    assert_eq!(chrome.active_dialog, ActiveDialog::None);
    assert_eq!(dlg_focus, None);

    // Save-loss prompts own their own Esc/on_close cleanup so workspace Esc leaves them active.
    for loss_dlg in [
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
    ] {
        chrome.active_dialog = loss_dlg;
        let (handled_loss, _) = handle_workspace_escape_state(&mut chrome);
        assert!(!handled_loss);
        assert_eq!(chrome.active_dialog, loss_dlg);
    }

    let clean_save = super::super::SaveOutcome {
        path: std::path::PathBuf::from("clean.odt"),
        synced_from_markdown: false,
        synced_from_odt: false,
        stripped_categories: Vec::new(),
    };
    assert_eq!(super::super::post_save_status_banner_key(&clean_save), None);

    let odt_synced = super::super::SaveOutcome {
        path: std::path::PathBuf::from("stripped.odt"),
        synced_from_markdown: false,
        synced_from_odt: true,
        stripped_categories: vec!["mathEquations".to_owned()],
    };
    assert_eq!(
        super::super::post_save_status_banner_key(&odt_synced),
        Some("odtSave.savedStrippedBanner")
    );

    let md_synced = super::super::SaveOutcome {
        path: std::path::PathBuf::from("stripped.md"),
        synced_from_markdown: true,
        synced_from_odt: false,
        stripped_categories: vec!["colorsAndHighlighting".to_owned()],
    };
    assert_eq!(
        super::super::post_save_status_banner_key(&md_synced),
        Some("markdownSave.savedStrippedBanner")
    );
}
