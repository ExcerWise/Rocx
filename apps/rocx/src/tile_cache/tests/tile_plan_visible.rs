use super::*;

#[test]
fn tile_plan_covers_visible_pages_and_one_overscan_ring_bounded_by_viewport() {
    let zoom = 1.0;
    let os_scale = 2.0_f32;
    let page_w = 612.0;
    let page_h = 792.0;
    let gap = 16.0;
    let mut pages = Vec::with_capacity(100);
    let mut hashes = Vec::with_capacity(100);
    for i in 0..100 {
        let y = 16.0 + (i as f64) * (page_h + gap);
        pages.push(PlannerPageBounds {
            page_index: i,
            width_pt: page_w,
            height_pt: page_h,
            content_x_px: 144.0,
            content_y_px: y,
            content_width_px: page_w * zoom,
            content_height_px: page_h * zoom,
            visible_y_min_pt: 0.0,
            visible_y_max_pt: page_h,
        });
        hashes.push(1000 + i as u64);
    }

    // Scroll around page 25 in a 100-page document (`page 25` starts at 16 + 25*808 = 20216).
    let viewport = (0.0, 20_200.0, 900.0, 820.0);
    let plan = plan_visible_tiles(&pages, &hashes, viewport, zoom, os_scale);

    assert!(!plan.is_empty(), "visible viewport must schedule tiles");
    assert!(
        plan.iter().all(|t| (24..=26).contains(&t.key.page_index)),
        "offscreen pages far from page 25 must never be rasterized"
    );
    assert!(
        plan.len() <= 36,
        "tile count must stay bounded to visible + 1 overscan ring, got {}",
        plan.len()
    );
    // Overscan ring of 1 tile below viewport top/bottom includes row 0 of page 26 when within 1 tile.
    assert!(
        plan.iter()
            .any(|t| t.key.page_index == 26 && t.key.row == 0),
        "1-tile overscan ring should preload row 0 of page 26 just below viewport"
    );
    assert!(
        !plan
            .iter()
            .any(|t| t.key.page_index == 0 || t.key.page_index == 99),
        "pages 0 and 99 must not be planned"
    );
}

#[test]
fn rgba_to_bgra_swaps_red_and_blue_preserves_alpha_and_rejects_bad_len() {
    let src = [10_u8, 20, 30, 255, 1, 2, 3, 128];
    let bgra = rgba_to_bgra(&src, 2, 1).expect("matching 2x1 RGBA buffer succeeds");
    assert_eq!(bgra, [30_u8, 20, 10, 255, 3, 2, 1, 128]);

    assert_eq!(
        rgba_to_bgra(&[1, 2, 3], 1, 1),
        Err(TileConversionError::LengthMismatch {
            expected: 4,
            actual: 3
        })
    );
    assert_eq!(
        rgba_to_bgra(&src, 1, 1),
        Err(TileConversionError::LengthMismatch {
            expected: 4,
            actual: 8
        })
    );

    let mut in_place = src;
    rgba_to_bgra_in_place(&mut in_place, 2, 1).expect("in-place conversion succeeds");
    assert_eq!(in_place.as_slice(), bgra.as_slice());

    let tile = rocx_render::RgbaTile {
        width_px: 2,
        height_px: 1,
        pixels: src.to_vec(),
    };
    let owned_img =
        super::super::rgba_tile_into_render_image(tile).expect("owned in-place tile conversion");
    assert_eq!(owned_img.size(0).width.0, 2);
    assert_eq!(owned_img.size(0).height.0, 1);
}

#[test]
fn lru_eviction_respects_max_tile_cache_bytes_and_returns_dropped_images_for_window_drop_image() {
    // Each 16x16 RGBA tile is 1024 bytes; budget allows 2 tiles (2048 bytes).
    let (img_a, size_a) = make_synthetic_render_image(16, 16, 11);
    let (img_b, size_b) = make_synthetic_render_image(16, 16, 22);
    let (img_c, size_c) = make_synthetic_render_image(16, 16, 33);
    let mut cache = TileCache::with_budget(size_a * 2);

    let key_a = TileKey {
        page_index: 0,
        content_hash: 1,
        scale_key_milli: 2000,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    let key_b = TileKey { col: 1, ..key_a };
    let key_c = TileKey { col: 2, ..key_a };

    cache.insert_image(key_a, size_a, Arc::clone(&img_a));
    cache.insert_image(key_b, size_b, Arc::clone(&img_b));
    // Touch A so B becomes least recently used.
    assert!(cache.get_and_touch(&key_a).is_some());
    cache.insert_image(key_c, size_c, Arc::clone(&img_c));

    assert!(cache.current_bytes() <= cache.max_bytes());
    assert!(cache.contains(&key_a));
    assert!(!cache.contains(&key_b));
    assert!(cache.contains(&key_c));

    let drops = cache.take_pending_gpu_drops();
    assert_eq!(drops.len(), 1);
    assert!(Arc::ptr_eq(&drops[0], &img_b));
    assert!(cache.take_pending_gpu_drops().is_empty());
}

#[test]
fn dirty_revision_invalidates_changed_pages_via_content_hash_key() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page One Unchanged" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page Two Original" }),
        ))
        .unwrap();

    let rev0 = session.snapshot().revision;
    let _ = session.ensure_layout().unwrap();
    let layout0 = session.cached_layout().unwrap().clone();
    assert_eq!(layout0.pages.len(), 2);

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let opts = PaintOptions {
        include_proofing_squiggles: false,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        ..PaintOptions::default()
    };
    let mut paint_cache = PagePaintCache::default();
    paint_cache
        .ensure_painted(rev0, &layout0, session.package(), &fonts, &opts)
        .unwrap();
    let (list0, p0_hash0) = paint_cache.page(0).unwrap();
    let (_, p1_hash0) = paint_cache.page(1).unwrap();

    // Sync tile rasterization fallback produces a non-empty RenderImage cleanly.
    let scheduled = plan_visible_tiles(
        &[PlannerPageBounds {
            page_index: 0,
            width_pt: layout0.pages[0].width_pt,
            height_pt: layout0.pages[0].height_pt,
            content_x_px: 0.0,
            content_y_px: 0.0,
            content_width_px: layout0.pages[0].width_pt,
            content_height_px: layout0.pages[0].height_pt,
            visible_y_min_pt: 0.0,
            visible_y_max_pt: layout0.pages[0].height_pt,
        }],
        paint_cache.page_hashes(),
        (0.0, 0.0, 800.0, 900.0),
        1.0,
        1.0,
    );
    assert!(!scheduled.is_empty());
    let mut tile_cache = TileCache::default();
    let first_img = tile_cache
        .rasterize_sync_if_missing(&list0, &scheduled[0], &fonts)
        .expect("sync fallback rasterizes first tile cleanly");
    assert!(tile_cache.contains(&scheduled[0].key));
    assert!(Arc::ptr_eq(
        &tile_cache.get_and_touch(&scheduled[0].key).unwrap(),
        &first_img
    ));

    // Edit page 2 only; page 1 content hash must remain identical while page 2 changes.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": " Edited" }),
        ))
        .unwrap();
    let rev1 = session.snapshot().revision;
    let _ = session.ensure_layout().unwrap();
    let layout1 = session.cached_layout().unwrap().clone();
    paint_cache
        .ensure_painted(rev1, &layout1, session.package(), &fonts, &opts)
        .unwrap();
    let (_, p0_hash1) = paint_cache.page(0).unwrap();
    let (_, p1_hash1) = paint_cache.page(1).unwrap();

    assert_eq!(p0_hash0, p0_hash1, "unchanged page 0 keeps its tile key");
    assert_ne!(p1_hash0, p1_hash1, "dirty page 1 gets a new content hash");
}

#[test]
fn stale_background_tile_completion_rejects_mismatched_revision_and_scale() {
    let (live_img, tile_bytes) = make_synthetic_render_image(16, 16, 10);
    let (stale_rev_img, _) = make_synthetic_render_image(16, 16, 20);
    let (stale_scale_img, _) = make_synthetic_render_image(16, 16, 30);
    let (fresh_img, _) = make_synthetic_render_image(16, 16, 40);

    // Single-tile budget ensures any erroneous insert would evict `live_key`.
    let mut cache = TileCache::with_budget(tile_bytes);
    let live_hashes = vec![777_u64];
    let live_scale = 2000_u32;

    let live_key = TileKey {
        page_index: 0,
        content_hash: 777,
        scale_key_milli: live_scale,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    assert!(cache.accept_rasterized_tile(
        live_key,
        tile_bytes,
        Arc::clone(&live_img),
        &live_hashes,
        live_scale,
    ));
    assert!(cache.contains(&live_key));

    let stale_rev_key = TileKey {
        content_hash: 111,
        col: 1,
        ..live_key
    };
    cache.mark_in_flight(stale_rev_key);
    assert!(!cache.accept_rasterized_tile(
        stale_rev_key,
        tile_bytes,
        stale_rev_img,
        &live_hashes,
        live_scale,
    ));
    assert!(!cache.is_in_flight(&stale_rev_key));
    assert!(!cache.contains(&stale_rev_key));
    assert!(cache.contains(&live_key));
    assert!(cache.take_pending_gpu_drops().is_empty());

    let stale_scale_key = TileKey {
        scale_key_milli: 1500,
        col: 2,
        ..live_key
    };
    cache.mark_in_flight(stale_scale_key);
    assert!(!cache.accept_rasterized_tile(
        stale_scale_key,
        tile_bytes,
        stale_scale_img,
        &live_hashes,
        live_scale,
    ));
    assert!(!cache.is_in_flight(&stale_scale_key));
    assert!(!cache.contains(&stale_scale_key));
    assert!(cache.contains(&live_key));
    assert!(cache.take_pending_gpu_drops().is_empty());

    let fresh_key = TileKey { col: 1, ..live_key };
    cache.mark_in_flight(fresh_key);
    assert!(cache.accept_rasterized_tile(
        fresh_key,
        tile_bytes,
        Arc::clone(&fresh_img),
        &live_hashes,
        live_scale,
    ));
    assert!(!cache.is_in_flight(&fresh_key));
    assert!(cache.contains(&fresh_key));
    // Evicted `live_img` cleanly queued for window.drop_image.
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);
}

#[test]
fn paint_cache_repaints_when_markup_filter_or_active_comment_changes_at_same_revision() {
    use std::collections::BTreeSet;

    use rocx_commands::DocumentSelection;
    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_layout::CaretPosition;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, StoryScope, WarningCollector, build_ooxml_part,
        ensure_part, read_xml_bounded,
    };

    let blank = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut pkg = blank.package().clone();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Base </w:t></w:r>
                  <w:ins w:id="1" w:author="Alice" w:date="2026-11-22T00:00:00Z"><w:r><w:t>Added</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText>Removed</w:delText></w:r></w:del>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(16);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let mut session =
        EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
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
            CommandId::new("comment.create").unwrap(),
            json!({ "text": "Comment note" }),
        ))
        .unwrap();
    let cid = session
        .active_comment_id()
        .expect("created comment id")
        .to_owned();
    session.set_active_comment_id(None);
    session.set_markup_mode(MarkupViewMode::AllMarkup);

    let rev = session.snapshot().revision;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut paint_cache = PagePaintCache::default();

    let layout_all = session.ensure_layout().unwrap().clone();
    let opts_base = PaintOptions {
        include_proofing_squiggles: false,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        markup_mode: session.markup_mode(),
        show_comment_highlights: session.markup_filter().show_comments,
        active_comment_id: None,
        show_formatting_marks: false,
        dark_canvas: false,
        visual_aids: rocx_paint_ir::VisualAidPaintConfig::default(),
        ..PaintOptions::default()
    };
    paint_cache
        .ensure_painted(rev, &layout_all, session.package(), &fonts, &opts_base)
        .unwrap();
    let hashes_base = paint_cache.page_hashes().to_vec();

    // 1) Selecting active_comment_id at identical revision & layout updates display lists.
    let opts_active_comment = PaintOptions {
        active_comment_id: Some(cid),
        ..opts_base.clone()
    };
    paint_cache
        .ensure_painted(
            rev,
            &layout_all,
            session.package(),
            &fonts,
            &opts_active_comment,
        )
        .unwrap();
    let hashes_active_comment = paint_cache.page_hashes().to_vec();
    assert_ne!(
        hashes_active_comment, hashes_base,
        "active_comment_id highlight must trigger repaint at identical revision"
    );

    // 2) Hiding reviewer "Alice" via MarkupFilter at identical revision & show_comments updates display lists.
    let mut hidden = BTreeSet::new();
    hidden.insert("Alice".to_owned());
    session.set_markup_filter(MarkupFilter {
        show_insertions_deletions: true,
        show_formatting: true,
        show_comments: true,
        hidden_authors: hidden,
    });
    assert_eq!(session.snapshot().revision, rev);
    let layout_filtered = session.ensure_layout().unwrap().clone();
    paint_cache
        .ensure_painted(
            rev,
            &layout_filtered,
            session.package(),
            &fonts,
            &opts_active_comment,
        )
        .unwrap();
    let hashes_filtered = paint_cache.page_hashes().to_vec();
    assert_ne!(
        hashes_filtered, hashes_active_comment,
        "MarkupFilter reviewer change must trigger repaint at identical revision"
    );

    // 3) Switching MarkupViewMode to NoMarkup at identical revision updates display lists.
    session.set_markup_mode(MarkupViewMode::NoMarkup);
    assert_eq!(session.snapshot().revision, rev);
    let layout_no_markup = session.ensure_layout().unwrap().clone();
    let opts_no_markup = PaintOptions {
        markup_mode: session.markup_mode(),
        show_comment_highlights: session.markup_filter().show_comments,
        active_comment_id: None,
        ..opts_base
    };
    paint_cache
        .ensure_painted(
            rev,
            &layout_no_markup,
            session.package(),
            &fonts,
            &opts_no_markup,
        )
        .unwrap();
    let hashes_no_markup = paint_cache.page_hashes().to_vec();
    assert_ne!(
        hashes_no_markup, hashes_filtered,
        "MarkupViewMode change must trigger repaint at identical revision"
    );
}

#[test]
fn tile_cache_key_distinguishes_formatting_marks_flag() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            json!({ "text": "Hello world" }),
        ))
        .expect("insert");
    let rev = session.snapshot().revision;
    let layout = session.ensure_layout().expect("layout").clone();

    let opts_off = PaintOptions {
        show_formatting_marks: false,
        ..PaintOptions::default()
    };
    let opts_on = PaintOptions {
        show_formatting_marks: true,
        ..PaintOptions::default()
    };

    let key_off = super::super::PaintCacheKey::from_inputs(rev, &layout, &opts_off);
    let key_on = super::super::PaintCacheKey::from_inputs(rev, &layout, &opts_on);
    assert_ne!(key_off, key_on);

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut paint_cache = PagePaintCache::default();
    paint_cache
        .ensure_painted(rev, &layout, session.package(), &fonts, &opts_off)
        .expect("paint off");
    let hashes_off = paint_cache.page_hashes().to_vec();

    paint_cache
        .ensure_painted(rev, &layout, session.package(), &fonts, &opts_on)
        .expect("paint on");
    let hashes_on = paint_cache.page_hashes().to_vec();
    assert_ne!(hashes_off, hashes_on);

    let bounds = PlannerPageBounds {
        page_index: 0,
        width_pt: layout.pages[0].width_pt,
        height_pt: layout.pages[0].height_pt,
        content_x_px: 0.0,
        content_y_px: 0.0,
        content_width_px: layout.pages[0].width_pt,
        content_height_px: layout.pages[0].height_pt,
        visible_y_min_pt: 0.0,
        visible_y_max_pt: layout.pages[0].height_pt,
    };
    let tiles_off = plan_visible_tiles(
        std::slice::from_ref(&bounds),
        &hashes_off,
        (0.0, 0.0, 800.0, 800.0),
        1.0,
        1.0,
    );
    let tiles_on = plan_visible_tiles(&[bounds], &hashes_on, (0.0, 0.0, 800.0, 800.0), 1.0, 1.0);
    assert_ne!(tiles_off[0].key, tiles_on[0].key);

    let mut tile_cache = TileCache::with_budget(1024 * 1024);
    tile_cache
        .rasterize_sync_if_missing(
            paint_cache.page(0).map(|(dl, _)| dl).unwrap().as_ref(),
            &tiles_off[0],
            &fonts,
        )
        .expect("rasterize");
    assert!(tile_cache.contains(&tiles_off[0].key));

    paint_cache
        .ensure_painted(rev, &layout, session.package(), &fonts, &opts_on)
        .expect("repaint on");
    let refreshed_hashes = paint_cache.page_hashes().to_vec();
    tile_cache.prune_stale_pages(&refreshed_hashes);
    assert!(!tile_cache.contains(&tiles_off[0].key));
}

#[test]
fn tile_cache_key_distinguishes_dark_canvas_flag() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            json!({ "text": "Dark canvas cache test" }),
        ))
        .expect("insert");
    let rev = session.snapshot().revision;
    let layout = session.ensure_layout().expect("layout").clone();

    let opts_light = PaintOptions {
        dark_canvas: false,
        ..PaintOptions::default()
    };
    let opts_dark = PaintOptions {
        dark_canvas: true,
        ..PaintOptions::default()
    };

    let key_light = super::super::PaintCacheKey::from_inputs(rev, &layout, &opts_light);
    let key_dark = super::super::PaintCacheKey::from_inputs(rev, &layout, &opts_dark);
    assert_ne!(key_light, key_dark);

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut paint_cache = PagePaintCache::default();
    paint_cache
        .ensure_painted(rev, &layout, session.package(), &fonts, &opts_light)
        .expect("paint light");
    let hashes_light = paint_cache.page_hashes().to_vec();

    paint_cache
        .ensure_painted(rev, &layout, session.package(), &fonts, &opts_dark)
        .expect("paint dark");
    let hashes_dark = paint_cache.page_hashes().to_vec();
    assert_ne!(hashes_light, hashes_dark);

    let opts_spotlight = PaintOptions {
        visual_aids: rocx_paint_ir::VisualAidPaintConfig {
            show_style_spotlight: true,
            ..rocx_paint_ir::VisualAidPaintConfig::default()
        },
        ..PaintOptions::default()
    };
    assert_ne!(
        super::super::PaintCacheKey::from_inputs(rev, &layout, &opts_light),
        super::super::PaintCacheKey::from_inputs(rev, &layout, &opts_spotlight)
    );
    paint_cache
        .ensure_painted(rev, &layout, session.package(), &fonts, &opts_spotlight)
        .expect("paint spotlight");
    assert_ne!(hashes_light, paint_cache.page_hashes());
}
