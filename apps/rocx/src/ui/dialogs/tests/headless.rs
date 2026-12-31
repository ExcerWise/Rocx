use super::super::{build_dialog_content_and_footer, shell_dialogs::execute_batch_export_dialog};
use super::dialog_titles_validation::all_dialogs;
use crate::profile::{DesktopSettings, ProfilePaths};
use crate::recovery_bridge::PendingRecoveryDraft;
use crate::state::{
    ActiveDialog, ActivePanel, DocumentWindowState, ExportLossMode, MarkdownSaveMode, OdtSaveMode,
    PendingExportLoss, PendingMarkdownSave, PendingOdtSave,
};
use crate::ui::AppWorkspaceView;
use gpui_kit::{App, AppContext as _};
use rocx_commands::{EditorSession, FindScope, PathSandbox, SessionConfig};
use rocx_i18n::{Locale, catalog};

pub(in crate::ui) fn verify_dialog_builders_in_app(cx: &mut App) {
    let root = tempfile::tempdir().unwrap();
    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(
                vec![root.path().to_path_buf()],
                vec![root.path().to_path_buf()],
            ),
            ..SessionConfig::default()
        })
        .unwrap(),
        ProfilePaths::from_root(root.path().join("profile")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let cat = catalog(Locale::En);
    let revision = state.session.store().revision();
    let draft = PendingRecoveryDraft {
        doc_id: state.session.document_id().clone(),
        display_name: "Notes.docx".into(),
        generation: 1,
        timestamp_epoch_secs: 1_700_000_000,
        byte_len: 4096,
        has_original_backup: false,
        warnings: vec![],
    };
    state.chrome.pending_recovery_drafts.push(draft.clone());
    let entity = cx.new(|cx| AppWorkspaceView::new(state, None, cx));
    let weak = entity.downgrade();
    entity.update(cx, |ws, cx| {
        let build = |ws: &AppWorkspaceView, kind, cx: &App| {
            let (body, _footer) = build_dialog_content_and_footer(ws, kind, weak.clone(), cat, cx);
            body.len()
        };
        for kind in all_dialogs() {
            ws.state.chrome.active_dialog = kind;
            build(ws, kind, cx);
            assert_eq!(ws.state.session.store().revision(), revision, "{kind:?}");
        }
        verify_recovery_discard_and_cancel(ws, &draft, root.path(), cx);
        verify_privacy_clean_copy_and_redaction(ws, root.path(), cx);
        verify_save_loss_dialogs_and_mnemonics(ws, root.path(), cx);
        verify_find_sync_and_merge_diagnostics(ws, root.path(), cx);
        verify_proofing_tab_and_shared_find_history(ws, cx);

        ws.state.pending_export_loss = None;
        ws.state.chrome.active_dialog = ActiveDialog::BatchExport;
        verify_batch_retry(ws, root.path(), cx);
        assert!(ws.state.session.lifecycle().source_path.is_none());
    });

    verify_populated_minimal_heading_dialogs_in_app(root.path(), cx);
}

fn verify_populated_minimal_heading_dialogs_in_app(root: &std::path::Path, cx: &mut App) {
    let mut heading_session = EditorSession::from_package(
        super::minimal_document_smoke::build_single_heading_package(),
        None,
        SessionConfig {
            discovery_mode: rocx_fonts::DiscoveryMode::BundledOnly,
            sandbox: PathSandbox::confined(vec![root.to_path_buf()], vec![root.to_path_buf()]),
            ..SessionConfig::default()
        },
    )
    .expect("single heading session");
    assert_eq!(
        heading_session.ensure_layout().expect("layout").pages.len(),
        1
    );
    let state = DocumentWindowState::from_startup(
        heading_session,
        ProfilePaths::from_root(root.join("profile-min-heading")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let cat = catalog(Locale::En);
    let revision = state.session.store().revision();
    let entity = cx.new(|cx| AppWorkspaceView::new(state, None, cx));
    let weak = entity.downgrade();
    entity.update(cx, |ws, cx| {
        for kind in all_dialogs() {
            super::minimal_document_smoke::populate_dialog_host_for_dialog(
                &mut ws.state,
                &mut ws.dialog_host,
                kind,
            );
            ws.state.chrome.active_dialog = kind;
            let (body, _footer) = build_dialog_content_and_footer(ws, kind, weak.clone(), cat, cx);
            let _ = body.len();
            assert_eq!(
                ws.state.session.store().revision(),
                revision,
                "populated minimal-heading builder mutated document for {kind:?}"
            );
        }
    });
}

fn verify_recovery_discard_and_cancel(
    ws: &mut AppWorkspaceView,
    draft: &PendingRecoveryDraft,
    root: &std::path::Path,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let cat = catalog(Locale::En);
    let weak = cx.entity().downgrade();
    ws.state.chrome.active_dialog = ActiveDialog::RecoveryPrompt;
    // First step arms discard candidate; second step detects stale/absent draft cleanly.
    assert!(super::super::proofing_templates::loss::confirm_discard_step(ws, draft, false, cx));
    assert_eq!(ws.dialog_host.discard_candidate.as_ref(), Some(draft));
    let (body, _) =
        build_dialog_content_and_footer(ws, ActiveDialog::RecoveryPrompt, weak.clone(), cat, cx);
    assert!(!body.is_empty());
    let outside = root.join("profile").join("recovery");
    std::fs::create_dir_all(&outside).unwrap();
    assert!(!super::super::proofing_templates::loss::confirm_discard_step(ws, draft, true, cx));
    assert!(ws.dialog_host.discard_candidate.is_none());
    assert!(ws.state.chrome.pending_recovery_drafts.is_empty());

    // Verify ExportLossPrompt + RecoveryPrompt cancel paths cleanly reset pending state.
    ws.state.chrome.pending_recovery_drafts.push(draft.clone());
    ws.dialog_host.discard_candidate = Some(draft.clone());
    ws.state.chrome.active_dialog = ActiveDialog::RecoveryPrompt;
    super::super::dialog_content_footer::cancel_pending_prompt_state_for_dialog(
        ws,
        ActiveDialog::RecoveryPrompt,
        cx,
    );
    assert!(ws.dialog_host.discard_candidate.is_none());
}

fn verify_privacy_clean_copy_and_redaction(
    ws: &mut AppWorkspaceView,
    root: &std::path::Path,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let cat = catalog(Locale::En);
    let weak = cx.entity().downgrade();
    ws.state.chrome.active_dialog = ActiveDialog::PrivacyInspector;
    ws.dialog_host.privacy.report.comment_count = 2;
    ws.dialog_host.privacy.report.revision_count = 3;
    ws.dialog_host.privacy.scrub.strip_comments = true;
    ws.dialog_host.privacy.scrub.accept_and_strip_revisions = true;
    for copy in [true, false] {
        ws.dialog_host.privacy.review_confirmation = Some(copy);
        let (body, _) = build_dialog_content_and_footer(
            ws,
            ActiveDialog::PrivacyInspector,
            weak.clone(),
            cat,
            cx,
        );
        assert!(!body.is_empty());
        assert_eq!(ws.dialog_host.privacy.review_confirmation, Some(copy));
    }
    // Cancel mnemonic consumes pending review confirmation without closing modal.
    assert!(
        super::super::mnemonics::dispatch::mnemonic_cancel_consumes_confirmation(
            ActiveDialog::PrivacyInspector,
            &mut ws.dialog_host
        )
    );
    assert_eq!(ws.dialog_host.privacy.review_confirmation, None);

    // Clean copy succeeds on matching doc/revision, rejects collision, and ignores stale revision.
    let doc_id = ws.state.session.document_id().clone();
    let rev = ws.state.session.store().revision();
    let opts = ws.dialog_host.privacy.scrub;
    let out = root.join("clean-copy.docx");
    assert!(
        !super::super::privacy_dialogs::privacy::apply_clean_copy_to_path(
            ws,
            &doc_id,
            rocx_contracts::RevisionId(rev.0 + 1),
            &opts,
            &out
        )
    );
    assert!(!out.exists());
    assert!(
        super::super::privacy_dialogs::privacy::apply_clean_copy_to_path(
            ws, &doc_id, rev, &opts, &out
        )
    );
    assert!(out.is_file());
    assert!(
        !super::super::privacy_dialogs::privacy::apply_clean_copy_to_path(
            ws, &doc_id, rev, &opts, &out
        )
    );
    assert!(ws.dialog_host.privacy.validation_error.is_some());

    // Scrub original with metadata only updates status message cleanly; empty selection errors.
    ws.dialog_host.privacy.scrub.strip_comments = false;
    ws.dialog_host.privacy.scrub.accept_and_strip_revisions = false;
    ws.dialog_host.privacy.scrub.strip_core_properties = true;
    super::super::privacy_dialogs::privacy::scrub_original(ws, cat, cx);
    assert!(ws.dialog_host.privacy.status_message.is_some());
    ws.dialog_host.privacy.scrub = rocx_contracts::PrivacyScrubOptions {
        strip_core_properties: false,
        strip_app_properties: false,
        strip_custom_properties: false,
        strip_comments: false,
        accept_and_strip_revisions: false,
        strip_rsids: false,
        strip_printer_and_author_settings: false,
        strip_image_metadata: false,
        ..rocx_contracts::PrivacyScrubOptions::default()
    };
    // All flags false is a safe 0-item no-op (and UI blocks via has_selection() == false).
    assert!(!ws.dialog_host.privacy.has_selection());
    super::super::privacy_dialogs::privacy::scrub_original(ws, cat, cx);
    assert!(
        ws.dialog_host
            .privacy
            .status_message
            .as_deref()
            .is_some_and(|msg| msg.contains("(0)"))
    );

    ws.state.chrome.active_panel = crate::state::ActivePanel::Redaction;
    ws.state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "SecretTokenHere" }),
        ))
        .unwrap();
    ws.dialog_host.redaction.search_term = "SecretTokenHere".into();
    ws.state
        .session
        .execute_command(
            ws.dialog_host
                .redaction
                .build_find_and_mark_command(cat)
                .unwrap(),
        )
        .unwrap();
    for x in 1..=13 {
        let cmd = ws
            .dialog_host
            .redaction
            .build_add_rect_command_for_bounds(0, f64::from(x), 72.0, 144.0, 24.0, cat)
            .unwrap();
        ws.state.session.execute_command(cmd).unwrap();
    }
    ws.dialog_host
        .redaction
        .sync_marks_from_session(&ws.state.session);
    let (can_apply, excluded_rects, excluded_nodes) =
        ws.state.session.redaction_eligibility().unwrap();
    assert_eq!((can_apply, excluded_rects, excluded_nodes), (true, 13, 0));
    let pane_props = crate::ui::redaction_pane::RedactionPaneProps {
        dialog_host: &ws.dialog_host,
        style_redacted: ws.state.session.style_redacted_paragraphs(),
        mark_summaries: crate::ui::redaction_pane::build_mark_summaries(
            ws.state.session.package(),
            ws.state.session.redaction_marks(),
            cat,
        ),
        can_mark_selection: false,
        redaction_area_draw_mode: false,
        show_preview: ws.state.chrome.show_redaction_preview,
        can_apply,
        excluded_rects: excluded_rects as u64,
        excluded_nodes: excluded_nodes as u64,
        weak: weak.clone(),
    };
    let _body = crate::ui::redaction_pane::render_redaction_pane_body(&pane_props, cat, cx);
    ws.dialog_host.redaction.pending_export_path = None;
    assert!(
        super::super::privacy_dialogs::privacy::execute_export_redacted_pdf_dialog(ws, cx).is_err()
    );
    assert!(ws.dialog_host.redaction.validation_error.is_some());
    let out_pdf = root.join("headless-redacted.pdf");
    ws.dialog_host.redaction.pending_export_path = Some(out_pdf.clone());
    let _export_dlg =
        super::super::privacy_dialogs::privacy::build_export_redacted_pdf_dialog(ws, weak, cat, cx);
    super::super::privacy_dialogs::privacy::execute_export_redacted_pdf_dialog(ws, cx)
        .expect("export redacted pdf dialog confirms");
    assert!(out_pdf.exists());
    assert!(ws.dialog_host.redaction.pending_export_path.is_none());
    assert_eq!(
        ws.state.chrome.last_status_banner_kind,
        crate::state::StatusBannerKind::Success
    );
    super::super::privacy_dialogs::privacy::execute_apply_redactions_command(ws, cat, cx);
    assert!(ws.dialog_host.redaction.status_message.is_some());
    assert_eq!(
        ws.state.session.redaction_eligibility().unwrap(),
        (false, 13, 0)
    );
}

fn verify_save_loss_dialogs_and_mnemonics(
    ws: &mut AppWorkspaceView,
    root: &std::path::Path,
    cx: &gpui_kit::Context<AppWorkspaceView>,
) {
    let cat = catalog(Locale::En);
    let weak = cx.entity().downgrade();
    let target = root.join("copy.fodt");

    // Fallback builders when pending state is None.
    ws.state.pending_markdown_save = None;
    ws.state.pending_odt_save = None;
    ws.state.pending_export_loss = None;
    for kind in [
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::ExportLossPrompt,
    ] {
        ws.state.chrome.active_dialog = kind;
        build_dialog_content_and_footer(ws, kind, weak.clone(), cat, cx);
        assert!(
            !super::super::mnemonics::dispatch::save_loss_docx_mnemonic_allowed(&ws.state, kind)
        );
    }

    // Markdown Save As vs Export.
    for mode in [
        MarkdownSaveMode::SaveAs {
            path: root.join("out.md"),
        },
        MarkdownSaveMode::Export {
            path: root.join("out.md"),
        },
    ] {
        let is_export = matches!(mode, MarkdownSaveMode::Export { .. });
        ws.state.pending_markdown_save = Some(PendingMarkdownSave {
            target_display_name: "out.md".into(),
            categories: vec![],
            mode,
        });
        ws.state.chrome.active_dialog = ActiveDialog::MarkdownSaveLossPrompt;
        assert!(
            !build_dialog_content_and_footer(
                ws,
                ActiveDialog::MarkdownSaveLossPrompt,
                weak.clone(),
                cat,
                cx
            )
            .0
            .is_empty()
        );
        assert_eq!(
            super::super::mnemonics::dispatch::save_loss_docx_mnemonic_allowed(
                &ws.state,
                ActiveDialog::MarkdownSaveLossPrompt
            ),
            !is_export
        );
    }

    // ODT Save As vs Export.
    for mode in [
        OdtSaveMode::SaveAs {
            path: root.join("out.odt"),
        },
        OdtSaveMode::Export {
            path: root.join("out.odt"),
        },
    ] {
        let is_export = matches!(mode, OdtSaveMode::Export { .. });
        ws.state.pending_odt_save = Some(PendingOdtSave {
            target_display_name: "out.odt".into(),
            categories: vec![],
            mode,
        });
        ws.state.chrome.active_dialog = ActiveDialog::OdtSaveLossPrompt;
        assert!(
            !build_dialog_content_and_footer(
                ws,
                ActiveDialog::OdtSaveLossPrompt,
                weak.clone(),
                cat,
                cx
            )
            .0
            .is_empty()
        );
        assert_eq!(
            super::super::mnemonics::dispatch::save_loss_docx_mnemonic_allowed(
                &ws.state,
                ActiveDialog::OdtSaveLossPrompt
            ),
            !is_export
        );
    }

    // ExportLossPrompt modes.
    for mode in [
        ExportLossMode::Export,
        ExportLossMode::SaveAs,
        ExportLossMode::DirectSave,
    ] {
        let pending = PendingExportLoss {
            path: target.clone(),
            format: "fodt".into(),
            format_label: "FODT".into(),
            target_display_name: "copy.fodt".into(),
            i18n_keys: vec![],
            mode,
        };
        ws.state.pending_export_loss = Some(pending.clone());
        ws.state.chrome.active_dialog = ActiveDialog::ExportLossPrompt;
        assert!(
            !build_dialog_content_and_footer(
                ws,
                ActiveDialog::ExportLossPrompt,
                weak.clone(),
                cat,
                cx
            )
            .0
            .is_empty()
        );
        assert_eq!(
            super::super::mnemonics::dispatch::save_loss_docx_mnemonic_allowed(
                &ws.state,
                ActiveDialog::ExportLossPrompt
            ),
            mode != ExportLossMode::Export
        );
        assert_eq!(ws.state.pending_export_loss.as_ref(), Some(&pending));
        assert!(!target.exists());
    }
    ws.state.pending_markdown_save = None;
    ws.state.pending_odt_save = None;
    ws.state.pending_export_loss = None;
}

fn verify_find_sync_and_merge_diagnostics(
    ws: &mut AppWorkspaceView,
    root: &std::path::Path,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let cat = catalog(Locale::En);
    ws.state.chrome.active_panel = ActivePanel::Navigation;
    ws.nav_tab = crate::ui::NavigationTabKind::Find;
    ws.find_query = "hello".into();
    ws.find_match_case = true;
    ws.find_whole_word = true;
    ws.find_search_comments = true;
    ws.dialog_host.pending_preserve_dialog = None;
    ws.state
        .chrome
        .feature_visibility
        .set_enabled(crate::feature_groups::FeatureGroup::Reviewing, false);
    super::super::dialog_content_footer::sync_find_replace_from_navigation(ws, true);
    assert_eq!(ws.dialog_host.find_replace.find_text, "hello");
    assert!(ws.dialog_host.find_replace.match_case);
    assert_eq!(ws.dialog_host.find_replace.scope, FindScope::ActiveStory);
    assert!(ws.dialog_host.find_replace.comment_author.is_empty());
    let doc_id = ws.state.session.document_id().clone();
    let rev = ws.state.session.store().revision();
    ws.find_search_comments = true;
    ws.sync_find_matches(doc_id.clone(), rev);
    assert!(!ws.find_search_comments);
    // Sync word count cache: cold fill + cached selection path.
    ws.sync_word_count_cache();
    assert!(ws.word_count_key.is_some());
    ws.word_count_key = None;
    ws.sync_word_count_cache();
    assert!(ws.word_count_key.is_some());
    // Verify sync_find_replace_from_navigation with find_search_comments = false.
    ws.find_search_comments = false;
    super::super::dialog_content_footer::sync_find_replace_from_navigation(ws, false);
    assert_eq!(ws.dialog_host.find_replace.scope, FindScope::ActiveStory);

    // ExportLossPrompt cancel clears both pending_export_loss and pending_lifecycle_action.
    ws.state.pending_export_loss = Some(PendingExportLoss {
        path: root.join("x.fodt"),
        format: "fodt".into(),
        format_label: "FODT".into(),
        target_display_name: "x.fodt".into(),
        i18n_keys: vec![],
        mode: ExportLossMode::Export,
    });
    ws.state.pending_lifecycle_action = Some(crate::state::PendingLifecycleAction::CloseWindow);
    ws.state.chrome.active_dialog = ActiveDialog::ExportLossPrompt;
    super::super::dialog_content_footer::cancel_pending_prompt_state_for_dialog(
        ws,
        ActiveDialog::ExportLossPrompt,
        cx,
    );
    assert!(ws.state.pending_export_loss.is_none());
    assert!(ws.state.pending_lifecycle_action.is_none());

    // Merge diagnostic paths.
    let mut merge = super::super::compare_dialog::MergeDialogState::default();
    assert_eq!(merge.missing_input(cat).map(|(f, _)| f), Some("merge.base"));
    merge.base_path = root.join("missing-a.docx").to_string_lossy().into_owned();
    assert_eq!(merge.missing_input(cat).map(|(f, _)| f), Some("merge.ours"));
    merge.ours_path = root.join("missing-b.docx").to_string_lossy().into_owned();
    assert_eq!(
        merge.missing_input(cat).map(|(f, _)| f),
        Some("merge.theirs")
    );
    merge.theirs_path = root.join("missing-c.docx").to_string_lossy().into_owned();
    assert!(merge.missing_input(cat).is_none());
    let bad = merge.invalid_input(&ws.state.session, cat).unwrap();
    assert_eq!(bad.0, "merge.base");
    assert!(bad.1.contains(&cat.translate("dialogs.merge.baseDocument")));

    // BatchExport overwrite guard blocks Confirm mnemonic.
    ws.dialog_host.batch_export.overwrite = Some((0, vec![root.join("x.md")], vec![]));
    assert!(super::super::mnemonics::dispatch::mnemonic_confirm_blocked(
        ActiveDialog::BatchExport,
        &ws.dialog_host
    ));
    ws.dialog_host.batch_export.overwrite = None;
    assert!(
        !super::super::mnemonics::dispatch::mnemonic_confirm_blocked(
            ActiveDialog::BatchExport,
            &ws.dialog_host
        )
    );
}

fn verify_batch_retry(
    ws: &mut AppWorkspaceView,
    dir: &std::path::Path,
    cx: &gpui_kit::Context<AppWorkspaceView>,
) {
    let cat = catalog(Locale::En);
    let st = &mut ws.dialog_host.batch_export;
    st.output_dir = dir.to_string_lossy().into_owned();
    st.clear_all();
    st.toggle_format("txt", true);
    st.toggle_format("md", true);
    let existing = dir.join("Untitled.md");
    let blocked = dir.join("Untitled.txt");
    std::fs::write(&existing, b"before").unwrap();
    std::fs::create_dir(&blocked).unwrap();
    assert!(!execute_batch_export_dialog(ws, cat));
    assert_eq!(std::fs::read(&existing).unwrap(), b"before");
    assert!(ws.dialog_host.batch_export.overwrite.is_some());
    assert!(!execute_batch_export_dialog(ws, cat));
    let st = &ws.dialog_host.batch_export;
    assert_eq!(st.report.written.len(), 1);
    assert_eq!(
        st.report.written[0].canonicalize().unwrap(),
        existing.canonicalize().unwrap()
    );
    assert_eq!(st.report.errors.len(), 1);
    assert!(st.is_selected("txt") && !st.is_selected("md"));
    let (body, _) = build_dialog_content_and_footer(
        ws,
        ActiveDialog::BatchExport,
        cx.entity().downgrade(),
        cat,
        cx,
    );
    assert!(!body.is_empty());
    std::fs::write(&existing, b"external edit").unwrap();
    std::fs::remove_dir(&blocked).unwrap();
    assert!(!execute_batch_export_dialog(ws, cat));
    assert!(ws.dialog_host.batch_export.report.errors.is_empty());
    assert_eq!(ws.dialog_host.batch_export.report.written.len(), 2);
    assert_eq!(std::fs::read(&existing).unwrap(), b"external edit");
    assert!(blocked.is_file());
}

fn verify_proofing_tab_and_shared_find_history(
    ws: &mut AppWorkspaceView,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let cat = catalog(Locale::En);
    let weak = cx.entity().downgrade();

    // 1. Proofing tab uses a single-column vertical list (Grammar & Style Rules below dicts).
    ws.dialog_host.settings =
        super::super::shell_dialogs::SettingsDialogState::from_state(&ws.state);
    ws.dialog_host.settings.tab = super::super::shell_dialogs::SettingsTab::Proofing;
    ws.dialog_host
        .settings
        .dictionary_packs
        .push(rocx_contracts::DictionaryPackInfo {
            language: "pt-BR".to_owned(),
            source: rocx_contracts::DictionaryPackSource::User,
            word_count: 1234,
            has_hyphenation: true,
            has_thesaurus: true,
        });
    ws.dialog_host.settings.pack_catalog_open = false;
    let closed_items = super::super::shell_dialogs::build_settings_proofing_tab(ws, &weak, cat, cx);
    assert!(
        closed_items.len() > 2,
        "Proofing tab must stack sections vertically in one column, got {} top-level items",
        closed_items.len()
    );
    ws.dialog_host.settings.pack_catalog_open = true;
    let open_items = super::super::shell_dialogs::build_settings_proofing_tab(ws, &weak, cat, cx);
    assert!(
        open_items.len() > closed_items.len(),
        "Opening pack catalog should append catalog rows directly in the single-column Proofing tab"
    );
    ws.dialog_host.settings.pack_catalog_open = false;

    // 2. Navigation Pane Find shares recent_find_queries with the Find & Replace dialog.
    ws.state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "hello world alpha beta hello" }),
        ))
        .expect("insert searchable text");
    ws.state
        .chrome
        .feature_visibility
        .set_enabled(crate::feature_groups::FeatureGroup::Reviewing, true);
    ws.state.chrome.active_panel = ActivePanel::Navigation;
    ws.nav_tab = crate::ui::NavigationTabKind::Find;
    ws.state.settings.recent_find_queries.clear();

    // Empty query is never recorded.
    ws.find_query.clear();
    assert!(!ws.record_nav_find_history());
    assert!(ws.state.settings.recent_find_queries.is_empty());

    // Pressing Enter / stepping records query and persists to settings.json; repeating returns false.
    ws.find_query = "hello".to_owned();
    ws.find_key = None;
    ws.step_find_match(1, cx);
    assert_eq!(ws.state.settings.recent_find_queries, vec!["hello"]);
    assert!(!ws.record_nav_find_history());
    let reloaded = DesktopSettings::load(&ws.state.profile.settings_path()).expect("load settings");
    assert_eq!(reloaded.recent_find_queries, vec!["hello"]);

    // Clicking a live match card records the active query in shared history.
    ws.find_query = "world".to_owned();
    ws.find_key = None;
    let doc_id = ws.state.session.document_id().clone();
    let rev = ws.state.session.store().revision();
    ws.sync_find_matches(doc_id.clone(), rev);
    assert!(!ws.find_matches.is_empty());
    ws.jump_to_find_index(0, cx);
    assert_eq!(
        ws.state.settings.recent_find_queries,
        vec!["world", "hello"]
    );

    // Find & Replace dialog writes into the exact same recent_find_queries list.
    ws.dialog_host.find_replace.find_text = "alpha".to_owned();
    super::super::find_replace::record_find_replace_history(ws, false);
    assert_eq!(
        ws.state.settings.recent_find_queries,
        vec!["alpha", "world", "hello"]
    );

    // Selecting a history entry updates nav find state, promotes it to index 0, and refreshes hits.
    ws.apply_nav_find_history_query_state("hello".to_owned());
    assert_eq!(ws.find_query, "hello");
    assert!(ws.find_key.is_none());
    assert_eq!(ws.active_find_index, 0);
    assert_eq!(
        ws.state.settings.recent_find_queries,
        vec!["hello", "alpha", "world"]
    );
    ws.sync_find_matches(doc_id, rev);
    assert_eq!(ws.find_matches.len(), 2);
}
