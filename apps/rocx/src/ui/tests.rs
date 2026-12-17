use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::RenderImage;
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
use rocx_store::TemplateUpdateOutcome;
use serde_json::json;

use super::{
    BackstageFocusTarget, ControlPollMarker, PageDirection, ReviewUiCache,
    THUMBNAIL_ITEM_HEIGHT_PX, THUMBNAIL_OVERSCAN_ROWS, ThumbnailRasterPlan,
    apply_chrome_activation_outcome, build_thumbnail_items_with_hashes,
    handle_workspace_escape_state, navigation_pane_inner_width_px, page_scroll_offset,
    plan_missing_thumbnails, reveal_axis_offset, select_ribbon_tab_state,
    should_invalidate_after_control_drain, thumbnail_overscan_rows_for_columns,
};
use crate::chrome_router::{
    ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks, localized_command_error,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::{ActiveDialog, DesktopChromeState, DocumentWindowState};
use crate::tile_cache::{
    MAX_CACHED_THUMBNAILS, PagePaintCache, ThumbnailCache, ThumbnailKey,
    rgba_tile_into_render_image, visible_thumbnail_grid_range, visible_thumbnail_range,
};
use crate::ui::ribbon::{
    THUMBNAIL_ROW_GAP_PX, backstage_update_template_payload, thumbnail_columns_for_width,
    virtual_thumbnail_grid_spacers, virtual_thumbnail_spacers,
};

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

fn make_synthetic_thumb(fill: u8) -> Arc<RenderImage> {
    let bytes = vec![fill; 16 * 16 * 4];
    let buffer = image::RgbaImage::from_raw(16, 16, bytes).expect("rgba buffer");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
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
    assert!(super::should_activate_classic_f10(&state.chrome));
    state.chrome.active_dialog = ActiveDialog::Print;
    assert!(!super::should_activate_classic_f10(&state.chrome));
    state.chrome.active_dialog = ActiveDialog::None;
    state.chrome.backstage_open = true;
    assert!(!super::should_activate_classic_f10(&state.chrome));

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
    assert!(!super::can_open_import_styles_picker(&mut ro_state));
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

    let _ = super::apply_chrome_activation_outcome(&mut state, "form.validateAll", &res);
    assert_eq!(
        state.chrome.last_status_banner.as_deref(),
        Some(err_banner.as_str())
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
    let _ = super::apply_chrome_activation_outcome(&mut state, "form.validateAll", &ok_res);
    assert_eq!(
        state.chrome.last_status_banner.as_deref(),
        Some(ok_banner.as_str())
    );
    assert!(super::should_scroll_after_navigation_slot("form.nextField"));
    assert!(super::should_scroll_after_navigation_slot("form.prevField"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backstage_open_close_focus_transitions_focus_root_on_open_and_canvas_on_close() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    let mut loaded = true;

    // Clicking File opens Backstage and requests root focus so Esc arrives reliably.
    let on_open = select_ribbon_tab_state(&mut chrome, "file", &mut loaded);
    assert!(chrome.backstage_open);
    assert!(!loaded);
    assert_eq!(on_open, Some(BackstageFocusTarget::WorkspaceRoot));

    // Pressing Esc closes Backstage and restores canvas focus.
    let (handled_esc, on_esc) = handle_workspace_escape_state(&mut chrome);
    assert!(handled_esc);
    assert!(!chrome.backstage_open);
    assert_eq!(on_esc, Some(BackstageFocusTarget::Canvas));

    // Re-open via File, then close by selecting another Ribbon tab -> restores canvas focus.
    let _ = select_ribbon_tab_state(&mut chrome, "file", &mut loaded);
    assert!(chrome.backstage_open);
    let on_tab_click = select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
    assert!(!chrome.backstage_open);
    assert_eq!(chrome.active_ribbon_tab, "insert");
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

    let clean_save = super::SaveOutcome {
        path: std::path::PathBuf::from("clean.odt"),
        synced_from_markdown: false,
        synced_from_odt: false,
        stripped_categories: Vec::new(),
    };
    assert_eq!(super::post_save_status_banner_key(&clean_save), None);

    let odt_synced = super::SaveOutcome {
        path: std::path::PathBuf::from("stripped.odt"),
        synced_from_markdown: false,
        synced_from_odt: true,
        stripped_categories: vec!["mathEquations".to_owned()],
    };
    assert_eq!(
        super::post_save_status_banner_key(&odt_synced),
        Some("odtSave.savedStrippedBanner")
    );

    let md_synced = super::SaveOutcome {
        path: std::path::PathBuf::from("stripped.md"),
        synced_from_markdown: true,
        synced_from_odt: false,
        stripped_categories: vec!["colorsAndHighlighting".to_owned()],
    };
    assert_eq!(
        super::post_save_status_banner_key(&md_synced),
        Some("markdownSave.savedStrippedBanner")
    );
}

#[test]
fn control_poll_marker_skips_unchanged_polls_and_tracks_pending_props_and_locale() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let baseline = ControlPollMarker::capture(&session);
    assert!(baseline.requires_save_as);

    // Read-only wordCount command must leave ControlPollMarker identical (no spurious redraw).
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.wordCount").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(ControlPollMarker::capture(&session), baseline);

    // Collapsed bold toggle updates pending_run_props without moving RevisionId -> marker changes.
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({}),
        ))
        .unwrap();
    let after_bold = ControlPollMarker::capture(&session);
    assert_ne!(after_bold, baseline);

    // Locale switch changes marker even though revision did not increment.
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.set_locale").unwrap(),
            json!({ "locale": "ar" }),
        ))
        .unwrap();
    let after_ar = ControlPollMarker::capture(&session);
    assert_ne!(after_ar, after_bold);

    // `view.direction` override changes direction without changing revision or locale.
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.direction").unwrap(),
            json!({ "direction": "ltr" }),
        ))
        .unwrap();
    let after_dir = ControlPollMarker::capture(&session);
    assert_eq!(after_dir.revision, after_ar.revision);
    assert_ne!(after_dir.direction, after_ar.direction);
    assert_ne!(after_dir, after_ar);

    // Author and select text so Format Painter and Copy can toggle non-revision state.
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "MarkerProbe" }),
        ))
        .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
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
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 6,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let before_painter = ControlPollMarker::capture(&session);
    assert!(!before_painter.format_painter_active);
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.formatPainterToggle").unwrap(),
            json!({}),
        ))
        .unwrap();
    let after_painter = ControlPollMarker::capture(&session);
    assert!(after_painter.format_painter_active);
    assert_eq!(after_painter.revision, before_painter.revision);
    assert_ne!(after_painter, before_painter);

    assert!(!after_painter.has_clipboard);
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.copy").unwrap(),
            json!({}),
        ))
        .unwrap();
    let after_copy = ControlPollMarker::capture(&session);
    assert!(after_copy.has_clipboard);
    assert_ne!(after_copy, after_painter);

    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 11,
            },
        ))
        .unwrap();
    let before_ime = ControlPollMarker::capture(&session);
    assert!(!before_ime.is_composing);
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("ime.start").unwrap(),
            json!({}),
        ))
        .unwrap();
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("ime.update").unwrap(),
            json!({ "text": "あ" }),
        ))
        .unwrap();
    let during_ime = ControlPollMarker::capture(&session);
    assert!(during_ime.is_composing);
    assert_ne!(during_ime, before_ime);
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("ime.cancel").unwrap(),
            json!({}),
        ))
        .unwrap();
    let after_ime_cancel = ControlPollMarker::capture(&session);
    assert!(!after_ime_cancel.is_composing);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-poll-marker-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let out_docx = dir.join("saved.docx");
    let _ = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": out_docx.to_string_lossy(), "format": "docx" }),
        ))
        .unwrap();
    let after_save = ControlPollMarker::capture(&session);
    assert!(!after_save.requires_save_as);
    assert_ne!(after_save, after_ime_cancel);
    let _ = std::fs::remove_dir_all(&dir);
}

fn assert_initial_review_marker(marker: &ControlPollMarker) {
    use rocx_contracts::MarkupViewMode;

    assert!(!marker.track_revisions);
    assert_eq!(marker.markup_mode, MarkupViewMode::NoMarkup);
    assert_eq!(marker.active_change_id, None);
    assert_eq!(marker.active_comment_id, None);
    assert!(!marker.reviewing_pane_open);
    assert!(!marker.comments_pane_open);
    assert!(!marker.version_history_pane_open);
    assert!(!marker.has_pending_compare);
}

fn assert_pane_toggle_syncs_panel(
    session: &mut EditorSession,
    chrome: &mut DesktopChromeState,
    prev: &ControlPollMarker,
    command: &str,
    params: serde_json::Value,
    expected_panel: crate::state::ActivePanel,
) -> ControlPollMarker {
    use crate::state::ActivePanel;

    session
        .execute_command(CommandRequest::new(
            CommandId::new(command).unwrap(),
            params,
        ))
        .unwrap();
    let next = ControlPollMarker::capture(session);
    super::sync_active_panel_after_control_drain(prev, &next, chrome, session);
    assert!(should_invalidate_after_control_drain(prev, session));
    assert_eq!(chrome.active_panel, expected_panel);
    assert_eq!(
        session.comments_pane_open(),
        expected_panel == ActivePanel::Comments
    );
    assert_eq!(
        session.reviewing_pane_open(),
        expected_panel == ActivePanel::Reviewing
    );
    assert_eq!(
        session.version_history_pane_open(),
        expected_panel == ActivePanel::VersionHistory
    );
    ControlPollMarker::capture(session)
}

#[test]
fn control_poll_marker_detects_markup_filter_pane_and_pending_compare_changes() {
    use rocx_contracts::{MarkupViewMode, RevisionChangeId};
    use rocx_store::OoxmlPackage;

    use crate::state::ActivePanel;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let _ = session.ensure_layout().unwrap();
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

    let m0 = ControlPollMarker::capture(&session);
    assert_initial_review_marker(&m0);

    // 1) Track changes toggle.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let m_track = ControlPollMarker::capture(&session);
    assert!(m_track.track_revisions);
    assert!(should_invalidate_after_control_drain(&m0, &session));

    // 2) Markup mode switch.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setMarkupMode").unwrap(),
            json!({ "mode": "allMarkup" }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let m_mode = ControlPollMarker::capture(&session);
    assert_eq!(m_mode.markup_mode, MarkupViewMode::AllMarkup);
    assert!(should_invalidate_after_control_drain(&m_track, &session));

    // 3) Markup filter update without revision change.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setMarkupFilter").unwrap(),
            json!({ "hiddenAuthors": ["Bob"] }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let m_filter = ControlPollMarker::capture(&session);
    assert_ne!(m_filter.markup_filter_hash, m_mode.markup_filter_hash);
    assert!(should_invalidate_after_control_drain(&m_mode, &session));

    // 4) Active change and active comment updates (layout pointer intact).
    session.set_active_change_id(Some(RevisionChangeId(42)));
    let m_change = ControlPollMarker::capture(&session);
    assert_eq!(m_change.active_change_id, Some(RevisionChangeId(42)));
    assert!(should_invalidate_after_control_drain(&m_filter, &session));

    session.set_active_comment_id(Some("9".to_owned()));
    let m_comment = ControlPollMarker::capture(&session);
    assert_eq!(m_comment.active_comment_id.as_deref(), Some("9"));
    assert!(should_invalidate_after_control_drain(&m_change, &session));

    // 5) Pane toggles trigger invalidation, reconcile displaced flags, and sync `ActivePanel`.
    let m_comments = assert_pane_toggle_syncs_panel(
        &mut session,
        &mut chrome,
        &m_comment,
        "comment.togglePane",
        json!({ "open": true }),
        ActivePanel::Comments,
    );
    let m_reviewing = assert_pane_toggle_syncs_panel(
        &mut session,
        &mut chrome,
        &m_comments,
        "review.toggleReviewingPane",
        json!({ "open": true }),
        ActivePanel::Reviewing,
    );
    let m_version = assert_pane_toggle_syncs_panel(
        &mut session,
        &mut chrome,
        &m_reviewing,
        "version.togglePane",
        json!({ "open": true }),
        ActivePanel::VersionHistory,
    );
    let m_version_closed = assert_pane_toggle_syncs_panel(
        &mut session,
        &mut chrome,
        &m_version,
        "version.togglePane",
        json!({ "open": false }),
        ActivePanel::None,
    );

    // Re-opening Comments via explicit `{"open": true}` and via toggle `{}` after displacement.
    let m_reopened = assert_pane_toggle_syncs_panel(
        &mut session,
        &mut chrome,
        &m_version_closed,
        "comment.togglePane",
        json!({ "open": true }),
        ActivePanel::Comments,
    );
    let m_reviewing_2 = assert_pane_toggle_syncs_panel(
        &mut session,
        &mut chrome,
        &m_reopened,
        "review.toggleReviewingPane",
        json!({ "open": true }),
        ActivePanel::Reviewing,
    );
    let m_reopened_toggle = assert_pane_toggle_syncs_panel(
        &mut session,
        &mut chrome,
        &m_reviewing_2,
        "comment.togglePane",
        json!({}),
        ActivePanel::Comments,
    );

    // 6) Pending compare package flag triggers marker & invalidation.
    session.set_pending_compare_package(Some(OoxmlPackage::new_blank()));
    let m_compare = ControlPollMarker::capture(&session);
    assert!(m_compare.has_pending_compare);
    assert!(should_invalidate_after_control_drain(
        &m_reopened_toggle,
        &session
    ));
}

struct ControlPaneHarness {
    bridge: crate::control_bridge::ControlBridge,
    state: DocumentWindowState,
    cmd_tx: Option<std::sync::mpsc::Sender<(String, serde_json::Value)>>,
    done_rx: std::sync::mpsc::Receiver<bool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ControlPaneHarness {
    fn send_and_drain(
        &mut self,
        command: &str,
        params: serde_json::Value,
        expected_panel: crate::state::ActivePanel,
    ) {
        use crate::state::ActivePanel;

        self.cmd_tx
            .as_ref()
            .unwrap()
            .send((command.to_owned(), params))
            .unwrap();
        let mut last_effects = super::ControlDrainEffects::default();
        let mut completed = None;
        for _ in 0..80 {
            let eff = super::drain_control_bridge_into_state(&mut self.bridge, &mut self.state);
            if eff.processed_change {
                last_effects = eff;
            }
            if let Ok(changed) = self.done_rx.try_recv() {
                completed = Some(changed);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            completed,
            Some(true),
            "control command {command} should change state"
        );
        assert!(last_effects.processed_change);
        assert!(last_effects.invalidate_caches);
        assert_eq!(self.state.chrome.active_panel, expected_panel);
        assert_eq!(
            self.state.session.comments_pane_open(),
            expected_panel == ActivePanel::Comments
        );
        assert_eq!(
            self.state.session.reviewing_pane_open(),
            expected_panel == ActivePanel::Reviewing
        );
        assert_eq!(
            self.state.session.version_history_pane_open(),
            expected_panel == ActivePanel::VersionHistory
        );
    }

    fn shutdown(mut self) {
        self.cmd_tx.take();
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
        self.bridge.shutdown();
    }
}

#[test]
fn control_bridge_pane_switch_and_reopen_reconciles_displaced_session_flags() {
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::ControlClient;
    use rocx_store::TemplateUpdateOutcome;

    use crate::chrome_router::{ChromeHostCallbacks, HostChromeRouter};
    use crate::control_bridge::ControlBridge;
    use crate::profile::ProfilePaths;
    use crate::state::ActivePanel;

    struct NoopCallbacks;
    impl ChromeHostCallbacks for NoopCallbacks {}

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-pane-sync-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let bridge = ControlBridge::start(root.clone(), 0, "pane-sync".to_owned()).unwrap();
    let addr = bridge.local_addr();

    let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
    let (done_tx, done_rx) = mpsc::channel::<bool>();
    let key_dir = root.clone();
    let worker = std::thread::spawn(move || {
        let mut client = ControlClient::connect_from_profile(addr, &key_dir, "pane-sync").unwrap();
        while let Ok((cmd, params)) = cmd_rx.recv() {
            let res = client
                .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                .unwrap();
            done_tx.send(res.changed).unwrap();
        }
    });

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let _ = session.ensure_layout().unwrap();
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut harness = ControlPaneHarness {
        bridge,
        state,
        cmd_tx: Some(cmd_tx),
        done_rx,
        worker: Some(worker),
    };

    // Repro chain: Comments -> Reviewing -> VersionHistory -> None -> Comments (open: true & {}).
    harness.send_and_drain(
        "comment.togglePane",
        json!({ "open": true }),
        ActivePanel::Comments,
    );
    harness.send_and_drain(
        "review.toggleReviewingPane",
        json!({ "open": true }),
        ActivePanel::Reviewing,
    );
    harness.send_and_drain(
        "version.togglePane",
        json!({ "open": true }),
        ActivePanel::VersionHistory,
    );
    harness.send_and_drain(
        "version.togglePane",
        json!({ "open": false }),
        ActivePanel::None,
    );
    harness.send_and_drain(
        "comment.togglePane",
        json!({ "open": true }),
        ActivePanel::Comments,
    );
    harness.send_and_drain(
        "review.toggleReviewingPane",
        json!({ "open": true }),
        ActivePanel::Reviewing,
    );
    harness.send_and_drain("comment.togglePane", json!({}), ActivePanel::Comments);

    // Opening Left Navigation preserves Right Comments simultaneously; switching Right
    // dock to StyleInspector displaces Comments and reconciles `comments_pane_open` to false.
    let mut cb = NoopCallbacks;
    let _ =
        HostChromeRouter::activate_slot(&mut harness.state, "view.navigationPane", None, &mut cb);
    assert!(harness.state.chrome.is_panel_open(ActivePanel::Navigation));
    assert!(harness.state.session.comments_pane_open());
    let _ = HostChromeRouter::activate_slot(&mut harness.state, "styles.inspector", None, &mut cb);
    assert_eq!(
        harness.state.chrome.active_panel,
        ActivePanel::StyleInspector
    );
    assert!(!harness.state.session.comments_pane_open());
    harness.send_and_drain("comment.togglePane", json!({}), ActivePanel::Comments);

    // Explicit `set_active_panel(None)` and untracked direct `active_panel = None` both reopen cleanly.
    harness.state.set_active_panel(ActivePanel::None);
    assert!(!harness.state.session.comments_pane_open());
    harness.send_and_drain(
        "comment.togglePane",
        json!({ "open": true }),
        ActivePanel::Comments,
    );
    harness.state.chrome.active_panel = ActivePanel::None;
    harness.send_and_drain("comment.togglePane", json!({}), ActivePanel::Comments);

    harness.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn review_inventory_cache_memoizes_reviewers_and_colors_per_doc_and_revision() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut cache = ReviewUiCache::default();

    assert!(cache.sync(&session).0.is_empty());
    assert_eq!(cache.scan_count(), 1);
    assert!(cache.sync(&session).0.is_empty());
    assert_eq!(cache.scan_count(), 1);

    rocx_commands::execute_slot(&mut session, "review.track_changes", Some(json!(true)))
        .expect("enable track changes");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tracked" }),
        ))
        .expect("tracked insert");

    let (reviewers, colors) = cache.sync(&session);
    assert_eq!(reviewers, &[session.author().name.clone()]);
    assert!(colors.contains_key(&session.author().name));
    assert_eq!(cache.scan_count(), 2);

    // Idle frame at unchanged (DocumentId, RevisionId) must skip inventory scan.
    let _ = cache.sync(&session);
    assert_eq!(cache.scan_count(), 2);

    // Explicit cache invalidation (e.g. document replacement at same revision) forces re-scan.
    cache.invalidate();
    let _ = cache.sync(&session);
    assert_eq!(cache.scan_count(), 3);
}

#[test]
fn review_inventory_cache_memoizes_comment_threads_per_doc_and_revision() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut cache = ReviewUiCache::default();

    let _ = cache.sync(&session);
    assert!(cache.comment_threads().is_empty());
    assert_eq!(cache.scan_count(), 1);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            json!({ "text": "Memoized note" }),
        ))
        .expect("create comment");

    let _ = cache.sync(&session);
    assert_eq!(cache.scan_count(), 2);
    assert_eq!(cache.comment_threads().len(), 1);
    assert_eq!(cache.comment_threads()[0].root.text, "Memoized note");

    // Idle frame at unchanged (DocumentId, RevisionId) must skip thread scan.
    let _ = cache.sync(&session);
    assert_eq!(cache.scan_count(), 2);
}

#[test]
fn review_ui_cache_memoizes_models_and_balloons_and_invalidates_on_view_key_changes() {
    use std::sync::Arc;

    use rocx_contracts::{AuthorIdentity, MarkupFilter, MarkupViewMode};
    use rocx_i18n::Locale;

    use crate::ui::canvas::DocumentViewportGeometry;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    rocx_commands::execute_slot(&mut session, "review.track_changes", Some(json!(true)))
        .expect("enable track changes");
    session.set_author(AuthorIdentity {
        name: "Alice".to_owned(),
        initials: "AL".to_owned(),
    });
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tracked" }),
        ))
        .expect("tracked insert");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            json!({ "text": "Anchored comment" }),
        ))
        .expect("create comment");
    let layout: Arc<rocx_layout::DocumentLayout> =
        Arc::new(session.ensure_layout().expect("layout").clone());
    let geom = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);

    let mut cache = ReviewUiCache::default();
    let balloons_1 = cache.sync_balloons(&session, &layout, &geom);
    assert_eq!(balloons_1.len(), 1);
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 1);
    assert_eq!(cache.balloon_layout_count(), 1);

    // Idle frame with unchanged document, revision, layout, geometry, mode, filter, active IDs, and locale.
    let balloons_2 = cache.sync_balloons(&session, &layout, &geom);
    let _ = cache.sync_with_layout(&session, Some(&layout));
    assert_eq!(balloons_1, balloons_2);
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 1);
    assert_eq!(cache.balloon_layout_count(), 1);

    // View-key changes (filter, active comment, active change, markup mode, locale) rebuild models without rescanning XML.
    let comment_id = cache.comments_model().threads[0].comment_id.clone();
    let change_id = cache.reviewing_model().items[0].group_id;

    session.set_active_comment_id(None);
    let _ = cache.sync_with_layout(&session, Some(&layout));
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 2);
    assert!(!cache.comments_model().threads[0].active);

    session.set_active_comment_id(Some(comment_id));
    let _ = cache.sync_with_layout(&session, Some(&layout));
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 3);
    assert!(cache.comments_model().threads[0].active);

    session.set_active_change_id(Some(change_id));
    let _ = cache.sync_with_layout(&session, Some(&layout));
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 4);
    assert!(cache.reviewing_model().items[0].active);

    let mut filter = MarkupFilter::default();
    filter.hidden_authors.insert("Alice".to_owned());
    session.set_markup_filter(filter);
    let _ = cache.sync_with_layout(&session, Some(&layout));
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 5);
    assert_eq!(cache.reviewing_model().visible_count, 0);

    session.set_markup_mode(MarkupViewMode::NoMarkup);
    let _ = cache.sync_with_layout(&session, Some(&layout));
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 6);

    session.set_locale(Locale::De);
    let _ = cache.sync_with_layout(&session, Some(&layout));
    assert_eq!(cache.scan_count(), 1);
    assert_eq!(cache.model_rebuild_count(), 7);
}

#[test]
fn review_ui_cache_invalidates_balloons_on_viewport_layout_config_change() {
    use std::sync::Arc;

    use rocx_contracts::MarkupViewMode;

    use crate::ui::canvas::{DocumentViewportGeometry, ViewportLayoutConfig};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Commented text" }),
        ))
        .expect("insert");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            json!({ "text": "Balloon note" }),
        ))
        .expect("create comment");
    let layout: Arc<rocx_layout::DocumentLayout> =
        Arc::new(session.ensure_layout().expect("layout").clone());
    let mut cache = ReviewUiCache::default();

    let geom_normal = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);
    let b_normal = cache.sync_balloons(&session, &layout, &geom_normal);
    assert_eq!(b_normal.len(), 1);
    let count_after_normal = cache.balloon_layout_count();

    let geom_hide = DocumentViewportGeometry::from_layout_with_config(
        &layout,
        1280.0,
        1.0,
        1.0,
        ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let b_hide = cache.sync_balloons(&session, &layout, &geom_hide);
    assert!(cache.balloon_layout_count() > count_after_normal);
    assert_eq!(b_hide.len(), 1);
    assert!(b_hide[0].anchor_y_px < b_normal[0].anchor_y_px);
}

#[test]
fn comment_focus_flags_stay_mutually_exclusive_and_clear_on_panel_switches() {
    use crate::state::ActivePanel;

    let dir = std::env::temp_dir().join(format!("rocx-focus-excl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut cb = NoopChromeCallbacks;

    // Simulate prior thread focus when invoking `comment.new` shortcut -> composer wins and clears thread focus.
    let mut focus_composer = false;
    let mut focus_thread = true;
    let res =
        super::apply_canvas_comment_shortcut(&mut state, &mut focus_composer, &mut focus_thread);
    assert!(matches!(
        res,
        ChromeActivationResult::HostViewToggled {
            slot_id: "comment.new",
            active: true
        }
    ));
    assert!(focus_composer);
    assert!(!focus_thread);

    // Switching to Styles or Navigation clears both focus flags cleanly.
    let styles_res = HostChromeRouter::activate_slot(&mut state, "styles.manage", None, &mut cb);
    let _ = super::apply_comment_slot_activation(
        &mut state,
        "styles.manage",
        &styles_res,
        &mut focus_composer,
        &mut focus_thread,
    );
    state.set_active_panel(ActivePanel::Styles);
    let _ = super::apply_comment_slot_activation(
        &mut state,
        "styles.manage",
        &styles_res,
        &mut focus_composer,
        &mut focus_thread,
    );
    assert!(!focus_composer);
    assert!(!focus_thread);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refused_incomplete_group_and_locked_errors_surface_localized_banners() {
    use rocx_commands::CommandError;
    use rocx_i18n::{Locale, catalog};
    use rocx_review::{ReviewError, RevisionInventory};

    let dir = std::env::temp_dir().join(format!("rocx-refused-banner-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let pkg = build_paired_move_package();
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let inv = RevisionInventory::scan(session.package()).expect("scan");
    let paired_group_id = inv
        .groups
        .iter()
        .find(|g| g.atoms.len() >= 2)
        .expect("paired multi-atom move group")
        .group_id;
    rocx_commands::execute_slot(
        &mut session,
        "review.show_markup",
        Some(json!({ "hiddenAuthors": ["Bob"] })),
    )
    .expect("hide Bob");

    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut cb = NoopChromeCallbacks;
    let res = HostChromeRouter::activate_slot(
        &mut state,
        "review.accept",
        Some(json!({ "groupId": paired_group_id.0 })),
        &mut cb,
    );
    assert!(matches!(res, ChromeActivationResult::Error { .. }));
    let _ = apply_chrome_activation_outcome(&mut state, "review.accept", &res);
    assert_eq!(
        state.chrome.last_status_banner.as_deref(),
        Some(
            catalog(Locale::En)
                .translate("review.refusedIncompleteGroup")
                .as_str()
        )
    );

    let locked_msg = localized_command_error(
        Locale::En,
        &CommandError::Review(ReviewError::LockedContent),
    );
    assert_eq!(
        locked_msg,
        catalog(Locale::En).translate("disabledReason.reviewLockedChanges")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn build_paired_move_package() -> rocx_store::OoxmlPackage {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let body_xml = r#"
            <w:p><w:moveFromRangeStart w:id="2" w:name="mv1" w:author="Alice"/><w:moveFrom w:id="3" w:author="Alice"><w:r><w:delText>moved</w:delText></w:r></w:moveFrom><w:moveFromRangeEnd w:id="2"/></w:p>
            <w:p><w:moveToRangeStart w:id="4" w:name="mv1" w:author="Bob"/><w:moveTo w:id="5" w:author="Bob"><w:r><w:t>moved</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="4"/></w:p>
        "#;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse paired move pkg")
        .0
}

#[test]
fn canvas_comment_shortcut_opens_comments_panel_and_requests_composer_focus() {
    use crate::keymap_bridge::{KeyDispatch, translate_keystroke};
    use crate::state::{ActivePanel, DocumentWindowState};
    use crate::ui::apply_canvas_comment_shortcut;

    let ctrl_alt_m = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            control: true,
            alt: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "m".to_owned(),
        key_char: None,
    };
    let cmd_alt_m = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            platform: true,
            alt: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "m".to_owned(),
        key_char: None,
    };
    for (ks, platform) in [
        (ctrl_alt_m, rocx_commands::KeyPlatform::Windows),
        (cmd_alt_m, rocx_commands::KeyPlatform::MacOs),
    ] {
        match translate_keystroke(&ks, platform, false) {
            KeyDispatch::Shortcut(req) => {
                assert_eq!(req.command.as_str(), "comment.create");
                assert_eq!(req.params["text"], json!(""));
            }
            other => panic!("expected comment.create shortcut, got {other:?}"),
        }
    }

    let dir = std::env::temp_dir().join(format!("rocx-comment-shortcut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut focus_composer = false;
    let mut focus_thread = false;

    let res = apply_canvas_comment_shortcut(&mut state, &mut focus_composer, &mut focus_thread);
    assert!(matches!(
        res,
        ChromeActivationResult::HostViewToggled {
            slot_id: "comment.new",
            active: true
        }
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::Comments);
    assert!(state.session.comments_pane_open());
    assert!(focus_composer);

    // Switching to another panel clears the composer focus flag cleanly.
    let mut cb = crate::chrome_router::NoopChromeCallbacks;
    let switch_res =
        HostChromeRouter::activate_slot(&mut state, "review.reviewing_pane", None, &mut cb);
    let _ = super::apply_comment_slot_activation(
        &mut state,
        "review.reviewing_pane",
        &switch_res,
        &mut focus_composer,
        &mut focus_thread,
    );
    assert_eq!(state.chrome.active_panel, ActivePanel::Reviewing);
    assert!(!focus_composer);

    // ReadOnly protection disables comment creation without opening Comments pane.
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
        true,
    );
    let mut ro_focus_composer = false;
    let mut ro_focus_thread = false;
    let ro_res =
        apply_canvas_comment_shortcut(&mut ro_state, &mut ro_focus_composer, &mut ro_focus_thread);
    assert!(matches!(ro_res, ChromeActivationResult::Disabled { .. }));
    assert_eq!(ro_state.chrome.active_panel, ActivePanel::None);
    assert!(!ro_state.session.comments_pane_open());
    assert!(!ro_focus_composer);
    let _ = std::fs::remove_dir_all(&dir);
}

fn drain_remote_command(
    bridge: &mut crate::control_bridge::ControlBridge,
    state: &mut DocumentWindowState,
    cmd_tx: &std::sync::mpsc::Sender<(String, serde_json::Value)>,
    done_rx: &std::sync::mpsc::Receiver<serde_json::Value>,
    command: &str,
    params: serde_json::Value,
) -> (super::ControlDrainEffects, serde_json::Value) {
    cmd_tx.send((command.to_owned(), params)).unwrap();
    let mut combined = super::ControlDrainEffects::default();
    let mut data = None;
    for _ in 0..80 {
        let eff = super::drain_control_bridge_into_state(bridge, state);
        combined.processed_change |= eff.processed_change;
        combined.clear_classic_popup |= eff.clear_classic_popup;
        combined.direction_changed |= eff.direction_changed;
        combined.invalidate_caches |= eff.invalidate_caches;
        combined.version_history_changed |= eff.version_history_changed;
        combined.document_replaced |= eff.document_replaced;
        if let Ok(payload) = done_rx.try_recv() {
            data = Some(payload);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (
        combined,
        data.unwrap_or_else(|| panic!("timed out waiting for `{command}`")),
    )
}

#[test]
fn control_bridge_remote_version_mutations_signal_epoch_without_false_list_invalidation() {
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::ControlClient;
    use rocx_store::TemplateUpdateOutcome;

    use crate::control_bridge::ControlBridge;
    use crate::profile::{ProfilePaths, resolve_version_store};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-remote-ver-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let sandbox = rocx_commands::PathSandbox::unrestricted();
    let vstore = resolve_version_store(&profile, &sandbox);
    let mut bridge = ControlBridge::start(root.clone(), 0, "remote-ver".to_owned()).unwrap();
    let addr = bridge.local_addr();

    let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
    let (done_tx, done_rx) = mpsc::channel::<serde_json::Value>();
    let key_dir = root.clone();
    let worker = std::thread::spawn(move || {
        let mut client = ControlClient::connect_from_profile(addr, &key_dir, "remote-ver").unwrap();
        while let Ok((cmd, params)) = cmd_rx.recv() {
            let res = client
                .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                .unwrap();
            done_tx.send(res.data).unwrap();
        }
    });

    let mut session = EditorSession::new_blank(SessionConfig {
        version_store: vstore,
        ..SessionConfig::default()
    })
    .unwrap();
    let _ = session.ensure_layout().unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let (list_empty, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_empty.processed_change);
    assert!(!list_empty.version_history_changed);

    let (save_eff, save_data) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.saveNamed",
        json!({ "label": "Remote Milestone" }),
    );
    assert!(!save_eff.processed_change);
    assert!(save_eff.version_history_changed);
    let version_id = save_data["version"]["versionId"]
        .as_str()
        .unwrap()
        .to_owned();

    let (list_after_save, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_after_save.processed_change);
    assert!(!list_after_save.version_history_changed);

    let (rename_eff, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.rename",
        json!({ "versionId": version_id, "label": "Renamed Remote" }),
    );
    assert!(!rename_eff.processed_change);
    assert!(rename_eff.version_history_changed);

    let (pin_eff, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.setPinned",
        json!({ "versionId": version_id, "pinned": false }),
    );
    assert!(!pin_eff.processed_change);
    assert!(pin_eff.version_history_changed);

    let (list_after_pin, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_after_pin.processed_change);
    assert!(!list_after_pin.version_history_changed);

    let (del_eff, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.delete",
        json!({ "versionId": version_id }),
    );
    assert!(!del_eff.processed_change);
    assert!(del_eff.version_history_changed);

    let (list_after_del, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_after_del.processed_change);
    assert!(!list_after_del.version_history_changed);

    drop(cmd_tx);
    worker.join().unwrap();
    bridge.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

fn dummy_version_pane_key(
    state: &DocumentWindowState,
    epoch: u64,
) -> Option<super::VersionPaneKey> {
    Some(super::VersionPaneKey {
        doc_id: state.session.document_id().clone(),
        source_path: state.session.lifecycle().source_path.clone(),
        locale: state.session.locale(),
        can_save_named: true,
        can_restore: true,
        epoch,
    })
}

fn write_sample_switch_docs(
    doc_a: &std::path::Path,
    doc_b: &std::path::Path,
    tpl_c: &std::path::Path,
) {
    let mut w = EditorSession::new_blank(SessionConfig::default()).unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Doc A" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.saveAs").unwrap(),
        json!({ "path": doc_a.to_string_lossy(), "format": "docx" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.newBlank").unwrap(),
        json!({}),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Doc B" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.saveAs").unwrap(),
        json!({ "path": doc_b.to_string_lossy(), "format": "docx" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.newBlank").unwrap(),
        json!({}),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Template C" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.saveAs").unwrap(),
        json!({ "path": tpl_c.to_string_lossy(), "format": "dotx" }),
    ))
    .unwrap();
}

struct VersionInlineTestHarness {
    bridge: crate::control_bridge::ControlBridge,
    state: DocumentWindowState,
    cmd_tx: Option<std::sync::mpsc::Sender<(String, serde_json::Value)>>,
    done_rx: std::sync::mpsc::Receiver<serde_json::Value>,
    worker: Option<std::thread::JoinHandle<()>>,
    epoch: u64,
    pane_key: Option<super::VersionPaneKey>,
    renaming_id: Option<String>,
    focus_rename: bool,
    status_notice: Option<String>,
}

impl VersionInlineTestHarness {
    fn run_and_apply(
        &mut self,
        command: &str,
        params: serde_json::Value,
    ) -> (super::ControlDrainEffects, serde_json::Value) {
        let tx = self.cmd_tx.as_ref().unwrap();
        let (eff, data) = drain_remote_command(
            &mut self.bridge,
            &mut self.state,
            tx,
            &self.done_rx,
            command,
            params,
        );
        super::apply_version_pane_control_effects(
            eff,
            &mut self.epoch,
            &mut self.pane_key,
            &mut self.renaming_id,
            &mut self.focus_rename,
            &mut self.status_notice,
        );
        (eff, data)
    }

    fn seed_inline_state(&mut self, rename_id: &str, notice: &str) {
        self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
        self.renaming_id = Some(rename_id.to_owned());
        self.focus_rename = true;
        self.status_notice = Some(notice.to_owned());
    }

    fn assert_inline_preserved(&self, expected_rename: &str, expected_notice: &str) {
        assert_eq!(self.renaming_id.as_deref(), Some(expected_rename));
        assert!(self.focus_rename);
        assert_eq!(self.status_notice.as_deref(), Some(expected_notice));
    }

    fn assert_inline_cleared(&self) {
        assert!(self.pane_key.is_none());
        assert!(self.renaming_id.is_none());
        assert!(!self.focus_rename);
        assert!(self.status_notice.is_none());
    }

    fn assert_same_doc_flows(&mut self, doc_a: &std::path::Path) {
        self.seed_inline_state("v1", "Restored snapshot");
        let (edit_eff, _) = self.run_and_apply("edit.insertText", json!({ "text": "Hello" }));
        assert!(!edit_eff.document_replaced);
        assert_eq!(self.epoch, 1);
        assert!(self.pane_key.is_none());
        self.assert_inline_preserved("v1", "Restored snapshot");

        self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
        let (save_as_eff, _) = self.run_and_apply(
            "file.saveAs",
            json!({ "path": doc_a.to_string_lossy(), "format": "docx" }),
        );
        assert!(!save_as_eff.document_replaced && save_as_eff.version_history_changed);
        assert_eq!(self.epoch, 2);
        assert!(self.pane_key.is_none());
        self.assert_inline_preserved("v1", "Restored snapshot");

        let (edit2_eff, _) = self.run_and_apply("edit.insertText", json!({ "text": " world" }));
        assert!(!edit2_eff.document_replaced);
        let (save_eff, _) = self.run_and_apply("file.save", json!({}));
        assert!(!save_eff.document_replaced && save_eff.version_history_changed);
        self.assert_inline_preserved("v1", "Restored snapshot");

        let (_, ver_data) =
            self.run_and_apply("version.saveNamed", json!({ "label": "Checkpoint" }));
        let ver_id = ver_data["version"]["versionId"]
            .as_str()
            .unwrap()
            .to_owned();
        self.renaming_id = Some(ver_id.clone());
        let (ren_eff, _) = self.run_and_apply(
            "version.rename",
            json!({ "versionId": ver_id, "label": "Checkpoint Renamed" }),
        );
        assert!(!ren_eff.document_replaced && ren_eff.version_history_changed);
        self.assert_inline_preserved(&ver_id, "Restored snapshot");

        let (mode_eff, _) =
            self.run_and_apply("review.setMarkupMode", json!({ "mode": "allMarkup" }));
        assert!(!mode_eff.document_replaced);
        self.assert_inline_preserved(&ver_id, "Restored snapshot");
    }

    fn assert_doc_switch_flows(&mut self, doc_b: &std::path::Path, tpl_c: &std::path::Path) {
        self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
        let prev_epoch = self.epoch;
        let (open_eff, _) =
            self.run_and_apply("file.open", json!({ "path": doc_b.to_string_lossy() }));
        assert!(open_eff.processed_change && open_eff.document_replaced);
        assert!(open_eff.invalidate_caches);
        assert_eq!(self.epoch, prev_epoch + 1);
        self.assert_inline_cleared();

        let _ = self.state.session.ensure_layout().unwrap();
        self.seed_inline_state("stale", "Documents are identical");
        let (blank_eff, _) = self.run_and_apply("file.newBlank", json!({}));
        assert!(blank_eff.document_replaced);
        self.assert_inline_cleared();

        self.seed_inline_state("stale-2", "Restored snapshot");
        let (tpl_eff, _) = self.run_and_apply(
            "file.newFromTemplate",
            json!({ "path": tpl_c.to_string_lossy() }),
        );
        assert!(tpl_eff.document_replaced);
        self.assert_inline_cleared();
    }

    fn shutdown(mut self) {
        self.cmd_tx.take();
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
        self.bridge.shutdown();
    }
}

#[test]
fn document_switch_resets_version_inline_state_without_disturbing_same_doc_flows() {
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::ControlClient;
    use rocx_store::TemplateUpdateOutcome;

    use crate::control_bridge::ControlBridge;
    use crate::profile::{ProfilePaths, resolve_version_store};

    assert!(super::is_document_switch_file_dialog(
        super::FileDialogKind::Open
    ));
    assert!(super::is_document_switch_file_dialog(
        super::FileDialogKind::NewFromTemplate
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::InsertImage
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::ReplaceImage
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::WatermarkImage
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::ImportStyles
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::CompareDocx
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::MergeDocx
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::ExportRedactedPdf
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::Concordance
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::MasterSubDoc
    ));
    assert!(!super::is_document_switch_file_dialog(
        super::FileDialogKind::MasterTemplate
    ));

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-doc-switch-ver-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let sandbox = rocx_commands::PathSandbox::unrestricted();
    let vstore = resolve_version_store(&profile, &sandbox);

    let doc_a = root.join("doc-a.docx");
    let doc_b = root.join("doc-b.docx");
    let tpl_c = root.join("tpl-c.dotx");
    write_sample_switch_docs(&doc_a, &doc_b, &tpl_c);

    let bridge = ControlBridge::start(root.clone(), 0, "doc-switch".to_owned()).unwrap();
    let addr = bridge.local_addr();
    let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
    let (done_tx, done_rx) = mpsc::channel::<serde_json::Value>();
    let key_dir = root.clone();
    let worker = std::thread::spawn(move || {
        let mut client = ControlClient::connect_from_profile(addr, &key_dir, "doc-switch").unwrap();
        while let Ok((cmd, params)) = cmd_rx.recv() {
            let res = client
                .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                .unwrap();
            done_tx.send(res.data).unwrap();
        }
    });

    let mut session = EditorSession::new_blank(SessionConfig {
        version_store: vstore,
        ..SessionConfig::default()
    })
    .unwrap();
    let _ = session.ensure_layout().unwrap();
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let mut harness = VersionInlineTestHarness {
        bridge,
        state,
        cmd_tx: Some(cmd_tx),
        done_rx,
        worker: Some(worker),
        epoch: 0,
        pane_key: None,
        renaming_id: None,
        focus_rename: false,
        status_notice: None,
    };
    harness.assert_same_doc_flows(&doc_a);
    harness.assert_doc_switch_flows(&doc_b, &tpl_c);
    harness.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reveal_axis_offset_keeps_margin_and_clamps_to_bounds() {
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 150.0, 170.0, 24.0, 1000.0),
        None
    );
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 80.0, 100.0, 24.0, 1000.0),
        Some(56.0)
    );
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 500.0, 520.0, 24.0, 1000.0),
        Some(144.0)
    );
    assert_eq!(
        reveal_axis_offset(10.0, 400.0, 5.0, 20.0, 24.0, 1000.0),
        Some(0.0)
    );
    assert_eq!(
        reveal_axis_offset(600.0, 400.0, 1380.0, 1400.0, 24.0, 1000.0),
        Some(1000.0)
    );
    assert_eq!(reveal_axis_offset(0.0, 1.0, 50.0, 70.0, 24.0, 500.0), None);
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 123.7, 140.0, 24.0, 1000.0),
        None
    );
}

#[test]
fn page_scroll_offset_steps_and_clamps_cleanly() {
    assert_eq!(
        page_scroll_offset(0.0, 500.0, PageDirection::Down, 2000.0),
        450.0
    );
    assert_eq!(
        page_scroll_offset(1800.0, 500.0, PageDirection::Down, 2000.0),
        2000.0
    );
    assert_eq!(
        page_scroll_offset(1000.0, 500.0, PageDirection::Up, 2000.0),
        550.0
    );
    assert_eq!(
        page_scroll_offset(100.0, 500.0, PageDirection::Up, 2000.0),
        0.0
    );
    assert_eq!(
        page_scroll_offset(0.0, 500.0, PageDirection::Down, 0.0),
        0.0
    );
}

#[test]
fn reconcile_image_selection_panel_opens_restores_and_respects_manual_close() {
    use crate::state::ActivePanel;

    let img1 = Some(rocx_contracts::NodeId(101));
    let img2 = Some(rocx_contracts::NodeId(202));
    let mut last_selected = None;
    let mut panel_before = None;

    // Selecting an image when Styles panel was open remembers Styles and opens ImageSettings.
    assert_eq!(
        super::reconcile_image_selection_panel(
            ActivePanel::Styles,
            &mut last_selected,
            &mut panel_before,
            img1,
        ),
        Some(ActivePanel::ImageSettings)
    );
    assert_eq!(last_selected, img1);
    assert_eq!(panel_before, Some(ActivePanel::Styles));

    // Staying on img1 after user closes sidebar (`ActivePanel::None`) keeps it closed.
    assert_eq!(
        super::reconcile_image_selection_panel(
            ActivePanel::None,
            &mut last_selected,
            &mut panel_before,
            img1,
        ),
        None
    );

    // Selecting a different image re-opens ImageSettings.
    assert_eq!(
        super::reconcile_image_selection_panel(
            ActivePanel::None,
            &mut last_selected,
            &mut panel_before,
            img2,
        ),
        Some(ActivePanel::ImageSettings)
    );

    // Clearing selection when ImageSettings is open restores the remembered Styles panel.
    assert_eq!(
        super::reconcile_image_selection_panel(
            ActivePanel::ImageSettings,
            &mut last_selected,
            &mut panel_before,
            None,
        ),
        Some(ActivePanel::Styles)
    );
    assert_eq!(last_selected, None);
    assert_eq!(panel_before, None);

    // If user switched manually to Navigation while image was selected, deselecting keeps Navigation.
    assert_eq!(
        super::reconcile_image_selection_panel(
            ActivePanel::None,
            &mut last_selected,
            &mut panel_before,
            img1,
        ),
        Some(ActivePanel::ImageSettings)
    );
    assert_eq!(
        super::reconcile_image_selection_panel(
            ActivePanel::Navigation,
            &mut last_selected,
            &mut panel_before,
            None,
        ),
        None
    );
    assert_eq!(panel_before, None);
}

#[test]
fn selected_picture_node_for_sidebar_and_picture_tab_exclude_ole_and_media_cards() {
    use rocx_commands::{ContextKind, RIBBON_TABS, SessionConfig};
    use rocx_contracts::NodeId;

    let pic_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Picture))
        .expect("Picture ribbon tab");
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({ "bytesBase64": png_b64, "contentType": "image/png" }),
        ))
        .expect("insert image");
    let pic_id = NodeId(img.data["drawingId"].as_u64().unwrap());
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(pic_id));
    session.set_selection(sel).unwrap();
    assert_eq!(
        super::selected_picture_node_for_sidebar(&session),
        Some(pic_id)
    );
    assert!(crate::chrome_router::ribbon_tab_visible(pic_tab, &session));

    // Selecting an inert <w:object> must suppress ImageSettings sidebar and Picture tab.
    let p0 = session.ordered_selection().start.paragraph_id;
    let ole = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.oleObject").unwrap(),
            json!({
                "filename": "memo.pdf",
                "bytesBase64": "JVBERi0xLjQK",
                "paragraphId": p0.0,
                "offset": 0,
            }),
        ))
        .expect("insert ole");
    let ole_id = NodeId(ole.data["nodeId"].as_u64().unwrap());
    let mut ole_sel = session.selection().clone();
    ole_sel.set_selected_drawing(Some(ole_id));
    session.set_selection(ole_sel).unwrap();
    assert_eq!(super::selected_picture_node_for_sidebar(&session), None);
    assert!(!crate::chrome_router::ribbon_tab_visible(pic_tab, &session));

    // Selecting an online media card must also suppress ImageSettings sidebar and Picture tab.
    let online = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.media").unwrap(),
            json!({ "url": "https://example.com/clip.mp4", "title": "Clip" }),
        ))
        .expect("insert online media");
    let media_id = NodeId(online.data["nodeId"].as_u64().unwrap());
    let mut media_sel = session.selection().clone();
    media_sel.set_selected_drawing(Some(media_id));
    session.set_selection(media_sel).unwrap();
    assert_eq!(super::selected_picture_node_for_sidebar(&session), None);
    assert!(!crate::chrome_router::ribbon_tab_visible(pic_tab, &session));
}

#[test]
fn reconcile_image_selection_layout_and_escape_preserve_opposite_dock() {
    use rocx_contracts::{NodeId, PaneDockSide};

    use crate::state::ActivePanel;
    use crate::ui::ribbon::NavigationTabKind;
    use crate::ui::side_panes::{PaneDockLayout, open_panel_in_dock};

    let mut layout = PaneDockLayout::default();
    open_panel_in_dock(&mut layout, ActivePanel::Navigation, PaneDockSide::Left);
    open_panel_in_dock(&mut layout, ActivePanel::Comments, PaneDockSide::Right);

    let mut last_selected = None;
    let mut panel_before = None;
    assert!(super::reconcile_image_selection_layout(
        &mut layout,
        &mut last_selected,
        &mut panel_before,
        Some(NodeId(10)),
    ));
    assert_eq!(layout.left, ActivePanel::Navigation);
    assert_eq!(layout.right, ActivePanel::ImageSettings);
    assert_eq!(panel_before, Some(ActivePanel::Comments));

    assert!(super::reconcile_image_selection_layout(
        &mut layout,
        &mut last_selected,
        &mut panel_before,
        None,
    ));
    assert_eq!(layout.left, ActivePanel::Navigation);
    assert_eq!(layout.right, ActivePanel::Comments);
    assert_eq!(panel_before, None);

    // Escape in Find mode closes only Left Navigation while keeping Right Comments open.
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-dual-esc-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.open_panel_in_dock(ActivePanel::Navigation, PaneDockSide::Left);
    state.open_panel_in_dock(ActivePanel::Comments, PaneDockSide::Right);
    let mut nav_tab = NavigationTabKind::Find;
    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(state.chrome.pane_layout.left, ActivePanel::None);
    assert_eq!(state.chrome.pane_layout.right, ActivePanel::Comments);
    assert!(state.session.comments_pane_open());
    assert_eq!(nav_tab, NavigationTabKind::Headings);
}

#[test]
fn canvas_paint_options_forwards_show_paragraph_marks() {
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-marks-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert!(!state.chrome.show_paragraph_marks);
    assert!(!super::canvas_paint_options(&state).show_formatting_marks);

    state.chrome.show_paragraph_marks = true;
    assert!(super::canvas_paint_options(&state).show_formatting_marks);
}

#[test]
fn canvas_paint_options_resolves_document_page_background_color() {
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-bgcolor-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert_eq!(
        super::canvas_paint_options(&state).paper_color,
        super::Rgba8::WHITE
    );

    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("design.pageColor").unwrap(),
            serde_json::json!({ "color": "#DDEBF7" }),
        ))
        .unwrap();
    assert_eq!(
        super::canvas_paint_options(&state).paper_color,
        super::Rgba8::rgb(0xDD, 0xEB, 0xF7)
    );

    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("design.pageColor").unwrap(),
            serde_json::json!({ "color": "clear" }),
        ))
        .unwrap();
    assert_eq!(
        super::canvas_paint_options(&state).paper_color,
        super::Rgba8::WHITE
    );
}

#[test]
fn split_view_heights_clamp_ratios_and_route_active_pane_focus() {
    use crate::state::SplitPaneFocus;

    // 0.0 and NaN safely default to 0.50; 0.20..=0.80 clamp; small/zero viewports stay non-negative.
    assert_eq!(
        super::compute_split_heights(806.0, 0.0, 6.0),
        (400.0, 400.0)
    );
    assert_eq!(
        super::compute_split_heights(806.0, f32::NAN, 6.0),
        (400.0, 400.0)
    );
    assert_eq!(
        super::compute_split_heights(806.0, 0.20, 6.0),
        (160.0, 640.0)
    );
    assert_eq!(
        super::compute_split_heights(806.0, 0.50, 6.0),
        (400.0, 400.0)
    );
    assert_eq!(
        super::compute_split_heights(806.0, 0.80, 6.0),
        (640.0, 160.0)
    );
    assert_eq!(
        super::compute_split_heights(806.0, 1.0, 6.0),
        (640.0, 160.0)
    );
    assert_eq!(super::compute_split_heights(4.0, 0.50, 6.0), (0.0, 0.0));
    assert_eq!(super::compute_split_heights(0.0, 0.50, 6.0), (0.0, 0.0));

    // Scroll handle routing switches active pane without disturbing opposite pane offset.
    let top_scroll = gpui_kit::ScrollHandle::new();
    let bottom_scroll = gpui_kit::ScrollHandle::new();
    top_scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-120.0)));
    bottom_scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-480.0)));

    let routed_top =
        super::select_split_scroll_handle(true, SplitPaneFocus::Top, &top_scroll, &bottom_scroll);
    assert_eq!(f32::from(routed_top.offset().y), -120.0);

    let routed_bottom = super::select_split_scroll_handle(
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
        super::resolve_split_bottom_dimensions(&bot_scroll, 980.0, 600.0, true),
        (980.0 + RULER_THICKNESS_PX, 300.0)
    );
    assert_eq!(
        super::resolve_split_bottom_dimensions(&bot_scroll, 980.0, 600.0, false),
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

    assert!(!super::canvas_interaction::is_canvas_read_only(
        &state.session
    ));
    assert!(super::canvas::canvas_accepts_text_input(&state.session));

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::WebLayout);
    state.sync_chrome_from_session();

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    state.sync_chrome_from_session();
    assert!(super::canvas_interaction::is_canvas_read_only(
        &state.session
    ));
    assert!(!super::canvas::canvas_accepts_text_input(&state.session));
    assert_eq!(
        state.chrome.pre_read_view_mode,
        rocx_contracts::DocumentViewMode::WebLayout
    );

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintPreview);
    state.sync_chrome_from_session();
    assert!(super::canvas_interaction::is_canvas_read_only(
        &state.session
    ));
    assert!(!super::canvas::canvas_accepts_text_input(&state.session));

    // Escape exits Full-Screen first, then ReadMode/PrintPreview restoring pre_read_view_mode.
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    state.session.set_full_screen(true);
    state.sync_chrome_from_session();
    let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;

    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.full_screen());
    assert!(!state.chrome.full_screen);
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::ReadMode
    );

    assert!(super::handle_workspace_escape_action(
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
    assert!(!super::is_split_view_rendered(&session));

    session.set_split_view(true);
    assert!(super::is_split_view_rendered(&session));

    for suspended in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::Outline,
    ] {
        session.set_view_mode(suspended);
        assert!(session.split_view());
        assert!(!super::is_split_view_rendered(&session), "{suspended:?}");
    }

    for editable in [
        rocx_contracts::DocumentViewMode::PrintLayout,
        rocx_contracts::DocumentViewMode::WebLayout,
        rocx_contracts::DocumentViewMode::Draft,
    ] {
        session.set_view_mode(editable);
        assert!(session.split_view());
        assert!(super::is_split_view_rendered(&session), "{editable:?}");
    }

    assert!((super::compute_split_ratio_from_pointer(100.0, 800.0, 500.0) - 0.50).abs() < 1e-6);
    assert!((super::compute_split_ratio_from_pointer(100.0, 800.0, 50.0) - 0.20).abs() < 1e-6);
    assert!((super::compute_split_ratio_from_pointer(100.0, 800.0, 1200.0) - 0.80).abs() < 1e-6);
    assert!((super::compute_split_ratio_from_pointer(100.0, 0.0, 500.0) - 0.50).abs() < 1e-6);
    assert!((super::compute_split_ratio_from_pointer(100.0, 800.0, f32::NAN) - 0.50).abs() < 1e-6);

    // Side-by-side split suspends in Read/Preview/Outline and restores in editable modes.
    let mut sbs_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(
        super::rendered_split_view_mode(&sbs_session),
        rocx_contracts::SplitViewMode::None
    );
    sbs_session.set_split_view_mode(rocx_contracts::SplitViewMode::SideBySide);
    assert_eq!(
        super::rendered_split_view_mode(&sbs_session),
        rocx_contracts::SplitViewMode::SideBySide
    );
    for suspended in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::Outline,
    ] {
        sbs_session.set_view_mode(suspended);
        assert_eq!(
            super::rendered_split_view_mode(&sbs_session),
            rocx_contracts::SplitViewMode::None
        );
    }
    sbs_session.set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    assert_eq!(
        super::rendered_split_view_mode(&sbs_session),
        rocx_contracts::SplitViewMode::SideBySide
    );

    let sec_scroll = gpui_kit::ScrollHandle::new();
    assert_eq!(
        super::resolve_split_side_by_side_dimensions(
            &sec_scroll,
            super::SideBySideFallbackDims {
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
        super::resolve_split_side_by_side_dimensions(
            &sec_scroll,
            super::SideBySideFallbackDims {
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
        super::resolve_split_side_by_side_dimensions(
            &sec_scroll,
            super::SideBySideFallbackDims {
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
    assert!(super::should_activate_classic_f10(&state.chrome));

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::Draft);
    state.sync_chrome_from_session();
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    state.session.set_full_screen(true);
    state.sync_chrome_from_session();
    assert!(!super::should_activate_classic_f10(&state.chrome));

    state.chrome.active_panel = ActivePanel::Navigation;
    let mut nav_tab = NavigationTabKind::Find;
    state.chrome.active_dialog = ActiveDialog::About;

    // 1. Modal dialog closes first.
    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(state.chrome.active_panel, ActivePanel::Navigation);
    assert!(state.session.full_screen());

    // 2. Find navigation pane closes second.
    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::None);
    assert!(state.session.full_screen());

    // 3. Full-Screen exits third.
    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.full_screen());
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::ReadMode
    );

    // 4. ReadMode exits fourth, restoring Draft.
    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(
        state.session.view_mode(),
        rocx_contracts::DocumentViewMode::Draft
    );
    assert!(super::should_activate_classic_f10(&state.chrome));

    // 5. Nothing left to exit -> returns false.
    assert!(!super::handle_workspace_escape_action(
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
    assert!(super::canvas_paint_options(&state).show_formatting_marks);

    // Enter PrintPreview from WebLayout.
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintPreview);
    state.sync_chrome_from_session();
    assert_eq!(
        state.chrome.print_preview.previous_view_mode,
        rocx_contracts::DocumentViewMode::WebLayout
    );
    assert!(!super::should_activate_classic_f10(&state.chrome));

    // PaintOptions strip formatting marks, squiggles, and selection.
    let opts = super::canvas_paint_options(&state);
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
    assert!(super::handle_workspace_escape_action(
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

    let absent = super::order_backstage_template_paths(&[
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

    let with_normal = super::order_backstage_template_paths(&[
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

    let en_resume = PathBuf::from(r"C:\Profile\Templates\en\Modern-Resume.dotx");
    assert_eq!(
        super::backstage_template_card_subtitle(&en_resume, "en"),
        "Career · Letter"
    );

    let de_resume = PathBuf::from(r"C:\Profile\Templates\de\Moderner-Lebenslauf.dotx");
    assert_eq!(
        super::backstage_template_card_subtitle(&de_resume, "de"),
        "Karriere · A4"
    );

    let ja_cert = PathBuf::from(r"C:\Profile\Templates\ja\表彰状.dotx");
    assert_eq!(
        super::backstage_template_card_subtitle(&ja_cert, "ja"),
        "表彰 · A4 横"
    );

    let custom = PathBuf::from(r"C:\Profile\Templates\en\MyCustom.dotx");
    assert_eq!(
        super::backstage_template_card_subtitle(&custom, "en"),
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
    let paint_opts = crate::ui::print_preview::print_preview_paint_options(super::Rgba8::WHITE);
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
        super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_fullscreen,
            KeyPlatform::Windows
        ),
        Some("view.fullScreen")
    );
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_print_preview,
            KeyPlatform::Windows
        ),
        Some("view.printPreview")
    );

    // Open Backstage -> both blocked.
    state.chrome.backstage_open = true;
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_fullscreen,
            KeyPlatform::Windows
        ),
        None
    );
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(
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
        super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_fullscreen,
            KeyPlatform::Windows
        ),
        None
    );
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(
            &state.chrome,
            &ks_print_preview,
            KeyPlatform::Windows
        ),
        None
    );
    state.chrome.active_dialog = ActiveDialog::FindReplace { replace: false };
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(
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
        super::resolve_root_workspace_shortcut_slot(&state.chrome, &ks_bold, KeyPlatform::Windows),
        None
    );
}

#[test]
fn select_outline_row_selects_table_first_paragraph_and_enables_move() {
    use rocx_commands::{EditorSession, SessionConfig, execute_slot};

    use crate::ui::outline_view::{
        OutlineViewState, build_outline_rows_localized, resolve_selected_outline_row_id,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Intro paragraph" }),
        ))
        .expect("insert text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").expect("cmd"),
            serde_json::json!({ "rows": 2, "cols": 2 }),
        ))
        .expect("insert table");
    // Move caret back to first body paragraph so table is NOT initially selected.
    let body = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .find_map(|n| n.as_element().filter(|e| e.is_wml("body")))
        .expect("body");
    let first_para_id = body
        .children
        .iter()
        .find_map(|n| {
            n.as_element()
                .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
        })
        .expect("first para")
        .id;
    assert!(super::select_outline_row_in_session(
        &mut session,
        first_para_id
    ));
    assert!(!super::select_outline_row_in_session(
        &mut session,
        rocx_contracts::NodeId(999_999)
    ));

    let rows = build_outline_rows_localized(
        session.package(),
        &OutlineViewState::default(),
        session.locale(),
    );
    let tbl_row = rows.iter().find(|r| r.is_table).expect("table outline row");
    let tbl_id = tbl_row.node_id;

    // Selecting the <w:tbl> outline row must select its first cell paragraph and project back to tbl_id.
    assert!(
        super::select_outline_row_in_session(&mut session, tbl_id),
        "select_outline_row_in_session must accept NodeKind::Table"
    );
    assert_ne!(
        session.ordered_selection().start.paragraph_id,
        first_para_id
    );
    assert_eq!(
        resolve_selected_outline_row_id(&session, &rows),
        Some(tbl_id)
    );

    // Consecutive outline.moveUp and outline.moveDown must move <w:tbl> and keep tbl_id selected.
    let move_res = execute_slot(&mut session, "outline.moveUp", None).expect("moveUp table");
    assert!(move_res.changed);
    let rows_after = build_outline_rows_localized(
        session.package(),
        &OutlineViewState::default(),
        session.locale(),
    );
    assert!(rows_after[0].is_table);
    assert_eq!(rows_after[0].node_id, tbl_id);
    assert_eq!(
        resolve_selected_outline_row_id(&session, &rows_after),
        Some(tbl_id)
    );

    let down_res = execute_slot(&mut session, "outline.moveDown", None).expect("moveDown table");
    assert!(down_res.changed);
    let rows_restored = build_outline_rows_localized(
        session.package(),
        &OutlineViewState::default(),
        session.locale(),
    );
    assert!(rows_restored[1].is_table);
    assert_eq!(rows_restored[1].node_id, tbl_id);
    assert_eq!(
        resolve_selected_outline_row_id(&session, &rows_restored),
        Some(tbl_id)
    );
}

#[test]
fn ui_theme_preference_resolves_light_dark_and_contrast_dark_tokens() {
    use gpui_kit::component::Theme;
    use rocx_contracts::DocumentViewMode;

    use super::canvas_paint_options_for_package;
    use crate::ui::print_preview::print_preview_paint_options;
    use crate::ui::theme::{DocumentSurfaceTokens, euro_office_theme_palette};

    let (light, dark, contrast_dark) = euro_office_theme_palette();
    assert_eq!(light.name.as_ref(), "Euro-Office Light");
    assert_eq!(dark.name.as_ref(), "Euro-Office Dark");
    assert_eq!(contrast_dark.name.as_ref(), "Euro-Office Contrast Dark");
    assert!(!light.mode.is_dark());
    assert!(dark.mode.is_dark());
    assert!(contrast_dark.mode.is_dark());

    let mut hc_theme = Theme::default();
    hc_theme.apply_config(&contrast_dark);
    let mut soft_dark_theme = Theme::default();
    soft_dark_theme.apply_config(&dark);
    assert!(hc_theme.background.l < soft_dark_theme.background.l);
    assert!(hc_theme.foreground.l > soft_dark_theme.foreground.l);

    let light_surface = DocumentSurfaceTokens::for_surface(false, false);
    assert!(light_surface.paper_bg.l > 0.99);
    let dark_chrome_white_paper = DocumentSurfaceTokens::for_surface(true, false);
    assert!(dark_chrome_white_paper.paper_bg.l > 0.99);

    let dark_canvas_surface = DocumentSurfaceTokens::for_surface(true, true);
    let rgb_paper = dark_canvas_surface.paper_bg.to_rgb();
    assert!((rgb_paper.r - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
    assert!((rgb_paper.g - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
    assert!((rgb_paper.b - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
    assert!(dark_canvas_surface.caret.l > 0.85);

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-theme-dark-canvas")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.session.set_dark_canvas(true);
    state.sync_chrome_from_session();

    let canvas_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert!(canvas_opts.dark_canvas);

    rocx_commands::execute_slot(&mut state.session, "view.printPreview", None).unwrap();
    assert_eq!(state.session.view_mode(), DocumentViewMode::PrintPreview);
    let preview_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert!(!preview_opts.dark_canvas);
    assert!(!print_preview_paint_options(Rgba8::WHITE).dark_canvas);
}

#[test]
fn canvas_paint_options_forward_visual_aids_and_isolate_print_preview() {
    use rocx_contracts::{DocumentViewMode, GridConfig};
    use rocx_paint_ir::{Rgba8, VisualAidPaintConfig};
    use rocx_store::TemplateUpdateOutcome;

    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::DocumentWindowState;
    use crate::ui::canvas_paint_options_for_package;
    use crate::ui::print_preview::print_preview_paint_options;

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-visual-aids-isolation")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.session.set_show_gridlines(true);
    state.session.set_show_baseline_grid(true);
    state.session.set_show_boundaries(true);
    state.session.set_show_style_spotlight(true);
    let _ = state
        .session
        .set_grid_config(GridConfig::new(24.0, 16.0).unwrap())
        .unwrap();
    state.sync_chrome_from_session();

    let canvas_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert!(canvas_opts.visual_aids.show_gridlines);
    assert!(canvas_opts.visual_aids.show_baseline_grid);
    assert!(canvas_opts.visual_aids.show_text_boundaries);
    assert!(canvas_opts.visual_aids.show_table_boundaries);
    assert!(canvas_opts.visual_aids.show_break_labels);
    assert!(canvas_opts.visual_aids.show_style_spotlight);
    assert_eq!(canvas_opts.visual_aids.grid_spacing_pt, 24.0);
    assert_eq!(canvas_opts.visual_aids.baseline_step_pt, 16.0);

    rocx_commands::execute_slot(&mut state.session, "view.printPreview", None).unwrap();
    assert_eq!(state.session.view_mode(), DocumentViewMode::PrintPreview);
    let preview_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert_eq!(preview_opts.visual_aids, VisualAidPaintConfig::default());
    assert_eq!(
        print_preview_paint_options(Rgba8::WHITE).visual_aids,
        VisualAidPaintConfig::default()
    );
}

#[test]
fn canvas_redaction_preview_injects_paint_options() {
    use rocx_contracts::CommandId;
    use rocx_paint_ir::{Rgba8, paint_document_layout};
    use rocx_store::TemplateUpdateOutcome;

    use crate::state::DocumentWindowState;
    use crate::ui::{apply_redaction_preview_to_paint_options, canvas_paint_options_for_package};

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-redact-preview")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Confidential salary $120,000" }),
        ))
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("redact.findAndMark").unwrap(),
            serde_json::json!({ "query": "$120,000", "style": "black" }),
        ))
        .unwrap();
    let layout = state.session.ensure_layout().unwrap().clone();
    let pkg = state.session.package().clone();

    let mut opts_off = canvas_paint_options_for_package(&state, &pkg);
    apply_redaction_preview_to_paint_options(&mut opts_off, &state, &layout, &pkg, false);
    assert!(!opts_off.redaction_preview_mode);
    assert!(opts_off.redaction_rects.is_empty());

    state.chrome.show_redaction_preview = true;
    let mut opts_on = canvas_paint_options_for_package(&state, &pkg);
    apply_redaction_preview_to_paint_options(&mut opts_on, &state, &layout, &pkg, true);
    assert!(opts_on.redaction_preview_mode);
    assert_eq!(opts_on.redaction_rects.len(), 1);

    let base_pages = paint_document_layout(&layout, &pkg, state.session.fonts(), &opts_off)
        .expect("paint baseline");
    let redacted_pages = paint_document_layout(&layout, &pkg, state.session.fonts(), &opts_on)
        .expect("paint redacted preview");
    assert!(
        redacted_pages[0].commands.len() > base_pages[0].commands.len(),
        "redaction preview overlay should append hatched overlay display commands"
    );
    let _ = Rgba8::WHITE;
}

#[test]
fn image_crop_mode_exits_on_escape_before_fullscreen_and_on_deselection_or_readonly() {
    use rocx_contracts::{CommandId, DocumentViewMode, NodeId};
    use rocx_store::TemplateUpdateOutcome;

    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::DocumentWindowState;

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-image-crop-mode")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
            }),
        ))
        .unwrap();
    let did = NodeId(img.data["drawingId"].as_u64().unwrap());
    let mut sel = state.session.selection().clone();
    sel.set_selected_drawing(Some(did));
    state.session.set_selection(sel).unwrap();
    assert!(super::can_toggle_image_crop_mode(&state.session));

    // Escape exits image_crop_mode BEFORE Full-Screen and ReadMode.
    state.session.set_view_mode(DocumentViewMode::PrintLayout);
    state.session.set_full_screen(true);
    state.sync_chrome_from_session();
    state.chrome.image_crop_mode = true;
    let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;

    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.chrome.image_crop_mode);
    assert!(state.session.full_screen());

    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.full_screen());

    // Selection change or deselection clears image_crop_mode.
    state.chrome.image_crop_mode = true;
    super::reconcile_image_crop_mode(
        &mut state.chrome.image_crop_mode,
        Some(did),
        Some(NodeId(did.0 + 1)),
        &state.session,
    );
    assert!(!state.chrome.image_crop_mode);

    state.chrome.image_crop_mode = true;
    let mut cleared = state.session.selection().clone();
    cleared.set_selected_drawing(None);
    state.session.set_selection(cleared).unwrap();
    super::reconcile_image_crop_mode(
        &mut state.chrome.image_crop_mode,
        Some(did),
        None,
        &state.session,
    );
    assert!(!state.chrome.image_crop_mode);

    // ReadMode / PrintPreview / Outline / ReadOnly protection force-exit crop mode.
    let mut resel = state.session.selection().clone();
    resel.set_selected_drawing(Some(did));
    state.session.set_selection(resel).unwrap();
    for blocked in [
        DocumentViewMode::ReadMode,
        DocumentViewMode::PrintPreview,
        DocumentViewMode::Outline,
    ] {
        state.session.set_view_mode(blocked);
        assert!(
            super::should_exit_image_crop_mode(&state.session),
            "{blocked:?}"
        );
    }
    state.session.set_view_mode(DocumentViewMode::PrintLayout);
    assert!(!super::should_exit_image_crop_mode(&state.session));
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    assert!(super::should_exit_image_crop_mode(&state.session));
}

#[test]
fn start_screen_escape_closes_settings_then_exits_to_canvas() {
    use crate::ui::start_screen::StartScreenCategory;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = true;
    chrome.start_screen.selected_category = StartScreenCategory::Settings;

    let (handled_settings, focus_settings) = super::handle_workspace_escape_state(&mut chrome);
    assert!(handled_settings);
    assert_eq!(
        focus_settings,
        Some(super::BackstageFocusTarget::WorkspaceRoot)
    );
    assert!(chrome.start_screen.visible);
    assert_eq!(
        chrome.start_screen.selected_category,
        StartScreenCategory::All
    );

    let (handled_exit, focus_exit) = super::handle_workspace_escape_state(&mut chrome);
    assert!(handled_exit);
    assert_eq!(focus_exit, Some(super::BackstageFocusTarget::Canvas));
    assert!(!chrome.start_screen.visible);
}

#[test]
fn start_screen_blocks_classic_f10_and_root_workspace_shortcuts() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.chrome_mode = rocx_commands::ChromeMode::ClassicMenus;
    chrome.backstage_open = false;
    chrome.active_dialog = ActiveDialog::None;
    chrome.start_screen.visible = false;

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

    assert!(super::should_activate_classic_f10(&chrome));
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &ks_fullscreen, KeyPlatform::Windows,),
        Some("view.fullScreen")
    );
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(
            &chrome,
            &ks_print_preview,
            KeyPlatform::Windows,
        ),
        Some("view.printPreview")
    );

    chrome.start_screen.visible = true;
    assert!(!super::should_activate_classic_f10(&chrome));
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &ks_fullscreen, KeyPlatform::Windows,),
        None
    );
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(
            &chrome,
            &ks_print_preview,
            KeyPlatform::Windows,
        ),
        None
    );
}

#[test]
fn start_screen_classic_menu_dismiss_focuses_workspace_root_not_canvas() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.active_dialog = ActiveDialog::None;
    chrome.backstage_open = false;
    chrome.start_screen.visible = false;

    assert_eq!(
        super::classic_menu_dismiss_focus_target(&chrome, false, false),
        Some(super::BackstageFocusTarget::Canvas)
    );

    chrome.start_screen.visible = true;
    assert_eq!(
        super::classic_menu_dismiss_focus_target(&chrome, false, false),
        Some(super::BackstageFocusTarget::WorkspaceRoot)
    );
    assert_eq!(
        super::classic_menu_dismiss_focus_target(&chrome, false, true),
        None
    );
    assert_eq!(
        super::classic_menu_dismiss_focus_target(&chrome, true, false),
        None
    );
    chrome.active_dialog = ActiveDialog::About;
    assert_eq!(
        super::classic_menu_dismiss_focus_target(&chrome, false, false),
        None
    );
}

#[test]
fn ribbon_collapse_flyout_opens_toggles_and_dismisses_on_escape_and_ctrl_f1() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    chrome.ribbon_collapsed = true;
    let mut loaded = false;

    // Clicking a tab opens its transient flyout; clicking again toggles it closed.
    let _ = super::select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
    assert_eq!(chrome.active_ribbon_tab, "insert");
    assert_eq!(chrome.ribbon_flyout_tab, Some("insert"));

    let _ = super::select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
    assert_eq!(chrome.ribbon_flyout_tab, None);

    // Clicking another tab switches flyout, and Escape dismisses it to Canvas.
    let _ = super::select_ribbon_tab_state(&mut chrome, "layout", &mut loaded);
    assert_eq!(chrome.ribbon_flyout_tab, Some("layout"));
    let (handled, focus) = super::handle_workspace_escape_state(&mut chrome);
    assert!(handled);
    assert_eq!(focus, Some(super::BackstageFocusTarget::Canvas));
    assert_eq!(chrome.ribbon_flyout_tab, None);

    // Ctrl+F1 maps to view.ribbonCollapsed when Start Screen is closed, and is suppressed when open.
    let ctrl_f1 = Keystroke {
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        key: "f1".to_owned(),
        key_char: None,
    };
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f1, KeyPlatform::Windows),
        Some("view.ribbonCollapsed")
    );
    chrome.start_screen.visible = true;
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f1, KeyPlatform::Windows),
        None
    );
}

#[test]
fn toggle_qat_slot_and_reset_persist_and_reject_unknown() {
    let root = std::env::temp_dir().join(format!("rocx-qat-toggle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init profile");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert_eq!(state.chrome.qat_slots.len(), 5);
    assert!(!state.toggle_qat_slot("bogus.nonexistent"));
    assert!(state.toggle_qat_slot("text.bold"));
    assert!(state.chrome.qat_slots.iter().any(|s| s == "text.bold"));

    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload");
    assert!(reloaded.qat_slots.iter().any(|s| s == "text.bold"));

    assert!(state.toggle_qat_slot("text.bold"));
    assert!(!state.chrome.qat_slots.iter().any(|s| s == "text.bold"));

    state.reset_qat_slots();
    assert_eq!(state.chrome.qat_slots, crate::profile::default_qat_slots());
    let reloaded_reset = DesktopSettings::load(&profile.settings_path()).expect("reload reset");
    assert_eq!(
        reloaded_reset.qat_slots,
        crate::profile::default_qat_slots()
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn object_navigator_lists_all_categories_computes_heading_counts_and_jumps_accurately() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES,
        CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK,
        REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    use crate::ui::object_navigator::{
        NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object,
    };

    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
                <w:p><w:r><w:t>Alpha beta gamma</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub</w:t></w:r></w:p>
                <w:p><w:r><w:t>Delta epsilon</w:t></w:r></w:p>
                <w:p><w:bookmarkStart w:id="0" w:name="TargetMark"/><w:r><w:t>Marked text</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>
                <w:p><w:hyperlink r:id="rLink1"><w:r><w:t>Example Link</w:t></w:r></w:hyperlink></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="SamplePic" descr="Sample Alt"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="SamplePic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Note host</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:commentRangeStart w:id="10"/><w:r><w:t>Commented text</w:t></w:r><w:commentRangeEnd w:id="10"/><w:r><w:commentReference w:id="10"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
              <w:footnote w:id="1"><w:p><w:r><w:t>Footnote body text</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="10" w:author="Reviewer"><w:p><w:r><w:t>Review note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let tiny_png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="r4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rLink1" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/><Relationship Id="rImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/></Relationships>"#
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
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
        ("word/media/img1.png".to_owned(), tiny_png),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();

    let model = collect_object_navigator(&mut session, Some(&layout));

    assert_eq!(model.count(NavigatorObjectKind::Tables), 1);
    assert_eq!(model.count(NavigatorObjectKind::Images), 1);
    assert_eq!(model.count(NavigatorObjectKind::Bookmarks), 1);
    assert_eq!(model.count(NavigatorObjectKind::Sections), 1);
    assert_eq!(model.count(NavigatorObjectKind::Hyperlinks), 1);
    assert_eq!(model.count(NavigatorObjectKind::Footnotes), 1);
    assert_eq!(model.count(NavigatorObjectKind::Endnotes), 0);
    assert_eq!(model.count(NavigatorObjectKind::Comments), 1);
    assert_eq!(model.count(NavigatorObjectKind::Fields), 0);

    // Verify LibreOffice v25.8 per-heading word & char counts.
    assert_eq!(model.heading_stats.len(), 2);
    // Heading 1 ("Intro") spans until end of doc (since Heading 2 is a child level).
    assert!(model.heading_stats[0].word_count > model.heading_stats[1].word_count);
    assert!(model.heading_stats[1].word_count >= 3);
    assert!(model.heading_stats[1].char_count >= "SubDelta epsilon".len());

    // Verify one-click jump moves caret to exact target paragraph for each object category.
    for kind in [
        NavigatorObjectKind::Tables,
        NavigatorObjectKind::Images,
        NavigatorObjectKind::Bookmarks,
        NavigatorObjectKind::Hyperlinks,
        NavigatorObjectKind::Footnotes,
        NavigatorObjectKind::Comments,
    ] {
        let item = &model.items(kind)[0];
        let expected_pid = item
            .target_paragraph_id
            .expect("object item must resolve target paragraph");
        jump_to_navigator_object(&mut session, item).expect("jump must succeed");
        assert_eq!(
            session.selection().focus().paragraph_id,
            expected_pid,
            "caret paragraph mismatch after jumping to {kind:?}"
        );
    }
}

#[test]
fn root_workspace_shortcuts_route_ctrl_g_and_ctrl_comma_to_goto_and_settings() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let ctrl_g = Keystroke {
        modifiers: ctrl,
        key: "g".to_owned(),
        key_char: None,
    };
    let ctrl_comma = Keystroke {
        modifiers: ctrl,
        key: ",".to_owned(),
        key_char: Some(",".to_owned()),
    };
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_g, KeyPlatform::Windows),
        Some("edit.goTo")
    );
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_comma, KeyPlatform::Windows),
        Some("app.settings")
    );
}

#[test]
fn root_workspace_shortcuts_route_f7_and_ctrl_f7_to_proofing_slots() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    let f7 = Keystroke {
        modifiers: Modifiers::default(),
        key: "f7".to_owned(),
        key_char: None,
    };
    let ctrl_f7 = Keystroke {
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        key: "f7".to_owned(),
        key_char: None,
    };
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &f7, KeyPlatform::Windows),
        Some("tools.spelling")
    );
    assert_eq!(
        super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f7, KeyPlatform::Windows),
        Some("tools.thesaurus")
    );
}

#[test]
fn keytips_classic_mnemonics_and_f6_landmark_traversal_work_across_modes() {
    use std::collections::BTreeSet;

    use rocx_commands::{CLASSIC_MENUS, DEFAULT_QAT_SLOTS, RIBBON_TABS};

    use super::keytips::{
        KeyTipLayer, KeyTipState, KeyTipStepOutcome, WorkspaceFocusRegion,
        WorkspaceRegionAvailability, classic_menu_index_for_mnemonic, cycle_workspace_region,
        parse_mnemonic, resolve_keytip_step, tab_keytip_entries, tab_slot_keytip_entries,
    };

    let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
    let all_tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();
    let top_tabs = tab_keytip_entries(&all_tab_ids);
    let top_codes: BTreeSet<&str> = top_tabs.iter().map(|e| e.code).collect();
    assert_eq!(top_codes.len(), top_tabs.len());

    for tab in RIBBON_TABS {
        let entries = tab_slot_keytip_entries(tab.id);
        let codes: BTreeSet<&str> = entries.iter().map(|e| e.code).collect();
        assert_eq!(codes.len(), entries.len(), "duplicate code in {}", tab.id);
    }

    let mut kt = KeyTipState::default();
    assert!(kt.toggle_top_bar());
    assert_eq!(kt.layer, KeyTipLayer::TopBar);
    assert_eq!(
        resolve_keytip_step(&mut kt, "h", &qat, &all_tab_ids),
        KeyTipStepOutcome::SelectTab("home")
    );
    assert_eq!(kt.layer, KeyTipLayer::TabCommands("home"));
    assert_eq!(
        resolve_keytip_step(&mut kt, "escape", &qat, &all_tab_ids),
        KeyTipStepOutcome::SteppedBack
    );
    assert_eq!(kt.layer, KeyTipLayer::TopBar);
    assert_eq!(
        resolve_keytip_step(&mut kt, "h", &qat, &all_tab_ids),
        KeyTipStepOutcome::SelectTab("home")
    );
    assert_eq!(
        resolve_keytip_step(&mut kt, "b", &qat, &all_tab_ids),
        KeyTipStepOutcome::ActivateSlot("text.bold")
    );
    assert!(!kt.active);

    assert_eq!(parse_mnemonic("&File"), ("File".to_owned(), Some((0, 'F'))));
    assert_eq!(
        parse_mnemonic("F&ormat"),
        ("Format".to_owned(), Some((1, 'O')))
    );
    let menu_ids: Vec<&str> = CLASSIC_MENUS.iter().map(|m| m.id).collect();
    assert_eq!(classic_menu_index_for_mnemonic(&menu_ids, 'f'), Some(0));
    assert_eq!(classic_menu_index_for_mnemonic(&menu_ids, 'r'), Some(7));

    let all_avail = WorkspaceRegionAvailability {
        chrome: true,
        left_pane: true,
        canvas: true,
        right_pane: true,
        status_bar: true,
    };
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::Chrome, false, all_avail),
        WorkspaceFocusRegion::LeftPane
    );
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::StatusBar, false, all_avail),
        WorkspaceFocusRegion::Chrome
    );
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::Chrome, true, all_avail),
        WorkspaceFocusRegion::StatusBar
    );

    let full_screen_avail = WorkspaceRegionAvailability {
        chrome: false,
        left_pane: false,
        canvas: true,
        right_pane: true,
        status_bar: false,
    };
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::Canvas, false, full_screen_avail),
        WorkspaceFocusRegion::RightPane
    );
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::RightPane, false, full_screen_avail),
        WorkspaceFocusRegion::Canvas
    );
}

#[test]
fn collapsed_ribbon_flyout_stays_open_while_buffering_keytips_and_unwinds_cleanly() {
    use rocx_commands::{DEFAULT_QAT_SLOTS, RIBBON_TABS};

    use super::keytips::{KeyTipLayer, KeyTipState, KeyTipStepOutcome, resolve_keytip_step};

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    chrome.ribbon_collapsed = true;
    let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
    let tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();

    let mut kt = KeyTipState::default();
    assert!(kt.toggle_top_bar());

    // Alt -> H opens Home tab flyout.
    let out_h = resolve_keytip_step(&mut kt, "h", &qat, &tab_ids);
    assert_eq!(out_h, KeyTipStepOutcome::SelectTab("home"));
    super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_h);
    assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

    // Typing 'P' buffers "P" (for "PB") and MUST keep the collapsed flyout open.
    let out_p = resolve_keytip_step(&mut kt, "p", &qat, &tab_ids);
    assert_eq!(out_p, KeyTipStepOutcome::Buffering);
    super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_p);
    assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

    // First Escape clears buffer "P" while staying in TabCommands("home"): flyout stays open.
    let out_esc1 = resolve_keytip_step(&mut kt, "escape", &qat, &tab_ids);
    assert_eq!(out_esc1, KeyTipStepOutcome::SteppedBack);
    assert_eq!(kt.layer, KeyTipLayer::TabCommands("home"));
    super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_esc1);
    assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

    // Second Escape steps back to TopBar: flyout closes cleanly.
    let out_esc2 = resolve_keytip_step(&mut kt, "escape", &qat, &tab_ids);
    assert_eq!(out_esc2, KeyTipStepOutcome::SteppedBack);
    assert_eq!(kt.layer, KeyTipLayer::TopBar);
    super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_esc2);
    assert_eq!(chrome.ribbon_flyout_tab, None);
}

#[test]
fn start_screen_dismissal_transitions_focus_to_canvas_only_when_closing() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = true;
    assert_eq!(
        super::dismiss_start_screen_state(&mut chrome),
        Some(super::BackstageFocusTarget::Canvas)
    );
    assert!(!chrome.start_screen.visible);

    // Dismissing again while already hidden returns None without stealing focus.
    assert_eq!(super::dismiss_start_screen_state(&mut chrome), None);

    // Escape on Document Library returns to Start Screen when opened from Start Screen,
    // or to Canvas when opened during active editing.
    chrome.document_library.visible = true;
    chrome.document_library.return_to_start_screen = true;
    assert_eq!(
        super::handle_workspace_escape_state(&mut chrome),
        (true, Some(super::BackstageFocusTarget::WorkspaceRoot))
    );
    assert!(!chrome.document_library.visible);
    assert!(chrome.start_screen.visible);

    chrome.start_screen.visible = false;
    chrome.document_library.visible = true;
    chrome.document_library.return_to_start_screen = false;
    assert_eq!(
        super::handle_workspace_escape_state(&mut chrome),
        (true, Some(super::BackstageFocusTarget::Canvas))
    );
    assert!(!chrome.document_library.visible);
    assert!(!chrome.start_screen.visible);
}

#[test]
fn save_start_screen_settings_state_persists_settings_and_returns_to_all() {
    let dir = std::env::temp_dir().join(format!("rocx-save-start-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let settings = profile.ensure_initialized().expect("init profile");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.chrome.start_screen.visible = true;
    state.chrome.start_screen.selected_category = super::StartScreenCategory::Settings;
    state.settings.show_start_screen = false;

    super::save_start_screen_settings_state(&mut state).expect("save settings");
    assert_eq!(
        state.chrome.start_screen.selected_category,
        super::StartScreenCategory::All
    );
    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload settings");
    assert!(!reloaded.show_start_screen);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn image_sidebar_command_errors_localize_across_all_14_locales() {
    use rocx_commands::CommandError;
    use rocx_i18n::Locale;
    use rocx_store::StoreRejection;

    let err = CommandError::Rejected(StoreRejection::DocumentProtected);
    let raw = err.to_string();
    let en_msg = super::localized_command_error(Locale::En, &err);
    assert!(!en_msg.trim().is_empty() && !en_msg.contains("??"));
    assert_ne!(en_msg, raw);

    for locale in Locale::ALL {
        let msg = super::localized_command_error(locale, &err);
        assert!(
            !msg.trim().is_empty() && !msg.contains("??"),
            "broken image error localization in {locale:?}: {msg}"
        );
        if locale != Locale::En {
            assert_ne!(
                msg, raw,
                "image command error stayed raw English in {locale:?}: {msg}"
            );
            assert_ne!(
                msg, en_msg,
                "image command error matched English in {locale:?}: {msg}"
            );
        }
    }
}

#[test]
fn escape_action_cancels_sticky_format_painter() {
    let root = std::env::temp_dir().join("rocx-sticky-painter-escape-test");
    let _ = std::fs::remove_dir_all(&root);
    let profile = ProfilePaths::from_root(root.clone());
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut nav_tab = super::NavigationTabKind::Headings;

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.formatPainterToggle").unwrap(),
            serde_json::json!({ "sticky": true }),
        ))
        .unwrap();
    assert!(state.session.format_painter().active);
    assert!(state.session.format_painter().sticky);

    assert!(super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.format_painter().active);
    assert!(!state.session.format_painter().sticky);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn form_canvas_interaction_dialog_and_object_navigator_m18_round_trip() {
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{ContentControlListItem, ContentControlLock, list_document_content_controls};

    use super::{NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // 1) ActiveDialog::ContentControl inserts checkbox (tabIndex 1) and dropdown (tabIndex 2) and email text (tabIndex 3).
    let mut cc_chk =
        super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(&session, None);
    cc_chk.kind = super::dialogs::formatting_dialogs::ContentControlDialogKind::Checkbox;
    cc_chk.alias = "Agree".to_owned();
    cc_chk.tag = "agree".to_owned();
    cc_chk.tab_index_text = "1".to_owned();
    cc_chk.checked = false;
    let chk_cmds = cc_chk.to_commands(catalog(Locale::En)).unwrap();
    for cmd in chk_cmds {
        session.execute_command(cmd).unwrap();
    }

    let mut cc_dd =
        super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(&session, None);
    cc_dd.kind = super::dialogs::formatting_dialogs::ContentControlDialogKind::DropDownList;
    cc_dd.alias = "Role".to_owned();
    cc_dd.tag = "role".to_owned();
    cc_dd.tab_index_text = "2".to_owned();
    cc_dd.items = vec![
        ContentControlListItem {
            display_text: "Editor".to_owned(),
            value: "editor".to_owned(),
        },
        ContentControlListItem {
            display_text: "Reviewer".to_owned(),
            value: "reviewer".to_owned(),
        },
    ];
    for cmd in cc_dd.to_commands(catalog(Locale::En)).unwrap() {
        session.execute_command(cmd).unwrap();
    }

    let mut cc_txt =
        super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(&session, None);
    cc_txt.kind = super::dialogs::formatting_dialogs::ContentControlDialogKind::PlainText;
    cc_txt.alias = "Email".to_owned();
    cc_txt.tag = "email".to_owned();
    cc_txt.tab_index_text = "3".to_owned();
    cc_txt.required = true;
    cc_txt.validation_kind =
        super::dialogs::formatting_dialogs::ContentControlValidationKind::Email;
    cc_txt.sample_value = "invalid".to_owned();
    assert!(cc_txt.live_validation_error().is_some());
    cc_txt.sample_value = "ada@rocx.dev".to_owned();
    assert!(cc_txt.live_validation_error().is_none());
    for cmd in cc_txt.to_commands(catalog(Locale::En)).unwrap() {
        session.execute_command(cmd).unwrap();
    }

    // 2) Canvas direct click toggles checkbox & opens dropdown inline picker dispatching insert.setContentControlValue.
    let controls = list_document_content_controls(session.package());
    let chk_id = controls[0].sdt_id;
    let dd_id = controls[1].sdt_id;
    let layout = session.ensure_layout().unwrap().clone();
    let (chk_page, chk_pt) = super::canvas_interaction::sdt_control_center_on_page(&layout, chk_id)
        .expect("checkbox layout rect");
    let chk_outcome =
        super::canvas_interaction::apply_canvas_form_click(&mut session, chk_page, chk_pt);
    assert!(matches!(
        chk_outcome,
        Some(
            super::canvas_interaction::CanvasFormClickOutcome::CheckboxToggled {
                checked: true,
                ..
            }
        )
    ));

    let layout2 = session.ensure_layout().unwrap().clone();
    let (dd_page, dd_pt) = super::canvas_interaction::sdt_control_center_on_page(&layout2, dd_id)
        .expect("dropdown layout rect");
    let dd_outcome =
        super::canvas_interaction::apply_canvas_form_click(&mut session, dd_page, dd_pt);
    let Some(super::canvas_interaction::CanvasFormClickOutcome::OpenPicker(picker)) = dd_outcome
    else {
        panic!("expected inline dropdown picker, got {dd_outcome:?}");
    };
    assert_eq!(picker.sdt_id, dd_id);
    super::canvas_interaction::apply_inline_form_picker_choice(&mut session, &picker, "reviewer")
        .unwrap();
    assert_eq!(
        list_document_content_controls(session.package())[1].current_value,
        "Reviewer"
    );

    // 3) Tab / Shift+Tab navigates in tabIndex order (dd_id -> txt_id -> dd_id).
    assert!(super::canvas_interaction::try_handle_form_tab_key(&mut session, true).unwrap());
    assert_eq!(session.selection().selected_sdt(), Some(controls[2].sdt_id));
    assert!(super::canvas_interaction::try_handle_form_tab_key(&mut session, false).unwrap());
    assert_eq!(session.selection().selected_sdt(), Some(dd_id));

    // 4) Edit existing control properties via ContentControlDialogState (set lock & validation).
    let mut cc_edit = super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
        &session,
        Some(chk_id),
    );
    assert_eq!(cc_edit.editing_sdt_id, Some(chk_id));
    cc_edit.lock = ContentControlLock::ContentLocked;
    cc_edit.alias = "Locked Agree".to_owned();
    for cmd in cc_edit.to_commands(catalog(Locale::En)).unwrap() {
        session.execute_command(cmd).unwrap();
    }
    assert_eq!(
        list_document_content_controls(session.package())[0].lock,
        ContentControlLock::ContentLocked
    );
    assert_eq!(
        crate::chrome_router::dialog_for_slot("form.properties"),
        Some(ActiveDialog::ContentControl)
    );
    assert_eq!(
        crate::chrome_router::dialog_for_slot("insert.contentControl"),
        Some(ActiveDialog::ContentControl)
    );

    // 5) Object Navigator lists Shapes/Text Boxes, SmartArt, Equations, Media/OLE, and Form Controls + click navigation.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").unwrap(),
            serde_json::json!({ "preset": "star5" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.smartArt").unwrap(),
            serde_json::json!({ "layout": "basicProcess" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            serde_json::json!({ "latex": "\\frac{a}{b}" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.media").unwrap(),
            serde_json::json!({ "url": "https://example.com/clip.mp4", "label": "Clip" }),
        ))
        .unwrap();

    let nav_layout = session.ensure_layout().unwrap().clone();
    let nav_model = collect_object_navigator(&mut session, Some(&nav_layout));
    assert!(nav_model.count(NavigatorObjectKind::ShapesAndTextBoxes) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::SmartArt) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::Equations) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::MediaOle) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::FormControls) >= 3);

    for kind in [
        NavigatorObjectKind::ShapesAndTextBoxes,
        NavigatorObjectKind::SmartArt,
        NavigatorObjectKind::Equations,
        NavigatorObjectKind::MediaOle,
        NavigatorObjectKind::FormControls,
    ] {
        let item = &nav_model.items(kind)[0];
        jump_to_navigator_object(&mut session, item).expect("jump succeeds");
    }
}

#[test]
fn issue6_dropped_images_insert_in_forward_order() {
    let dir = std::env::temp_dir().join(format!(
        "rocx-issue6-drop-order-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let make_png = |w: u32, h: u32, path: std::path::PathBuf| {
        let mut img = image::RgbaImage::new(w, h);
        for p in img.pixels_mut() {
            *p = image::Rgba([20, 80, 160, 255]);
        }
        img.save(&path).unwrap();
        path
    };
    let p1 = make_png(16, 16, dir.join("01-first.png"));
    let p2 = make_png(32, 16, dir.join("02-second.png"));
    let p3 = make_png(48, 16, dir.join("03-third.png"));

    let profile = crate::profile::ProfilePaths::from_root(dir.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let outcome = super::execute_dropped_paths_on_state(&mut state, &[p1, p2, p3], None);
    assert_eq!(outcome, super::DroppedPathsExecOutcome::InsertedImages);

    let list = state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.listObjects").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    let images = list.data["images"].as_array().expect("images array");
    assert_eq!(images.len(), 3);
    let node_ids: Vec<u64> = images
        .iter()
        .map(|e| e["nodeId"].as_u64().unwrap_or(0))
        .collect();
    assert!(
        node_ids[0] > 0 && node_ids[0] < node_ids[1] && node_ids[1] < node_ids[2],
        "expected document pre-order nodeIds to match forward drop order [img1, img2, img3], got {node_ids:?}"
    );
    fn find_extent_cx(elem: &rocx_store::OoxmlElement) -> Option<u64> {
        if elem.local_name.as_ref() == "extent"
            && let Some(cx) = elem
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "cx")
                .and_then(|a| a.value.parse::<u64>().ok())
        {
            return Some(cx);
        }
        for child in &elem.children {
            if let rocx_store::OoxmlNode::Element(ce) = child
                && let Some(cx) = find_extent_cx(ce)
            {
                return Some(cx);
            }
        }
        None
    }

    let part = state.session.package().main_part();
    let mut cxs = Vec::with_capacity(3);
    for nid in node_ids {
        let drawing = rocx_store::ops::find_element_in_part(part, rocx_contracts::NodeId(nid))
            .expect("drawing element in main part");
        cxs.push(find_extent_cx(drawing).expect("wp:extent cx on drawing"));
    }
    assert!(
        cxs[0] > 0 && cxs[0] < cxs[1] && cxs[1] < cxs[2],
        "expected strictly increasing extent cx for [16px, 32px, 48px] in forward order, got {cxs:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn should_auto_save_docx_guards_non_docx_clean_unsaved_read_only_and_off() {
    use crate::profile::AutoSaveInterval;
    use rocx_io::FormatId;

    assert!(super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Off,
        true,
        false,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        false,
        false,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        true,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Odt,
        false,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Pdf,
        false,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Rtf,
        false,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Docx,
        true,
        false
    ));
    assert!(!super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Docx,
        false,
        true
    ));
}

#[test]
fn file_exit_slot_routes_to_host_exit_and_respects_unsaved_changes_guard() {
    use crate::chrome_router::HostRequestedAction;
    use crate::state::PendingLifecycleAction;

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-exit-test"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let mut cb = NoopChromeCallbacks;
    let res = HostChromeRouter::activate_slot(&mut state, "file.exit", None, &mut cb);
    assert_eq!(
        res,
        ChromeActivationResult::HostActionRequested {
            slot_id: "file.exit",
            action: HostRequestedAction::Exit,
        }
    );

    assert!(state.request_window_close());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "unsaved" }),
        ))
        .expect("insert text");
    assert!(state.is_dirty());
    assert!(!state.request_window_close());
    assert_eq!(
        state.chrome.active_dialog,
        ActiveDialog::UnsavedChangesPrompt
    );
    assert_eq!(
        state.pending_lifecycle_action,
        Some(PendingLifecycleAction::CloseWindow)
    );

    assert_eq!(
        state.confirm_discard_for_pending(None),
        Some(PendingLifecycleAction::CloseWindow)
    );
    assert!(state.close_confirmed);
    assert!(state.request_window_close());
}

#[test]
fn launch_master_subdoc_sdi_sets_open_path_and_reports_errors() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-ui-master-launch-{nanos}"));
    let chapters = root.join("chapters");
    std::fs::create_dir_all(&chapters).unwrap();
    let master_path = root.join("master.docx");
    let ch1_path = chapters.join("ch1.docx");
    std::fs::write(&master_path, b"master").unwrap();
    std::fs::write(&ch1_path, b"ch1").unwrap();

    let session = EditorSession::from_package(
        rocx_store::OoxmlPackage::new_blank(),
        Some(master_path),
        SessionConfig::default(),
    )
    .expect("from_package");
    let profile = ProfilePaths::from_root(root.join("profile"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.chrome.last_status_banner = Some("stale notice".to_owned());

    let mut captured_spec = None;
    let launched = super::launch_master_subdoc_sdi_with(&mut state, "chapters/ch1.docx", |spec| {
        captured_spec = Some(spec.clone());
        Ok(42)
    });
    assert!(launched);
    assert_eq!(
        captured_spec.as_ref().and_then(|s| s.open_path.as_ref()),
        Some(&ch1_path)
    );
    assert!(state.chrome.last_status_banner.is_none());

    // Missing file reports descriptive non-fatal banner without calling spawner.
    let mut spawn_called = false;
    let missing = super::launch_master_subdoc_sdi_with(&mut state, "chapters/missing.docx", |_| {
        spawn_called = true;
        Ok(1)
    });
    assert!(!missing);
    assert!(!spawn_called);
    assert!(state.chrome.last_status_banner.is_some());

    // Spawn error reports banner cleanly.
    let spawn_err = super::launch_master_subdoc_sdi_with(&mut state, "chapters/ch1.docx", |_| {
        Err(crate::native_io::NativeIoError::SpawnFailed(
            "denied".to_owned(),
        ))
    });
    assert!(!spawn_err);
    assert!(
        state
            .chrome
            .last_status_banner
            .as_deref()
            .is_some_and(|msg| msg.contains("denied"))
    );

    let _ = std::fs::remove_dir_all(&root);
}
