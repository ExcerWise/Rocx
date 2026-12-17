use super::*;

#[test]
fn dialog_command_batch_invalidates_caches_on_partial_error_when_dirty() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::CommandId;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cmds = vec![
        CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Partial" }),
        ),
        CommandRequest::new(
            CommandId::new("section.margins").unwrap(),
            serde_json::json!({ "leftTwips": 999_999 }),
        ),
    ];
    let mut invalidated = 0usize;
    let res = super::super::execute_dialog_command_batch(
        &cmds,
        |req| {
            session
                .execute_command(req.clone())
                .map(|out| out.changed)
                .map_err(|e| e.to_string())
        },
        || invalidated += 1,
    );
    assert!(res.is_err(), "second command must fail");
    assert_eq!(
        invalidated, 1,
        "cache invalidation must still run when earlier command mutated session"
    );

    // If first command fails immediately with no mutation, invalidation must not run.
    let mut invalidated_clean = 0usize;
    let err_first = super::super::execute_dialog_command_batch(
        &cmds[1..],
        |req| {
            session
                .execute_command(req.clone())
                .map(|out| out.changed)
                .map_err(|e| e.to_string())
        },
        || invalidated_clean += 1,
    );
    assert!(err_first.is_err());
    assert_eq!(invalidated_clean, 0);

    // Modal body max height clamps cleanly on short and tall viewports.
    assert_eq!(super::super::modal_body_max_height_px(900.0), 680.0);
    assert_eq!(super::super::modal_body_max_height_px(300.0), 160.0);
}

#[test]
fn confirm_dialog_state_transition_clears_mounted_dialog_and_errors_without_dangling() {
    let root = std::env::temp_dir().join(format!("rocx-dlg-confirm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = DialogHost::default();

    // 1. Settings: failed validation leaves dialog open with error; valid confirm closes cleanly & clears error.
    state.chrome.active_dialog = ActiveDialog::Settings;
    host.mounted_dialog = ActiveDialog::Settings;
    host.settings = super::super::shell_dialogs::SettingsDialogState::from_state(&state);
    host.settings.ui_scale_pct_text = "999%".to_owned();
    assert!(!super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::Settings
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::Settings);
    assert_eq!(host.mounted_dialog, ActiveDialog::Settings);
    assert!(host.settings.validation_error.is_some());

    host.settings.ui_scale_pct_text = "125%".to_owned();
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::Settings
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.settings.validation_error.is_none());
    assert!((state.session.ui_scale().factor() - 1.25).abs() < 0.01);

    // 2. InsertSymbol: confirm records recent symbol, clears mounted_dialog & errors.
    state.chrome.active_dialog = ActiveDialog::InsertSymbol;
    host.mounted_dialog = ActiveDialog::InsertSymbol;
    host.insert_symbol =
        super::super::shell_dialogs::InsertSymbolDialogState::from_settings(&state.settings);
    host.insert_symbol.selected_glyph = "Ω".to_owned();
    host.insert_symbol.validation_error = Some("stale".to_owned());
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertSymbol
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.insert_symbol.validation_error.is_none());
    assert_eq!(
        state.settings.recent_symbols.first().map(String::as_str),
        Some("Ω")
    );

    // 3. GoTo: bad input keeps open with error; valid page closes cleanly and clears error.
    state.chrome.active_dialog = ActiveDialog::GoTo;
    host.mounted_dialog = ActiveDialog::GoTo;
    host.go_to = super::super::shell_dialogs::GoToDialogState::from_session(&state.session);
    host.go_to.input_text = "invalid".to_owned();
    assert!(!super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::GoTo
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::GoTo);
    assert!(host.go_to.validation_error.is_some());

    host.go_to.input_text = "1".to_owned();
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::GoTo
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.go_to.validation_error.is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn find_replace_dialog_host_sync_stepper_and_blur_work_for_all_inputs() {
    let mut host = DialogHost::default();
    super::super::apply_find_text_edit(&mut host.find_replace, "find.query", "alpha".to_owned());
    super::super::apply_find_text_edit(&mut host.find_replace, "find.replace", "beta".to_owned());
    super::super::apply_find_text_edit(
        &mut host.find_replace,
        "find.comment_author",
        "Alice".to_owned(),
    );
    super::super::apply_find_text_edit(&mut host.find_replace, "find.fmt_font", "Arial".to_owned());
    super::super::apply_find_text_edit(&mut host.find_replace, "find.fmt_size", "14".to_owned());
    super::super::apply_find_text_edit(
        &mut host.find_replace,
        "find.fmt_color",
        "#ff0000".to_owned(),
    );
    super::super::apply_find_text_edit(&mut host.find_replace, "find.rep_font", "Inter".to_owned());
    super::super::apply_find_text_edit(&mut host.find_replace, "find.rep_size", String::new());
    super::super::apply_find_text_edit(&mut host.find_replace, "find.rep_color", "auto".to_owned());

    assert_eq!(host.find_replace.find_text, "alpha");
    assert_eq!(host.find_replace.replace_text, "beta");
    assert_eq!(host.find_replace.comment_author, "Alice");
    assert_eq!(
        host.find_replace.find_format.font_family.as_deref(),
        Some("Arial")
    );
    assert_eq!(host.find_replace.find_format.font_size_pt, Some(14.0));
    assert_eq!(
        host.find_replace.find_format.color_hex.as_deref(),
        Some("FF0000")
    );
    assert_eq!(
        host.find_replace.replace_format.color_hex.as_deref(),
        Some("auto")
    );

    let (norm, paired) =
        super::super::normalize_host_field_on_blur(&mut host, "find.fmt_size").expect("norm size");
    assert_eq!(norm, "14 pt");
    assert!(paired.is_none());
    assert!(super::super::normalize_host_field_on_blur(&mut host, "find.rep_size").is_none());

    let (stepped, _) = super::super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "find.fmt_size",
        None,
        super::super::steppers_previews::StepperValueKind::FontSizePt,
        1,
        crate::measurement::MeasurementSystem::Metric,
    )
    .expect("step fmt_size");
    assert_eq!(stepped, "15 pt");
    assert_eq!(host.find_replace.find_format.font_size_pt, Some(15.0));

    let (rep_stepped, _) = super::super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "find.rep_size",
        Some(""),
        super::super::steppers_previews::StepperValueKind::FontSizePt,
        1,
        crate::measurement::MeasurementSystem::Metric,
    )
    .expect("step rep_size from empty");
    assert_eq!(rep_stepped, "12 pt");
    assert_eq!(host.find_replace.replace_format.font_size_pt, Some(12.0));
}

#[test]
fn prepare_find_replace_state_on_open_clears_stale_matches_and_status_while_retaining_criteria() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::{CommandId, FindMatchMode, FindScope};
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "alpha beta" }),
        ))
        .expect("insert text");

    let cat = catalog(Locale::En);
    let mut host = DialogHost::default();
    host.find_replace.find_text = "alpha".to_owned();
    host.find_replace.replace_text = "omega".to_owned();
    host.find_replace.set_match_mode(FindMatchMode::Regex);
    host.find_replace.set_scope(FindScope::DocumentAndComments);
    host.find_replace.comment_author = "Alice".to_owned();
    host.find_replace.find_format.bold = Some(true);
    host.find_replace.replace_format.italic = Some(true);
    host.find_replace.show_format_options = true;

    // Populate stale search hits, status, truncation, and error.
    host.find_replace.find_format.bold = None;
    assert_eq!(
        host.find_replace
            .execute_find(&mut session, cat)
            .expect("find"),
        1
    );
    host.find_replace.find_format.bold = Some(true);
    host.find_replace.truncated = true;
    host.find_replace.error_message = Some("old error".to_owned());
    assert!(!host.find_replace.matches.is_empty());
    assert_eq!(host.find_replace.current_index, Some(0));
    assert!(host.find_replace.status_message.is_some());

    // Reopening Find & Replace clears stale matches/index/truncated/status/error while retaining criteria.
    super::super::prepare_find_replace_state_on_open(&mut host, true, &session);
    assert!(host.find_replace.replace_mode);
    assert!(host.find_replace.matches.is_empty());
    assert_eq!(host.find_replace.current_index, None);
    assert!(!host.find_replace.truncated);
    assert_eq!(host.find_replace.status_message, None);
    assert_eq!(host.find_replace.error_message, None);

    assert_eq!(host.find_replace.find_text, "alpha");
    assert_eq!(host.find_replace.replace_text, "omega");
    assert_eq!(host.find_replace.match_mode, FindMatchMode::Regex);
    assert_eq!(host.find_replace.scope, FindScope::DocumentAndComments);
    assert_eq!(host.find_replace.comment_author, "Alice");
    assert_eq!(host.find_replace.find_format.bold, Some(true));
    assert_eq!(host.find_replace.replace_format.italic, Some(true));
    assert!(host.find_replace.show_format_options);
}

#[test]
fn prepare_find_replace_state_on_open_preserves_state_when_returning_from_color_picker() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::CommandId;
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "alpha beta" }),
        ))
        .expect("insert text");

    let cat = catalog(Locale::En);
    let mut host = DialogHost::default();
    host.find_replace.find_text = "alpha".to_owned();
    host.find_replace.show_format_options = true;
    assert_eq!(
        host.find_replace
            .execute_find(&mut session, cat)
            .expect("find"),
        1
    );
    let expected_status = host.find_replace.status_message.clone();
    assert!(!host.find_replace.matches.is_empty());
    assert_eq!(host.find_replace.current_index, Some(0));

    host.pending_preserve_dialog = Some(ActiveDialog::FindReplace { replace: true });
    super::super::prepare_find_replace_state_on_open(&mut host, true, &session);

    assert!(host.pending_preserve_dialog.is_none());
    assert!(host.find_replace.replace_mode);
    assert!(host.find_replace.show_format_options);
    assert_eq!(host.find_replace.matches.len(), 1);
    assert_eq!(host.find_replace.current_index, Some(0));
    assert_eq!(host.find_replace.status_message, expected_status);
}

#[test]
fn line_numbers_stepper_blur_and_live_preview_keys_align() {
    use super::super::steppers_previews::{StepperValueKind, apply_step_to_dialog_host};
    use crate::measurement::MeasurementSystem;

    let mut host = DialogHost::default();
    host.line_numbers.enabled = true;

    for key in ["ln.start", "ln.count_by", "ln.distance"] {
        assert!(
            super::super::key_triggers_live_preview(key),
            "expected `{key}` to trigger live preview"
        );
    }

    let (start_next, _) = apply_step_to_dialog_host(
        &mut host,
        "ln.start",
        None,
        StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 32_767,
        },
        2,
        MeasurementSystem::Metric,
    )
    .expect("step ln.start");
    assert_eq!(start_next, "3");
    assert_eq!(host.line_numbers.start_at_text, "3");

    let (count_next, _) = apply_step_to_dialog_host(
        &mut host,
        "ln.count_by",
        None,
        StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 100,
        },
        4,
        MeasurementSystem::Metric,
    )
    .expect("step ln.count_by");
    assert_eq!(count_next, "5");
    assert_eq!(host.line_numbers.count_by_text, "5");

    let (dist_next, _) = apply_step_to_dialog_host(
        &mut host,
        "ln.distance",
        Some("18 pt"),
        StepperValueKind::LengthInUnit {
            unit: super::super::LengthUnit::Pt,
            step_pt: 2.0,
            min_pt: 0.0,
            max_pt: 720.0,
        },
        1,
        MeasurementSystem::Metric,
    )
    .expect("step ln.distance");
    assert_eq!(dist_next, "20 pt");
    assert_eq!(host.line_numbers.from_text_pt_text, "20 pt");

    host.line_numbers.from_text_pt_text = "12".to_owned();
    let (norm, _) = super::super::normalize_host_field_on_blur(&mut host, "ln.distance")
        .expect("blur ln.distance");
    assert_eq!(norm, "12 pt");
}

#[test]
fn table_sort_and_convert_dialog_transitions_validate_and_close_cleanly() {
    use rocx_commands::DocumentSelection;
    use rocx_layout::CaretPosition;
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

    let root = std::env::temp_dir().join(format!("rocx-dlg-tblsort-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init");
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Name\tScore".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: "Name\tScore".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("seed p0");
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "Zebra\t10".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p1,
                    offset: "Zebra\t10".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("seed p1");
    let p2 = session.store().body().index().paragraphs()[2];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p2,
                offset: 0,
                text: "Alpha\t20".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("seed p2");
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
                    paragraph_id: p2,
                    utf16_offset: 8,
                },
            )
            .expect("selection"),
        )
        .expect("set selection");

    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = DialogHost::default();

    // Titles and live-preview keys across all 14 locales.
    for loc in Locale::ALL {
        let cat = catalog(loc);
        for dlg in [
            ActiveDialog::TableSort,
            ActiveDialog::ConvertTextTable {
                table_to_text: false,
            },
            ActiveDialog::ConvertTextTable {
                table_to_text: true,
            },
        ] {
            let title = super::super::dialog_title_for_kind(&dlg, cat);
            assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
        }
    }
    assert!(super::super::key_triggers_live_preview(
        "table.convert_cols"
    ));
    assert!(super::super::key_triggers_live_preview(
        "table.convert_custom_sep"
    ));

    // 1. Convert Text -> Table: bad column count keeps modal open with validation_error.
    let dlg_text_to_tbl = ActiveDialog::ConvertTextTable {
        table_to_text: false,
    };
    state.chrome.active_dialog = dlg_text_to_tbl;
    host.mounted_dialog = dlg_text_to_tbl;
    host.convert_text_table =
        super::super::formatting_dialogs::ConvertTextTableDialogState::from_session(
            &state.session,
            false,
        );
    host.convert_text_table.column_count_text = "99".to_owned();
    assert!(!super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        dlg_text_to_tbl
    ));
    assert_eq!(state.chrome.active_dialog, dlg_text_to_tbl);
    assert!(host.convert_text_table.validation_error.is_some());

    host.convert_text_table.column_count_text = "2".to_owned();
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        dlg_text_to_tbl
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.convert_text_table.validation_error.is_none());
    assert_eq!(state.session.store().body().index().tables().len(), 1);

    // 2. Table Sort: confirms, sorts rows, and clears mounted_dialog + errors.
    state.chrome.active_dialog = ActiveDialog::TableSort;
    host.mounted_dialog = ActiveDialog::TableSort;
    host.table_sort =
        super::super::formatting_dialogs::TableSortDialogState::from_session(&state.session);
    host.table_sort.has_header_row = true;
    host.table_sort.validation_error = Some("stale".to_owned());
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::TableSort
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert!(host.table_sort.validation_error.is_none());

    // 3. Convert Table -> Text: confirms and removes table cleanly.
    let dlg_tbl_to_text = ActiveDialog::ConvertTextTable {
        table_to_text: true,
    };
    state.chrome.active_dialog = dlg_tbl_to_text;
    host.mounted_dialog = dlg_tbl_to_text;
    host.convert_text_table =
        super::super::formatting_dialogs::ConvertTextTableDialogState::from_session(
            &state.session,
            true,
        );
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        dlg_tbl_to_text
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.session.store().body().index().tables().is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn insert_barcode_dialog_transitions_validate_step_and_drop_gpu_cleanly() {
    let root = std::env::temp_dir().join(format!("rocx-dlg-barcode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = DialogHost::default();

    for loc in Locale::ALL {
        let cat = catalog(loc);
        let title = super::super::dialog_title_for_kind(&ActiveDialog::InsertBarcode, cat);
        assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
    }
    state.chrome.active_dialog = ActiveDialog::InsertBarcode;
    host.mounted_dialog = ActiveDialog::InsertBarcode;
    host.barcode = super::super::formatting_dialogs::BarcodeDialogState::from_session_with_system(
        &state.session,
        crate::measurement::MeasurementSystem::Imperial,
    );
    host.barcode.refresh_preview_image(
        state.session.fonts(),
        false,
        220,
        200,
        catalog(Locale::En),
        &mut host.pending_gpu_drops,
    );
    assert!(host.barcode.preview_image.is_some());
    host.release_barcode_preview();
    assert!(host.barcode.preview_image.is_none());
    assert_eq!(host.take_pending_gpu_drops().len(), 1);

    let kind = super::super::steppers_previews::StepperValueKind::LengthPt {
        step_pt: 7.2,
        min_pt: 18.0,
        max_pt: 720.0,
    };
    let (next_w, _) = super::super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "barcode.width",
        None,
        kind,
        1,
        crate::measurement::MeasurementSystem::Imperial,
    )
    .expect("step barcode.width");
    assert_eq!(host.barcode.width_pt_text, next_w);
    let (next_h, _) = super::super::steppers_previews::apply_step_to_dialog_host(
        &mut host,
        "barcode.height",
        None,
        kind,
        -1,
        crate::measurement::MeasurementSystem::Imperial,
    )
    .expect("step barcode.height");
    assert_eq!(host.barcode.height_pt_text, next_h);

    host.barcode.payload = String::new();
    assert!(!super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertBarcode
    ));
    assert!(host.barcode.validation_error.is_some());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::InsertBarcode);

    host.barcode.payload = "HELLO".to_owned();
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertBarcode
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(host.barcode.validation_error.is_none());
    assert!(rocx_commands::selected_drawing_is_barcode(&state.session));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn insert_media_ole_dialog_validates_sandbox_confirms_and_surfaces_errors() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-media-ole-dlg-test-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::super::DialogHost::default();
    for loc in rocx_i18n::Locale::ALL {
        let title = super::super::dialog_title_for_kind(
            &ActiveDialog::InsertMediaOle,
            rocx_i18n::catalog(loc),
        );
        assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
    }
    state.chrome.active_dialog = ActiveDialog::InsertMediaOle;
    host.mounted_dialog = ActiveDialog::InsertMediaOle;
    host.media_ole = super::super::formatting_dialogs::MediaOleDialogState::from_session(
        &state.session,
        super::super::formatting_dialogs::MediaOleTab::Online,
    );
    host.media_ole.online_url = "javascript:alert(1)".to_owned();
    assert!(!super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertMediaOle
    ));
    assert!(host.media_ole.validation_error.is_some());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::InsertMediaOle);

    host.media_ole.online_url = "https://media.example.org/demo".to_owned();
    host.media_ole.display_label = "Demo Stream".to_owned();
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::InsertMediaOle
    ));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(host.media_ole.validation_error.is_none());
    assert!(rocx_commands::selected_drawing_is_media_or_ole(
        &state.session
    ));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn content_control_dialog_cc_inputs_trigger_live_preview_and_refresh_state() {
    for key in [
        "cc.sample",
        "cc.val_min",
        "cc.val_max",
        "cc.val_pattern",
        "cc.val_message",
        "cc.date_format",
        "cc.item_display",
        "cc.item_value",
    ] {
        assert!(
            super::super::key_triggers_live_preview(key),
            "`{key}` must trigger live dialog preview refresh"
        );
    }
    let mut st = super::super::formatting_dialogs::ContentControlDialogState {
        validation_kind: super::super::formatting_dialogs::ContentControlValidationKind::Regex,
        ..Default::default()
    };
    super::super::apply_content_control_input(&mut st, "cc.val_pattern", "^[0-9]+$".to_owned());
    super::super::apply_content_control_input(&mut st, "cc.sample", "abc".to_owned());
    assert!(st.live_validation_error().is_some());
    super::super::apply_content_control_input(&mut st, "cc.sample", "42".to_owned());
    assert!(st.live_validation_error().is_none());
}

#[test]
fn issue2_single_line_input_metrics_leave_headroom_for_descenders() {
    let (std_h_rem, std_py_px, std_lh) = super::super::dialog_single_line_input_metrics(false);
    let (sm_h_rem, sm_py_px, sm_lh) = super::super::dialog_single_line_input_metrics(true);
    let std_px_x = super::super::dialog_single_line_input_padding_x_px(false);
    let sm_px_x = super::super::dialog_single_line_input_padding_x_px(true);
    assert!(std_h_rem >= 1.8 && std_py_px <= 2.0 && std_px_x <= 5.0 && std_lh >= 1.35);
    assert!(sm_h_rem >= 1.6 && sm_py_px <= 1.0 && sm_px_x <= 4.0 && sm_lh >= 1.3);
}
