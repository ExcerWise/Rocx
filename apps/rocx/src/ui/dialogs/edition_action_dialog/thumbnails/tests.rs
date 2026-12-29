use super::*;

fn synthetic_image() -> Arc<RenderImage> {
    crate::tile_cache::rgba_tile_into_render_image(rocx_render::RgbaTile {
        width_px: 1,
        height_px: 1,
        pixels: vec![255, 255, 255, 255],
    })
    .expect("synthetic RGBA tile")
}

#[test]
fn first_click_selects_one_and_repeated_clicks_preserve_user_order() {
    assert_eq!(range_after_click(vec![], 3), "3");
    assert_eq!(range_after_click(vec![3, 1], 2), "3, 1-2");
    assert_eq!(range_after_click(vec![1, 2, 3, 4], 2), "1, 3-4");
    assert_eq!(range_after_click(vec![9], 9), "");
}

#[test]
fn source_and_mode_changes_discard_pixels_and_cancel_pending_jobs() {
    let mut dialog = EditionActionDialogState::default();
    let request = Arc::new(());
    let token = Arc::downgrade(&request);
    let mut state = State {
        source: "path",
        total: 10,
        request: Some((0, request)),
        ..Default::default()
    };
    state.insert_batch(0, vec![Some(synthetic_image())], 0..5);
    dialog.thumbnails = state;
    dialog.set_value("thumbnail_revision", "v1".into());
    dialog.set_value("range", "2".into());
    assert_eq!(token.strong_count(), 1);
    dialog.set_value("path", "new".into());
    assert_eq!(token.strong_count(), 0);
    assert!(dialog.thumbnails.has_retired());
    assert!(dialog.thumbnails.tiles.is_empty());
    assert!(!dialog.values.contains_key("thumbnail_revision"));
    assert!(dialog.thumbnails.invalidated_by("operation"));
}

#[test]
fn next_missing_offset_prioritizes_visible_then_lookahead_and_clamps() {
    let mut state = State {
        total: 12,
        ..Default::default()
    };
    state.insert_batch(0, vec![None; 5], 0..5);
    // Visible row 0 is loaded, lookahead row 1 starts at 5.
    assert_eq!(state.next_missing_offset(0..1, 1), Some(5));
    state.insert_batch(5, vec![None; 5], 5..10);
    assert_eq!(state.next_missing_offset(0..1, 1), None);
    // Visible rows 1..3 include lookahead clamped at total (12).
    assert_eq!(state.next_missing_offset(1..3, 1), Some(10));
    state.insert_batch(10, vec![None; 2], 10..12);
    assert_eq!(state.next_missing_offset(1..3, 1), None);
}

#[test]
fn should_schedule_offset_keeps_overlapping_and_replaces_offscreen_jobs() {
    assert!(State::should_schedule_offset(None, 6, 0..10));
    assert!(!State::should_schedule_offset(Some(6), 6, 0..10));
    assert!(!State::should_schedule_offset(Some(0), 6, 5..15));
    assert!(State::should_schedule_offset(Some(0), 6, 6..16));
    assert!(State::should_schedule_offset(Some(30), 6, 0..10));
}

#[test]
fn insert_batch_bounds_cache_and_preserves_visible_pages() {
    let mut state = State {
        total: 80,
        ..Default::default()
    };
    let keep = 0..5;
    for batch_start in (0..66).step_by(6) {
        let tiles = (0..6).map(|_| Some(synthetic_image())).collect();
        state.insert_batch(batch_start, tiles, keep.clone());
    }
    assert_eq!(state.tiles.len(), MAX_CACHED_TILES);
    assert!(state.has_retired());
    for page in keep {
        assert!(state.tiles.contains_key(&page), "kept page {page} evicted");
    }
    assert!(!state.tiles.contains_key(&5));
}

#[test]
fn grid_viewport_height_peeks_second_row_only_when_multiple_rows_exist() {
    assert_eq!(
        State::grid_viewport_height_px(1),
        THUMB_SINGLE_ROW_VIEWPORT_HEIGHT_PX
    );
    assert_eq!(
        State::grid_viewport_height_px(5),
        THUMB_SINGLE_ROW_VIEWPORT_HEIGHT_PX
    );
    assert_eq!(
        State::grid_viewport_height_px(6),
        THUMB_MULTI_ROW_VIEWPORT_HEIGHT_PX
    );
    const { assert!(THUMB_MULTI_ROW_VIEWPORT_HEIGHT_PX > THUMB_ROW_HEIGHT_PX + 80.0) };
    const { assert!(THUMB_MULTI_ROW_VIEWPORT_HEIGHT_PX < THUMB_ROW_HEIGHT_PX * 2.0) };
}
