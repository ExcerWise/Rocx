use super::*;

#[test]
fn visible_thumbnail_range_covers_pages_past_32_and_clamps_to_total() {
    let total_pages = 200;
    let item_h = 184.0_f32;
    let viewport_h = 736.0_f32; // 4 visible items
    let overscan = 4_usize;
    let scroll_y_page_150 = 150.0_f32 * item_h;

    let range = super::super::visible_thumbnail_range(
        total_pages,
        scroll_y_page_150,
        viewport_h,
        item_h,
        overscan,
    );
    assert!(
        range.contains(&150),
        "range {range:?} must include page 150"
    );
    assert!(
        range.start >= 146 && range.end <= 158,
        "range {range:?} should center around 150..154 with overscan 4"
    );
    let visible_count = (viewport_h / item_h).ceil() as usize;
    assert!(
        range.len() <= visible_count + 2 * overscan,
        "window {} exceeded visible({visible_count}) + 2*overscan({})",
        range.len(),
        2 * overscan
    );

    // Near the end of the document, end clamps to total_pages.
    let tail_range = super::super::visible_thumbnail_range(
        total_pages,
        198.0_f32 * item_h,
        viewport_h,
        item_h,
        overscan,
    );
    assert_eq!(tail_range.end, total_pages);
    assert!(tail_range.contains(&199));

    // Edge cases: empty doc, non-positive sizes, negative scroll.
    assert_eq!(
        super::super::visible_thumbnail_range(0, 100.0, viewport_h, item_h, overscan),
        0..0
    );
    assert_eq!(
        super::super::visible_thumbnail_range(total_pages, 0.0, 0.0, item_h, overscan),
        0..0
    );
    assert_eq!(
        super::super::visible_thumbnail_range(total_pages, 0.0, viewport_h, 0.0, overscan),
        0..0
    );
    assert_eq!(
        super::super::visible_thumbnail_range(total_pages, -50.0, viewport_h, item_h, overscan),
        0..8
    );
}

#[test]
fn visible_thumbnail_grid_range_aligns_rows_handles_partial_rows_and_clamps_scroll() {
    let row_stride = 192.0_f32;
    let viewport_h = 384.0_f32; // 2 visible rows

    // 10 pages across 3 columns -> 4 rows (row 3 has 1 page: index 9).
    let range_top =
        super::super::visible_thumbnail_grid_range(10, 0.0, viewport_h, row_stride, 0, 3);
    assert_eq!(range_top, 0..6);
    assert_eq!(range_top.start % 3, 0);

    // With overscan=1 scrolled to row 1, covers rows 0..=3 clamped to total_pages=10.
    let range_mid =
        super::super::visible_thumbnail_grid_range(10, row_stride, viewport_h, row_stride, 1, 3);
    assert_eq!(range_mid, 0..10);

    // Scroll past bottom after widening from 1 col to 4 cols clamps to tail rows instead of empty.
    let range_widened_bottom = super::super::visible_thumbnail_grid_range(
        200,
        150.0_f32 * row_stride,
        576.0,
        row_stride,
        1,
        4,
    );
    // 200 pages / 4 cols = 50 rows; 3 visible rows at bottom + 1 overscan row = rows 46..50 -> 184..200.
    assert_eq!(range_widened_bottom, 184..200);
    assert_eq!(range_widened_bottom.start % 4, 0);

    // Partial last row with 2 columns (7 pages -> 4 rows, last row has page 6).
    let range_two_col = super::super::visible_thumbnail_grid_range(
        7,
        2.0 * row_stride,
        viewport_h,
        row_stride,
        0,
        2,
    );
    assert_eq!(range_two_col, 4..7);

    // columns == 0 falls back safely to 1 column; invalid viewport/stride/zero pages yield 0..0.
    assert_eq!(
        super::super::visible_thumbnail_grid_range(10, 0.0, viewport_h, row_stride, 1, 0),
        0..3
    );
    assert_eq!(
        super::super::visible_thumbnail_grid_range(0, 0.0, viewport_h, row_stride, 1, 3),
        0..0
    );
    assert_eq!(
        super::super::visible_thumbnail_grid_range(10, 0.0, f32::NAN, row_stride, 1, 3),
        0..0
    );
    assert_eq!(
        super::super::visible_thumbnail_grid_range(10, f32::INFINITY, viewport_h, row_stride, 0, 2),
        0..4
    );
    assert_eq!(
        super::super::visible_thumbnail_grid_range(10, 0.0, viewport_h, -1.0, 1, 3),
        0..0
    );
}

#[test]
fn thumbnail_cache_evicts_lru_beyond_64_entries() {
    assert_eq!(super::super::MAX_CACHED_THUMBNAILS, 64);
    let mut cache = super::super::ThumbnailCache::default();

    // Insert 64 entries (pages 0..64), then touch page 0 so it becomes MRU.
    for page_index in 0..64 {
        let (img, _) = make_synthetic_render_image(16, 16, page_index as u8);
        let key = super::super::ThumbnailKey::new(page_index, 100 + page_index as u64, false);
        cache.insert(key, img);
    }
    assert_eq!(cache.len(), 64);

    let touched_key = super::super::ThumbnailKey::new(0, 100, false);
    assert!(cache.get_and_touch(&touched_key).is_some());

    // Insert 16 more entries (pages 64..80); total inserted = 80.
    for page_index in 64..80 {
        let (img, _) = make_synthetic_render_image(16, 16, page_index as u8);
        let key = super::super::ThumbnailKey::new(page_index, 100 + page_index as u64, false);
        cache.insert(key, img);
    }

    assert!(cache.len() <= super::super::MAX_CACHED_THUMBNAILS);
    assert_eq!(cache.len(), 64);
    // Page 0 was touched recently so it remains resident; pages 1..=16 were evicted.
    assert!(cache.contains(&touched_key));
    for evicted_idx in 1..=16 {
        let evicted_key =
            super::super::ThumbnailKey::new(evicted_idx, 100 + evicted_idx as u64, false);
        assert!(
            !cache.contains(&evicted_key),
            "LRU page {evicted_idx} should have been evicted"
        );
    }
    for recent_idx in 64..80 {
        let recent_key =
            super::super::ThumbnailKey::new(recent_idx, 100 + recent_idx as u64, false);
        assert!(
            cache.contains(&recent_key),
            "MRU page {recent_idx} must remain resident"
        );
    }
    assert_eq!(cache.take_pending_gpu_drops().len(), 16);
}

#[test]
fn thumbnail_cache_tracks_in_flight_and_formatting_marks_acceptance() {
    let mut cache = super::super::ThumbnailCache::with_capacity(4);
    assert!(cache.is_empty());
    assert_eq!(cache.max_entries(), 4);

    let key_off = super::super::ThumbnailKey::new(0, 111, false);
    let key_on = super::super::ThumbnailKey::new(0, 111, true);
    let (img_off, _) = make_synthetic_render_image(8, 8, 10);
    let (img_on, _) = make_synthetic_render_image(8, 8, 20);

    assert!(cache.mark_in_flight(key_off));
    assert!(!cache.mark_in_flight(key_off));
    assert!(cache.is_in_flight(&key_off));
    cache.clear_in_flight(&key_off);
    assert!(!cache.is_in_flight(&key_off));

    assert!(!cache.accept_rasterized(key_off, None, &[111], false));
    assert!(!cache.accept_rasterized(key_off, Some(Arc::clone(&img_off)), &[999], false));
    assert!(!cache.accept_rasterized(key_off, Some(Arc::clone(&img_off)), &[111], true));
    assert!(cache.is_empty());

    assert!(cache.accept_rasterized(key_off, Some(Arc::clone(&img_off)), &[111], false));
    assert!(cache.accept_rasterized(key_on, Some(Arc::clone(&img_on)), &[111], true));
    assert_eq!(cache.len(), 2);
    assert!(Arc::ptr_eq(&cache.peek(&key_off).unwrap(), &img_off));
    assert!(Arc::ptr_eq(&cache.peek(&key_on).unwrap(), &img_on));
}

#[test]
fn thumbnail_cache_prunes_stale_clears_and_respects_zero_capacity() {
    let mut cache = super::super::ThumbnailCache::with_capacity(4);
    let key_off = super::super::ThumbnailKey::new(0, 111, false);
    let key_on = super::super::ThumbnailKey::new(0, 111, true);
    let (img_off, _) = make_synthetic_render_image(8, 8, 10);
    let (img_off_v2, _) = make_synthetic_render_image(8, 8, 30);
    let (img_on, _) = make_synthetic_render_image(8, 8, 20);

    cache.insert(key_off, Arc::clone(&img_off));
    cache.insert(key_on, Arc::clone(&img_on));
    cache.insert(key_off, Arc::clone(&img_off_v2));
    assert_eq!(cache.len(), 2);
    let drops = cache.take_pending_gpu_drops();
    assert_eq!(drops.len(), 1);
    assert!(Arc::ptr_eq(&drops[0], &img_off));

    cache.prune_stale(&[111], true);
    assert_eq!(cache.len(), 1);
    assert!(!cache.contains(&key_off));
    assert!(cache.contains(&key_on));
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);

    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);

    let mut zero = super::super::ThumbnailCache::with_capacity(0);
    let (img_z, _) = make_synthetic_render_image(8, 8, 40);
    zero.insert(key_off, Arc::clone(&img_z));
    assert!(zero.is_empty());
    assert_eq!(zero.take_pending_gpu_drops().len(), 1);

    assert_eq!(
        super::super::visible_thumbnail_range(20, f32::NAN, 400.0, 100.0, 2),
        0..6
    );
    assert_eq!(
        super::super::visible_thumbnail_range(20, 0.0, f32::INFINITY, 100.0, 2),
        0..0
    );
}

#[test]
fn thumbnail_cache_double_buffers_stale_pages_and_prunes_deleted_pages() {
    let mut cache = super::super::ThumbnailCache::with_capacity(8);
    let k0_v1 = super::super::ThumbnailKey::new(0, 100, false);
    let k0_v2 = super::super::ThumbnailKey::new(0, 200, false);
    let k1_v1 = super::super::ThumbnailKey::new(1, 300, false);
    let k2_v1 = super::super::ThumbnailKey::new(2, 400, false);
    let (img0_v1, _) = make_synthetic_render_image(8, 8, 1);
    let (img0_v2, _) = make_synthetic_render_image(8, 8, 2);
    let (img1, _) = make_synthetic_render_image(8, 8, 3);
    let (img2, _) = make_synthetic_render_image(8, 8, 4);

    cache.insert(k0_v1, Arc::clone(&img0_v1));
    cache.insert(k1_v1, Arc::clone(&img1));
    cache.insert(k2_v1, Arc::clone(&img2));

    // While page 0's new revision is pending, peek_or_stale serves v1 instead of None.
    assert!(cache.has_cached_page(0));
    assert!(Arc::ptr_eq(
        &cache.peek_or_stale(&k0_v2).expect("stale fallback"),
        &img0_v1
    ));

    // When page 0 v2 lands, v1 is atomically swapped out and queued for GPU drop.
    cache.insert(k0_v2, Arc::clone(&img0_v2));
    assert!(Arc::ptr_eq(
        &cache.peek_or_stale(&k0_v2).expect("exact v2"),
        &img0_v2
    ));
    let drops = cache.take_pending_gpu_drops();
    assert_eq!(drops.len(), 1);
    assert!(Arc::ptr_eq(&drops[0], &img0_v1));

    // Deleting page 2 prunes page 2 while preserving pages 0 and 1.
    cache.prune_deleted_pages(2);
    assert!(cache.has_cached_page(0));
    assert!(cache.has_cached_page(1));
    assert!(!cache.has_cached_page(2));
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);
}

#[test]
fn hide_whitespace_clip_band_clips_tile_planning_and_separates_cache_keys() {
    let hashes = [42_u64];
    let full_page = PlannerPageBounds {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        content_x_px: 100.0,
        content_y_px: 16.0,
        content_width_px: 612.0,
        content_height_px: 792.0,
        visible_y_min_pt: 0.0,
        visible_y_max_pt: 792.0,
    };
    let clipped_page = PlannerPageBounds {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        content_x_px: 100.0,
        content_y_px: 0.0,
        content_width_px: 612.0,
        content_height_px: 648.0,
        visible_y_min_pt: 72.0,
        visible_y_max_pt: 720.0,
    };

    let full_tiles = plan_visible_tiles(&[full_page], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0);
    let clipped_tiles =
        plan_visible_tiles(&[clipped_page], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0);

    assert!(!full_tiles.is_empty());
    assert!(!clipped_tiles.is_empty());
    // Row 0 of clipped page starts at raster pixel y = 72 and sits at sheet top (y = 0.0).
    let row0 = clipped_tiles
        .iter()
        .find(|t| t.key.col == 0 && t.key.row == 0)
        .expect("row 0 col 0 clipped tile");
    assert_eq!(row0.request.origin_px.1, 72);
    assert_eq!(row0.request.height_px, 440);
    assert!((row0.screen_y_px - 0.0).abs() < 1e-6);

    let row1 = clipped_tiles
        .iter()
        .find(|t| t.key.col == 0 && t.key.row == 1)
        .expect("row 1 col 0 clipped tile");
    assert_eq!(row1.request.origin_px.1, 512);
    assert_eq!(row1.request.height_px, 208);

    // Cache key must differ between full and clipped modes at identical revision/scale/col/row.
    let full_row0 = full_tiles
        .iter()
        .find(|t| t.key.col == 0 && t.key.row == 0)
        .expect("row 0 col 0 full tile");
    assert_ne!(full_row0.key, row0.key);

    // Edge cases: bottom-only clip, non-finite bounds fallback, and degenerate empty band.
    let bottom_clipped = PlannerPageBounds {
        visible_y_min_pt: 0.0,
        visible_y_max_pt: 700.0,
        content_height_px: 700.0,
        ..full_page
    };
    let bottom_tiles = plan_visible_tiles(
        &[bottom_clipped],
        &hashes,
        (0.0, 0.0, 900.0, 900.0),
        1.0,
        1.0,
    );
    assert_ne!(bottom_tiles[0].key, full_row0.key);

    let degenerate = PlannerPageBounds {
        visible_y_min_pt: 400.0,
        visible_y_max_pt: 400.0,
        content_height_px: 0.0,
        ..full_page
    };
    assert!(
        plan_visible_tiles(&[degenerate], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0).is_empty()
    );

    let non_finite = PlannerPageBounds {
        visible_y_min_pt: f64::NAN,
        visible_y_max_pt: f64::INFINITY,
        ..full_page
    };
    let non_finite_tiles =
        plan_visible_tiles(&[non_finite], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0);
    assert_eq!(non_finite_tiles[0].key, full_row0.key);
}

#[test]
fn resolve_vertical_clip_px_handles_non_positive_nan_and_inverted_bounds() {
    let base = PlannerPageBounds {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        content_x_px: 0.0,
        content_y_px: 0.0,
        content_width_px: 612.0,
        content_height_px: 792.0,
        visible_y_min_pt: 72.0,
        visible_y_max_pt: 720.0,
    };

    for bad_height in [0.0, -10.0, f64::NAN, f64::INFINITY] {
        let p = PlannerPageBounds {
            height_pt: bad_height,
            ..base
        };
        assert!(super::super::resolve_vertical_clip_px(&p, 1.0, 1).is_none());
        assert!(plan_visible_tiles(&[p], &[1_u64], (0.0, 0.0, 900.0, 900.0), 1.0, 1.0).is_empty());
    }

    let inverted = PlannerPageBounds {
        visible_y_min_pt: 600.0,
        visible_y_max_pt: 100.0,
        ..base
    };
    assert!(super::super::resolve_vertical_clip_px(&inverted, 1.0, 792).is_none());
}

#[test]
fn page_paint_cache_invalidates_on_visual_aid_toggles_and_spacing_changes() {
    use rocx_paint_ir::VisualAidPaintConfig;

    let base = PaintOptions::default();
    let base_hash = super::super::hash_paint_options(&base);

    let with_grid = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_gridlines: true,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(super::super::hash_paint_options(&with_grid), base_hash);

    let with_spacing = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_gridlines: true,
            grid_spacing_pt: 24.0,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(
        super::super::hash_paint_options(&with_spacing),
        super::super::hash_paint_options(&with_grid)
    );

    let with_baseline = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_baseline_grid: true,
            baseline_step_pt: 16.0,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(super::super::hash_paint_options(&with_baseline), base_hash);

    let with_boundaries = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_text_boundaries: true,
            show_table_boundaries: true,
            show_break_labels: true,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(
        super::super::hash_paint_options(&with_boundaries),
        base_hash
    );

    let with_spotlight = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_style_spotlight: true,
            ..VisualAidPaintConfig::default()
        },
        ..base
    };
    assert_ne!(super::super::hash_paint_options(&with_spotlight), base_hash);
    assert_ne!(
        super::super::pack_visual_aids_flags(&with_spotlight.visual_aids),
        super::super::pack_visual_aids_flags(&VisualAidPaintConfig::default())
    );
}

#[test]
fn hash_paint_options_differentiates_redaction_preview_and_marks() {
    let base = PaintOptions::default();
    let base_hash = super::super::hash_paint_options(&base);

    let with_preview = PaintOptions {
        redaction_preview_mode: true,
        ..base.clone()
    };
    assert_ne!(super::super::hash_paint_options(&with_preview), base_hash);

    let with_rect = PaintOptions {
        redaction_preview_mode: true,
        redaction_rects: vec![(
            0,
            kurbo::Rect::new(10.0, 10.0, 80.0, 24.0),
            rocx_contracts::RedactionStyle::Black,
        )],
        ..base
    };
    assert_ne!(super::super::hash_paint_options(&with_rect), base_hash);
    assert_ne!(
        super::super::hash_paint_options(&with_rect),
        super::super::hash_paint_options(&with_preview)
    );
}

#[test]
fn lazy_page_paint_cache_paints_only_requested_pages() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page 1" }),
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
            json!({ "text": "Page 2" }),
        ))
        .unwrap();
    let rev = session.store().revision();
    let layout = session.ensure_layout().expect("layout").clone();
    assert!(layout.pages.len() >= 2, "expected multi-page document");

    let mut cache = super::super::PagePaintCache::default();
    let opts = PaintOptions::default();
    assert!(cache.sync_revision(rev, &layout, &opts));
    assert!(!cache.sync_revision(rev, &layout, &opts));
    assert_eq!(cache.page_count(), layout.pages.len());
    assert!(cache.page(0).is_none());
    assert!(cache.page(1).is_none());

    cache
        .ensure_pages_painted(&[0], &layout, session.package(), session.fonts(), &opts)
        .expect("paint page 0");
    assert!(cache.page(0).is_some());
    assert!(cache.page(1).is_none());
    assert_ne!(cache.page_hashes()[0], 0);
    assert_eq!(cache.page_hashes()[1], 0);
}

#[test]
fn tile_cache_double_buffers_stale_tiles_and_defers_gpu_drop_until_replaced() {
    use super::super::{ScheduledTile, rgba_tile_to_render_image};
    use rocx_render::{RgbaTile, TileRequest};

    let mut cache = TileCache::with_budget(1024 * 1024);
    let old_img = rgba_tile_to_render_image(&RgbaTile {
        width_px: 2,
        height_px: 2,
        pixels: vec![10_u8; 16],
    })
    .expect("old img");
    let new_img = rgba_tile_to_render_image(&RgbaTile {
        width_px: 2,
        height_px: 2,
        pixels: vec![20_u8; 16],
    })
    .expect("new img");

    let key_v1 = TileKey {
        page_index: 0,
        content_hash: 1001,
        scale_key_milli: 1000,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    let key_v2 = TileKey {
        content_hash: 2002,
        ..key_v1
    };

    cache.insert_image(key_v1, 16, Arc::clone(&old_img));
    assert!(cache.take_pending_gpu_drops().is_empty());

    // Miss on v2 returns v1 image as non-exact stale double-buffer fallback.
    let (fallback, exact) = cache.get_or_stale(&key_v2);
    assert!(!exact);
    assert!(fallback.is_some());
    assert!(cache.take_pending_gpu_drops().is_empty());

    // Record slot expectation for v2 and accept rasterization.
    let scheduled = vec![ScheduledTile {
        key: key_v2,
        request: TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 2,
            height_px: 2,
        },
        screen_x_px: 0.0,
        screen_y_px: 0.0,
        screen_width_px: 2.0,
        screen_height_px: 2.0,
    }];
    cache.record_expected_slots(&scheduled);
    assert!(cache.accept_rasterized_tile_for_slot(key_v2, 16, Arc::clone(&new_img), 1000));

    // Exact hit now returns new image, and old image was queued for GPU drop only upon replacement.
    let (hit, hit_exact) = cache.get_or_stale(&key_v2);
    assert!(hit_exact);
    assert!(hit.is_some());
    assert_eq!(cache.take_pending_gpu_drops().len(), 1);
}
