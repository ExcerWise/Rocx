use super::*;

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
    let res = super::super::apply_canvas_comment_shortcut(
        &mut state,
        &mut focus_composer,
        &mut focus_thread,
    );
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
    let _ = super::super::apply_comment_slot_activation(
        &mut state,
        "styles.manage",
        &styles_res,
        &mut focus_composer,
        &mut focus_thread,
    );
    state.set_active_panel(ActivePanel::Styles);
    let _ = super::super::apply_comment_slot_activation(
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
