use std::sync::Arc;

use gpui_kit::RenderImage;
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use serde_json::json;

use super::{
    PagePaintCache, PlannerPageBounds, TileCache, TileConversionError, TileKey, plan_visible_tiles,
    rgba_to_bgra, rgba_to_bgra_in_place,
};

fn make_synthetic_render_image(width: u32, height: u32, fill: u8) -> (Arc<RenderImage>, usize) {
    let len = (width as usize) * (height as usize) * 4;
    let bytes = vec![fill; len];
    let buffer = image::RgbaImage::from_raw(width, height, bytes).expect("valid raw buffer");
    let frame = image::Frame::new(buffer);
    (Arc::new(RenderImage::new(vec![frame])), len)
}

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
        super::rgba_tile_into_render_image(tile).expect("owned in-place tile conversion");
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

    let key_off = super::PaintCacheKey::from_inputs(rev, &layout, &opts_off);
    let key_on = super::PaintCacheKey::from_inputs(rev, &layout, &opts_on);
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

    let key_light = super::PaintCacheKey::from_inputs(rev, &layout, &opts_light);
    let key_dark = super::PaintCacheKey::from_inputs(rev, &layout, &opts_dark);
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
        super::PaintCacheKey::from_inputs(rev, &layout, &opts_light),
        super::PaintCacheKey::from_inputs(rev, &layout, &opts_spotlight)
    );
    paint_cache
        .ensure_painted(rev, &layout, session.package(), &fonts, &opts_spotlight)
        .expect("paint spotlight");
    assert_ne!(hashes_light, paint_cache.page_hashes());
}

#[test]
fn visible_thumbnail_range_covers_pages_past_32_and_clamps_to_total() {
    let total_pages = 200;
    let item_h = 184.0_f32;
    let viewport_h = 736.0_f32; // 4 visible items
    let overscan = 4_usize;
    let scroll_y_page_150 = 150.0_f32 * item_h;

    let range = super::visible_thumbnail_range(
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
    let tail_range = super::visible_thumbnail_range(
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
        super::visible_thumbnail_range(0, 100.0, viewport_h, item_h, overscan),
        0..0
    );
    assert_eq!(
        super::visible_thumbnail_range(total_pages, 0.0, 0.0, item_h, overscan),
        0..0
    );
    assert_eq!(
        super::visible_thumbnail_range(total_pages, 0.0, viewport_h, 0.0, overscan),
        0..0
    );
    assert_eq!(
        super::visible_thumbnail_range(total_pages, -50.0, viewport_h, item_h, overscan),
        0..8
    );
}

#[test]
fn visible_thumbnail_grid_range_aligns_rows_handles_partial_rows_and_clamps_scroll() {
    let row_stride = 192.0_f32;
    let viewport_h = 384.0_f32; // 2 visible rows

    // 10 pages across 3 columns -> 4 rows (row 3 has 1 page: index 9).
    let range_top = super::visible_thumbnail_grid_range(10, 0.0, viewport_h, row_stride, 0, 3);
    assert_eq!(range_top, 0..6);
    assert_eq!(range_top.start % 3, 0);

    // With overscan=1 scrolled to row 1, covers rows 0..=3 clamped to total_pages=10.
    let range_mid =
        super::visible_thumbnail_grid_range(10, row_stride, viewport_h, row_stride, 1, 3);
    assert_eq!(range_mid, 0..10);

    // Scroll past bottom after widening from 1 col to 4 cols clamps to tail rows instead of empty.
    let range_widened_bottom =
        super::visible_thumbnail_grid_range(200, 150.0_f32 * row_stride, 576.0, row_stride, 1, 4);
    // 200 pages / 4 cols = 50 rows; 3 visible rows at bottom + 1 overscan row = rows 46..50 -> 184..200.
    assert_eq!(range_widened_bottom, 184..200);
    assert_eq!(range_widened_bottom.start % 4, 0);

    // Partial last row with 2 columns (7 pages -> 4 rows, last row has page 6).
    let range_two_col =
        super::visible_thumbnail_grid_range(7, 2.0 * row_stride, viewport_h, row_stride, 0, 2);
    assert_eq!(range_two_col, 4..7);

    // columns == 0 falls back safely to 1 column; invalid viewport/stride/zero pages yield 0..0.
    assert_eq!(
        super::visible_thumbnail_grid_range(10, 0.0, viewport_h, row_stride, 1, 0),
        0..3
    );
    assert_eq!(
        super::visible_thumbnail_grid_range(0, 0.0, viewport_h, row_stride, 1, 3),
        0..0
    );
    assert_eq!(
        super::visible_thumbnail_grid_range(10, 0.0, f32::NAN, row_stride, 1, 3),
        0..0
    );
    assert_eq!(
        super::visible_thumbnail_grid_range(10, f32::INFINITY, viewport_h, row_stride, 0, 2),
        0..4
    );
    assert_eq!(
        super::visible_thumbnail_grid_range(10, 0.0, viewport_h, -1.0, 1, 3),
        0..0
    );
}

#[test]
fn thumbnail_cache_evicts_lru_beyond_64_entries() {
    assert_eq!(super::MAX_CACHED_THUMBNAILS, 64);
    let mut cache = super::ThumbnailCache::default();

    // Insert 64 entries (pages 0..64), then touch page 0 so it becomes MRU.
    for page_index in 0..64 {
        let (img, _) = make_synthetic_render_image(16, 16, page_index as u8);
        let key = super::ThumbnailKey::new(page_index, 100 + page_index as u64, false);
        cache.insert(key, img);
    }
    assert_eq!(cache.len(), 64);

    let touched_key = super::ThumbnailKey::new(0, 100, false);
    assert!(cache.get_and_touch(&touched_key).is_some());

    // Insert 16 more entries (pages 64..80); total inserted = 80.
    for page_index in 64..80 {
        let (img, _) = make_synthetic_render_image(16, 16, page_index as u8);
        let key = super::ThumbnailKey::new(page_index, 100 + page_index as u64, false);
        cache.insert(key, img);
    }

    assert!(cache.len() <= super::MAX_CACHED_THUMBNAILS);
    assert_eq!(cache.len(), 64);
    // Page 0 was touched recently so it remains resident; pages 1..=16 were evicted.
    assert!(cache.contains(&touched_key));
    for evicted_idx in 1..=16 {
        let evicted_key = super::ThumbnailKey::new(evicted_idx, 100 + evicted_idx as u64, false);
        assert!(
            !cache.contains(&evicted_key),
            "LRU page {evicted_idx} should have been evicted"
        );
    }
    for recent_idx in 64..80 {
        let recent_key = super::ThumbnailKey::new(recent_idx, 100 + recent_idx as u64, false);
        assert!(
            cache.contains(&recent_key),
            "MRU page {recent_idx} must remain resident"
        );
    }
    assert_eq!(cache.take_pending_gpu_drops().len(), 16);
}

#[test]
fn thumbnail_cache_tracks_in_flight_and_formatting_marks_acceptance() {
    let mut cache = super::ThumbnailCache::with_capacity(4);
    assert!(cache.is_empty());
    assert_eq!(cache.max_entries(), 4);

    let key_off = super::ThumbnailKey::new(0, 111, false);
    let key_on = super::ThumbnailKey::new(0, 111, true);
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
    let mut cache = super::ThumbnailCache::with_capacity(4);
    let key_off = super::ThumbnailKey::new(0, 111, false);
    let key_on = super::ThumbnailKey::new(0, 111, true);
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

    let mut zero = super::ThumbnailCache::with_capacity(0);
    let (img_z, _) = make_synthetic_render_image(8, 8, 40);
    zero.insert(key_off, Arc::clone(&img_z));
    assert!(zero.is_empty());
    assert_eq!(zero.take_pending_gpu_drops().len(), 1);

    assert_eq!(
        super::visible_thumbnail_range(20, f32::NAN, 400.0, 100.0, 2),
        0..6
    );
    assert_eq!(
        super::visible_thumbnail_range(20, 0.0, f32::INFINITY, 100.0, 2),
        0..0
    );
}

#[test]
fn thumbnail_cache_double_buffers_stale_pages_and_prunes_deleted_pages() {
    let mut cache = super::ThumbnailCache::with_capacity(8);
    let k0_v1 = super::ThumbnailKey::new(0, 100, false);
    let k0_v2 = super::ThumbnailKey::new(0, 200, false);
    let k1_v1 = super::ThumbnailKey::new(1, 300, false);
    let k2_v1 = super::ThumbnailKey::new(2, 400, false);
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
        assert!(super::resolve_vertical_clip_px(&p, 1.0, 1).is_none());
        assert!(plan_visible_tiles(&[p], &[1_u64], (0.0, 0.0, 900.0, 900.0), 1.0, 1.0).is_empty());
    }

    let inverted = PlannerPageBounds {
        visible_y_min_pt: 600.0,
        visible_y_max_pt: 100.0,
        ..base
    };
    assert!(super::resolve_vertical_clip_px(&inverted, 1.0, 792).is_none());
}

#[test]
fn page_paint_cache_invalidates_on_visual_aid_toggles_and_spacing_changes() {
    use rocx_paint_ir::VisualAidPaintConfig;

    let base = PaintOptions::default();
    let base_hash = super::hash_paint_options(&base);

    let with_grid = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_gridlines: true,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(super::hash_paint_options(&with_grid), base_hash);

    let with_spacing = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_gridlines: true,
            grid_spacing_pt: 24.0,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(
        super::hash_paint_options(&with_spacing),
        super::hash_paint_options(&with_grid)
    );

    let with_baseline = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_baseline_grid: true,
            baseline_step_pt: 16.0,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(super::hash_paint_options(&with_baseline), base_hash);

    let with_boundaries = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_text_boundaries: true,
            show_table_boundaries: true,
            show_break_labels: true,
            ..VisualAidPaintConfig::default()
        },
        ..base.clone()
    };
    assert_ne!(super::hash_paint_options(&with_boundaries), base_hash);

    let with_spotlight = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_style_spotlight: true,
            ..VisualAidPaintConfig::default()
        },
        ..base
    };
    assert_ne!(super::hash_paint_options(&with_spotlight), base_hash);
    assert_ne!(
        super::pack_visual_aids_flags(&with_spotlight.visual_aids),
        super::pack_visual_aids_flags(&VisualAidPaintConfig::default())
    );
}

#[test]
fn hash_paint_options_differentiates_redaction_preview_and_marks() {
    let base = PaintOptions::default();
    let base_hash = super::hash_paint_options(&base);

    let with_preview = PaintOptions {
        redaction_preview_mode: true,
        ..base.clone()
    };
    assert_ne!(super::hash_paint_options(&with_preview), base_hash);

    let with_rect = PaintOptions {
        redaction_preview_mode: true,
        redaction_rects: vec![(
            0,
            kurbo::Rect::new(10.0, 10.0, 80.0, 24.0),
            rocx_contracts::RedactionStyle::Black,
        )],
        ..base
    };
    assert_ne!(super::hash_paint_options(&with_rect), base_hash);
    assert_ne!(
        super::hash_paint_options(&with_rect),
        super::hash_paint_options(&with_preview)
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

    let mut cache = super::PagePaintCache::default();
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
    use super::{ScheduledTile, rgba_tile_to_render_image};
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
