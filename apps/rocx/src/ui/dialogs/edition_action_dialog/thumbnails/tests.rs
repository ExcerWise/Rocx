use super::*;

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
    dialog.thumbnails = State {
        source: "path",
        request: Some(request),
        ..Default::default()
    };
    dialog.set_value("thumbnail_revision", "v1".into());
    dialog.set_value("range", "2".into());
    assert_eq!(token.strong_count(), 1);
    dialog.set_value("path", "new".into());
    assert_eq!(token.strong_count(), 0);
    assert!(!dialog.values.contains_key("thumbnail_revision"));
    assert!(dialog.thumbnails.invalidated_by("operation"));
}
