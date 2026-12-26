use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_store::TemplateUpdateOutcome;
use serde_json::json;

use super::{ActiveDialog, DocumentWindowState, PendingLifecycleAction};
use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
use crate::recovery_bridge::{RecoveryCoordinator, scan_recoverable_drafts};

#[test]
fn dirty_guard_prompts_on_open_new_close_and_discard_clears_recovery() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().unwrap();
    let coordinator = RecoveryCoordinator::spawn(profile.recovery_dir()).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig {
        recovery: Some(coordinator.handle()),
        ..SessionConfig::default()
    })
    .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Dirty text" }),
        ))
        .unwrap();
    coordinator.handle().flush_now().unwrap();
    let doc_id = session.document_id().clone();
    assert!(profile.recovery_dir().join(doc_id.as_str()).exists());

    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert!(!state.request_dirty_guard(PendingLifecycleAction::NewBlankDocument));
    assert_eq!(
        state.chrome.active_dialog,
        ActiveDialog::UnsavedChangesPrompt
    );
    state.cancel_pending_lifecycle_action();
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.pending_lifecycle_action.is_none());

    assert!(!state.request_dirty_guard(PendingLifecycleAction::ShowStartScreen));
    assert_eq!(
        state.chrome.active_dialog,
        ActiveDialog::UnsavedChangesPrompt
    );
    assert_eq!(
        state.pending_lifecycle_action,
        Some(PendingLifecycleAction::ShowStartScreen)
    );
    state.cancel_pending_lifecycle_action();
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.pending_lifecycle_action.is_none());

    assert!(!state.request_dirty_guard(PendingLifecycleAction::OpenDocument { path: None }));
    let handle = coordinator.handle();
    let next = state.confirm_discard_for_pending(Some(&handle));
    assert_eq!(
        next,
        Some(PendingLifecycleAction::OpenDocument { path: None })
    );
    coordinator.handle().flush_now().unwrap();
    assert!(!profile.recovery_dir().join(doc_id.as_str()).exists());

    assert!(!state.request_window_close());
    assert_eq!(
        state.chrome.active_dialog,
        ActiveDialog::UnsavedChangesPrompt
    );
    let close_action = state.confirm_discard_for_pending(Some(&handle));
    assert_eq!(close_action, Some(PendingLifecycleAction::CloseWindow));
    assert!(state.request_window_close());

    drop(state);
    coordinator.shutdown();
    assert!(
        scan_recoverable_drafts(&profile.recovery_dir())
            .unwrap()
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn window_title_shows_untitled_for_dotx_new_document_and_template_badge_for_edit_template() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-title-{nanos}"));
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let tpl_path = root.join("Template.dotx");
    std::fs::write(
        &tpl_path,
        rocx_store::embedded_default_normal_dotx()
            .to_bytes()
            .unwrap(),
    )
    .unwrap();

    for action in [
        crate::profile::OpenAction::CliOpen,
        crate::profile::OpenAction::NewFromTemplate,
    ] {
        let (session, _) = crate::profile::open_document_session(
            &tpl_path,
            action,
            &profile,
            SessionConfig::default(),
        )
        .unwrap();
        let state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings.clone(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert_eq!(state.window_title(), "Untitled — Rocx");
    }

    let (edit_session, _) = crate::profile::open_document_session(
        &tpl_path,
        crate::profile::OpenAction::EditTemplate,
        &profile,
        SessionConfig::default(),
    )
    .unwrap();
    let edit_state = DocumentWindowState::from_startup(
        edit_session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert_eq!(edit_state.window_title(), "Template.dotx [Template] — Rocx");

    let pro_edition = rocx_contracts::EditionInfo {
        id: "pro",
        display_name: "Rocx Pro",
        binary_name: "rocx-pro",
        cli_name: "rocx-pro-cli",
        profile_dir_name: "Rocx",
        capabilities: &[],
    };
    let pro_state = edit_state.with_edition(pro_edition);
    assert_eq!(
        pro_state.window_title(),
        "Template.dotx [Template] — Rocx Pro"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn desktop_chrome_state_syncs_and_persists_reviewing_toolbar_flag() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-rev-tb-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let mut settings = profile.ensure_initialized().unwrap();
    settings.show_classic_reviewing_toolbar = true;

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert!(state.chrome.show_classic_reviewing_toolbar);

    state.chrome.show_classic_reviewing_toolbar = false;
    state.sync_and_persist_settings().unwrap();
    let reloaded = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    assert!(!reloaded.show_classic_reviewing_toolbar);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stage_markdown_save_if_lossy_prompts_only_when_unsupported_formatting_present() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-md-loss-{nanos}"));
    std::fs::create_dir_all(&root).unwrap();
    let md_path = root.join("clean.md");
    std::fs::write(&md_path, b"# Title\n\nClean body.\n").unwrap();

    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let (session, tpl) = crate::profile::open_document_session(
        &md_path,
        crate::profile::OpenAction::CliOpen,
        &profile,
        SessionConfig::default(),
    )
    .unwrap();
    let mut state = DocumentWindowState::from_startup(session, profile, settings, tpl, false);

    assert!(!state.stage_markdown_save_if_lossy(super::MarkdownSaveMode::DirectSave));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.pending_markdown_save.is_none());

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.selectAll").unwrap(),
            json!({}),
        ))
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("text.color").unwrap(),
            json!({ "color": "#AA0000" }),
        ))
        .unwrap();

    assert!(state.stage_markdown_save_if_lossy(super::MarkdownSaveMode::DirectSave));
    assert_eq!(
        state.chrome.active_dialog,
        ActiveDialog::MarkdownSaveLossPrompt
    );
    let staged = state.pending_markdown_save.as_ref().expect("staged");
    assert_eq!(staged.target_display_name, "clean.md");
    assert!(
        staged
            .categories
            .contains(&rocx_commands::MarkdownLossCategory::ColorsAndHighlighting)
    );

    state.cancel_pending_markdown_save();
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.pending_markdown_save.is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stage_odt_save_if_lossy_prompts_only_when_unsupported_features_present() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-odt-loss-{nanos}"));
    std::fs::create_dir_all(&root).unwrap();
    let odt_path = root.join("clean.odt");

    let mut writer = EditorSession::new_blank(SessionConfig::default()).unwrap();
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Clean ODT body." }),
        ))
        .unwrap();
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": odt_path.to_string_lossy(), "format": "odt" }),
        ))
        .unwrap();

    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let (session, tpl) = crate::profile::open_document_session(
        &odt_path,
        crate::profile::OpenAction::CliOpen,
        &profile,
        SessionConfig::default(),
    )
    .unwrap();
    let mut state = DocumentWindowState::from_startup(session, profile, settings, tpl, false);

    assert!(!state.stage_odt_save_if_lossy(super::OdtSaveMode::DirectSave));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.pending_odt_save.is_none());

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            json!({ "linearText": "a+b=c" }),
        ))
        .unwrap();

    assert!(state.stage_odt_save_if_lossy(super::OdtSaveMode::DirectSave));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::OdtSaveLossPrompt);
    let staged = state.pending_odt_save.as_ref().expect("staged odt");
    assert_eq!(staged.target_display_name, "clean.odt");
    assert!(
        staged
            .categories
            .contains(&rocx_commands::OdtLossCategory::MathEquations)
    );

    state.cancel_pending_odt_save();
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.pending_odt_save.is_none());

    let export_target = root.join("exported-copy.odt");
    assert!(state.stage_odt_save_if_lossy(super::OdtSaveMode::Export {
        path: export_target,
    }));
    assert_eq!(
        state
            .pending_odt_save
            .as_ref()
            .expect("staged export")
            .target_display_name,
        "exported-copy.odt"
    );
    state.cancel_pending_lifecycle_action();
    assert!(state.pending_odt_save.is_none());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dual_side_panes_state_syncs_session_flags_and_preserves_left_nav_across_docks() {
    use rocx_contracts::PaneDockSide;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-dual-dock-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert!(state.toggle_panel_in_dock(super::ActivePanel::Navigation, Some(PaneDockSide::Left)));
    assert!(state.toggle_panel_in_dock(super::ActivePanel::Comments, Some(PaneDockSide::Right)));
    assert_eq!(
        state.chrome.pane_layout.left,
        super::ActivePanel::Navigation
    );
    assert_eq!(state.chrome.pane_layout.right, super::ActivePanel::Comments);
    assert!(state.session.comments_pane_open());

    // Detach Comments and open VersionHistory on Right: both session review flags stay true!
    assert!(state.detach_dock_panel(PaneDockSide::Right, (1280.0, 800.0)));
    assert!(state.toggle_panel_in_dock(
        super::ActivePanel::VersionHistory,
        Some(PaneDockSide::Right)
    ));
    assert!(state.session.comments_pane_open());
    assert!(state.session.version_history_pane_open());

    // Closing detached Comments clears only detached + comments_pane_open, keeping Navigation & VersionHistory.
    assert_eq!(
        state.close_detached_pane(),
        Some(super::ActivePanel::Comments)
    );
    assert!(!state.session.comments_pane_open());
    assert!(state.session.version_history_pane_open());
    assert_eq!(
        state.chrome.pane_layout.left,
        super::ActivePanel::Navigation
    );
    assert!(state.chrome.last_detached_bounds.is_some());

    // Persist and reload across startup.
    state.chrome.pane_layout.left_width_px = 315.0;
    state.chrome.pane_layout.right_width_px = 390.0;
    state.sync_and_persist_settings().unwrap();
    let reloaded_settings =
        crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    let reloaded = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        profile,
        reloaded_settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert_eq!(
        reloaded.chrome.pane_layout.left,
        super::ActivePanel::Navigation
    );
    assert_eq!(
        reloaded.chrome.pane_layout.right,
        super::ActivePanel::VersionHistory
    );
    assert!((reloaded.chrome.pane_layout.left_width_px - 315.0).abs() < 1e-4);
    assert!((reloaded.chrome.pane_layout.right_width_px - 390.0).abs() < 1e-4);
    assert!(reloaded.session.version_history_pane_open());

    // Legacy boolean fallback when left_panel / right_panel are None.
    let legacy = crate::profile::DesktopSettings {
        show_navigation_pane: true,
        show_styles_pane: true,
        ..crate::profile::DesktopSettings::default()
    };
    let legacy_chrome = super::DesktopChromeState::from_settings(&legacy);
    assert_eq!(
        legacy_chrome.pane_layout.left,
        super::ActivePanel::Navigation
    );
    assert_eq!(legacy_chrome.pane_layout.right, super::ActivePanel::Styles);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stage_export_loss_if_lossy_detects_rtf_and_txt_loss() {
    assert!(std::mem::size_of::<ActiveDialog>() <= 2);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-export-loss-{nanos}"));
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Header and body" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            json!({ "linearText": "a+b=c" }),
        ))
        .unwrap();

    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let txt_path = root.join("out.txt");
    assert!(state.stage_export_loss_if_lossy(&txt_path, "txt"));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::ExportLossPrompt);
    let pending = state.pending_export_loss.as_ref().expect("staged txt loss");
    assert_eq!(pending.format, "txt");
    assert!(!pending.i18n_keys.is_empty());

    state.cancel_pending_export_loss();
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert!(state.pending_export_loss.is_none());

    let hwpx_path = root.join("out.hwpx");
    assert!(state.stage_export_loss_if_lossy(&hwpx_path, "hwpx"));
    assert_eq!(state.chrome.active_dialog, ActiveDialog::ExportLossPrompt);
    let hwpx_pending = state
        .pending_export_loss
        .as_ref()
        .expect("staged hwpx export");
    assert_eq!(hwpx_pending.format, "hwpx");
    assert_eq!(hwpx_pending.mode, super::ExportLossMode::Export);
    assert_eq!(hwpx_pending.target_display_name, "out.hwpx");
    assert!(
        hwpx_pending
            .i18n_keys
            .iter()
            .any(|k| k == "exportLoss.loss.mathEquations")
    );
    state.cancel_pending_export_loss();

    assert!(state.stage_lossy_export_with_mode(
        Some(&hwpx_path),
        "hwpx",
        super::ExportLossMode::SaveAs,
    ));
    assert_eq!(
        state.pending_export_loss.as_ref().map(|p| p.mode),
        Some(super::ExportLossMode::SaveAs)
    );
    state.cancel_pending_export_loss();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn toolbar_reorder_toggle_and_reset_persist_across_settings_reload() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-tb-{nanos}"));
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert!(state.toggle_toolbar_slot("formatting", "text.superscript"));
    assert!(state.reorder_toolbar_slot("formatting", 0, 3));
    assert!(state.reorder_toolbar_slot("qat", 0, 3));

    let reloaded = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    let fmt_slots =
        crate::ui::toolbar_layout::resolve_toolbar_slots("formatting", &reloaded.toolbar_layouts);
    assert!(fmt_slots.contains(&"text.superscript"));
    assert_eq!(fmt_slots[2], "styles.gallery");
    assert_eq!(reloaded.qat_slots[2], "file.save");

    state.reset_toolbar_layout("formatting");
    let reloaded_reset = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    assert!(!reloaded_reset.toolbar_layouts.contains_key("formatting"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reconcile_hidden_features_clears_hidden_panels_dialogs_tab_and_modes() {
    use rocx_contracts::{CommandId, EditorMode, PrintPreviewGrid};

    use crate::feature_groups::FeatureVisibility;
    use crate::profile::DesktopSettings;
    use crate::state::ActivePanel;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setEditorMode").unwrap(),
            serde_json::json!({ "mode": "reviewing" }),
        ))
        .expect("reviewing mode");
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-reconcile-vis")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.chrome.active_ribbon_tab = "design";
    state.chrome.active_panel = ActivePanel::Reviewing;
    state.chrome.active_dialog = ActiveDialog::CompareDocuments;
    state.chrome.print_preview.grid = PrintPreviewGrid::BookSpread;
    state.chrome.feature_visibility = FeatureVisibility::minimal();

    state.reconcile_hidden_features();

    assert_eq!(state.chrome.active_ribbon_tab, "home");
    assert_eq!(state.chrome.active_panel, ActivePanel::None);
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
    assert_eq!(state.session.editor_mode(), EditorMode::Editing);
    assert_eq!(state.chrome.print_preview.grid, PrintPreviewGrid::Single);
}

#[test]
fn stage_languages_overview_triggers_on_multilingual_save_and_template_save() {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-lang-save-hook")),
        crate::profile::DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "English only" }),
        ))
        .unwrap();
    assert!(!state.stage_languages_overview_if_multilingual(super::LanguageSaveMode::DirectSave));

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": " Bom dia" }),
        ))
        .unwrap();
    let pid = state.session.selection().anchor().paragraph_id.0;
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("proof.setRunLanguage").unwrap(),
            serde_json::json!({ "paragraphId": pid, "start": 13, "end": 20, "lang": "pt-BR" }),
        ))
        .unwrap();

    assert!(
        state.stage_languages_overview_if_multilingual(super::LanguageSaveMode::SaveAs {
            path: std::path::PathBuf::from("sample.dotx"),
            as_template: true,
        })
    );
    assert_eq!(state.chrome.active_dialog, ActiveDialog::LanguagesOverview);
    assert!(matches!(
        state.pending_language_save.as_ref().map(|p| &p.mode),
        Some(super::LanguageSaveMode::SaveAs {
            as_template: true,
            ..
        })
    ));

    state.cancel_pending_language_save();
    assert!(state.pending_language_save.is_none());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
}

#[test]
fn reorder_visible_toolbar_slot_maps_visible_indices_past_hidden_slots_and_persists() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-vis-reorder-{nanos}"));
    let profile = ProfilePaths::from_root(root.join("profile"));
    let mut settings = profile.ensure_initialized().unwrap();
    // Put a slot hidden under minimal visibility ("comment.new") between visible slots.
    settings.qat_slots = vec![
        "file.save".to_owned(),
        "comment.new".to_owned(),
        "edit.undo".to_owned(),
        "edit.redo".to_owned(),
    ];
    settings.feature_visibility = crate::feature_groups::FeatureVisibility::minimal();
    settings.save(&profile.settings_path()).unwrap();

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert!(!state.reorder_visible_toolbar_slot("unknown", 0, 2));
    assert!(!state.reorder_visible_toolbar_slot("qat", 0, 1));
    assert!(!state.reorder_visible_toolbar_slot("qat", 9, 0));

    // Visible slots are: 0=file.save (raw 0), 1=edit.undo (raw 2), 2=edit.redo (raw 3).
    // Drag visible index 0 to the end (visible_to_idx = 3).
    assert!(state.reorder_visible_toolbar_slot("qat", 0, 3));
    assert_eq!(
        state.chrome.qat_slots,
        vec!["comment.new", "edit.undo", "edit.redo", "file.save"]
    );

    // Drag visible index 2 (file.save, raw 3) before visible index 0 (edit.undo, raw 1).
    assert!(state.reorder_visible_toolbar_slot("qat", 2, 0));
    assert_eq!(
        state.chrome.qat_slots,
        vec!["comment.new", "file.save", "edit.undo", "edit.redo"]
    );

    let reloaded = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    assert_eq!(
        reloaded.qat_slots,
        vec!["comment.new", "file.save", "edit.undo", "edit.redo"]
    );
    assert_eq!(
        reloaded.toolbar_layouts.get("qat").unwrap(),
        &reloaded.qat_slots
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn toolbar_color_feedback_recognizes_color_slots() {
    use super::ToolbarColorFeedback;

    assert!(ToolbarColorFeedback::is_color_slot("text.color"));
    assert!(ToolbarColorFeedback::is_color_slot("text.highlight"));
    assert!(ToolbarColorFeedback::is_color_slot("paragraph.shading"));
    assert!(ToolbarColorFeedback::is_color_slot("table.cellFill"));
    assert!(ToolbarColorFeedback::is_color_slot("shape.fillColor"));
    assert!(ToolbarColorFeedback::is_color_slot("shape.outlineColor"));
    assert!(ToolbarColorFeedback::is_color_slot("design.pageColor"));
    assert!(!ToolbarColorFeedback::is_color_slot("text.bold"));
}

#[test]
fn toolbar_color_parsing_and_contrast() {
    use super::{
        contrast_foreground_for_rgb, highlight_color_to_rgb, highlight_name_to_rgb,
        parse_color_param_to_rgb, rgb_hex_str_to_u24,
    };
    use rocx_layout::HighlightColor;
    use serde_json::json;

    assert_eq!(rgb_hex_str_to_u24("#FF00AA"), Some(0xFF00AA));
    assert_eq!(rgb_hex_str_to_u24("1f4e79"), Some(0x1F4E79));
    assert_eq!(rgb_hex_str_to_u24("auto"), None);
    assert_eq!(rgb_hex_str_to_u24("none"), None);
    assert_eq!(rgb_hex_str_to_u24("clear"), None);
    assert_eq!(rgb_hex_str_to_u24("nothex"), None);

    assert_eq!(highlight_color_to_rgb(HighlightColor::None), None);
    assert_eq!(
        highlight_color_to_rgb(HighlightColor::Yellow),
        Some(0xFFFF00)
    );
    assert_eq!(highlight_name_to_rgb("yellow"), Some(0xFFFF00));
    assert_eq!(highlight_name_to_rgb("darkBlue"), Some(0x000080));
    assert_eq!(highlight_name_to_rgb("none"), None);

    assert_eq!(
        parse_color_param_to_rgb("text.color", &json!("C00000")),
        Some(0xC00000)
    );
    assert_eq!(
        parse_color_param_to_rgb("text.color", &json!({ "color": "#112233" })),
        Some(0x112233)
    );
    assert_eq!(
        parse_color_param_to_rgb("text.highlight", &json!("cyan")),
        Some(0x00FFFF)
    );
    assert_eq!(
        parse_color_param_to_rgb("paragraph.shading", &json!("clear")),
        None
    );

    let dark_bg_fg: gpui_kit::Hsla = gpui_kit::rgb(0xFFFFFF).into();
    let light_bg_fg: gpui_kit::Hsla = gpui_kit::rgb(0x111827).into();
    assert_eq!(contrast_foreground_for_rgb(0x000000), dark_bg_fg);
    assert_eq!(contrast_foreground_for_rgb(0x1F4E79), dark_bg_fg);
    assert_eq!(contrast_foreground_for_rgb(0xFFFFFF), light_bg_fg);
    assert_eq!(contrast_foreground_for_rgb(0xFFFF00), light_bg_fg);
}

#[test]
fn toolbar_color_feedback_lifecycle() {
    use super::{CaretColorSignature, ToolbarColorFeedback};
    use rocx_contracts::NodeId;
    use rocx_recovery::DocumentId;
    use rocx_store::StoryScope;
    use serde_json::json;

    let mut fb = ToolbarColorFeedback::default();
    let doc_id = DocumentId::new("doc-color-fb").unwrap();
    let sig1 = CaretColorSignature {
        doc_id: doc_id.clone(),
        story: StoryScope::Body,
        anchor_paragraph_id: NodeId(1),
        anchor_utf16_offset: 0,
        focus_paragraph_id: NodeId(1),
        focus_utf16_offset: 0,
        is_collapsed: true,
    };
    fb.sync_from_caret(sig1.clone(), Some(0x111111), None, None);
    assert_eq!(fb.active_color("text.color"), Some(0x111111));

    // User picks red while caret stays stationary -> stays visible across repeated sync.
    fb.record_user_pick("text.color", &json!("FF0000"));
    fb.sync_from_caret(sig1, Some(0x111111), None, None);
    assert_eq!(fb.active_color("text.color"), Some(0xFF0000));
    assert_eq!(fb.last_payload("text.color"), Some(&json!("FF0000")));

    // Non-color slot is ignored.
    fb.record_user_pick("text.bold", &json!(true));
    assert_eq!(fb.active_color("text.bold"), None);

    // Moving caret to a new location overrides caret-driven slots.
    let sig2 = CaretColorSignature {
        doc_id,
        story: StoryScope::Body,
        anchor_paragraph_id: NodeId(1),
        anchor_utf16_offset: 5,
        focus_paragraph_id: NodeId(1),
        focus_utf16_offset: 5,
        is_collapsed: true,
    };
    fb.sync_from_caret(sig2, Some(0x0000FF), Some(0xFFFF00), Some(0xD9E1F2));
    assert_eq!(fb.active_color("text.color"), Some(0x0000FF));
    assert_eq!(fb.active_color("text.highlight"), Some(0xFFFF00));
    assert_eq!(fb.active_color("paragraph.shading"), Some(0xD9E1F2));

    // Clearing removes color + payload feedback (e.g. document switch).
    fb.record_user_pick("text.highlight", &json!("none"));
    assert_eq!(fb.active_color("text.highlight"), None);
    assert_eq!(fb.last_payload("text.highlight"), None);

    fb.clear();
    assert_eq!(fb.active_color("text.color"), None);
    assert_eq!(fb.active_color("paragraph.shading"), None);
    assert_eq!(fb.last_payload("text.color"), None);
}

#[test]
fn save_word_count_method_default_handles_global_and_workspace_scopes() {
    use std::sync::{Arc, Mutex};

    use rocx_app_core::edition::EditionHooks;
    use rocx_contracts::WordCountMethod;
    use serde_json::{Map, Value, json};

    use super::{ActiveWorkspaceState, WordCountDefaultOrigin, WordCountDefaultScope};

    #[derive(Default)]
    struct MockWorkspaceHooks {
        persisted: Mutex<Vec<Map<String, Value>>>,
        resets: Mutex<usize>,
    }

    impl EditionHooks for MockWorkspaceHooks {
        fn persist_workspace_settings(
            &self,
            _profile: &ProfilePaths,
            _workspace_path: &std::path::Path,
            settings_overrides: &Map<String, Value>,
            _document_library: Option<&Value>,
        ) -> Result<(), String> {
            self.persisted
                .lock()
                .expect("lock")
                .push(settings_overrides.clone());
            Ok(())
        }

        fn reset_workspace_settings(
            &self,
            _profile: &ProfilePaths,
            _workspace_path: &std::path::Path,
        ) -> Result<(), String> {
            *self.resets.lock().expect("lock") += 1;
            Ok(())
        }
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-state-wc-scope-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    // Outside a workspace: origin is Global, workspace save fails, global save writes settings.json.
    assert_eq!(
        state.word_count_default_origin(),
        WordCountDefaultOrigin::Global
    );
    assert!(
        state
            .save_word_count_method_default(
                WordCountMethod::MicrosoftWord,
                WordCountDefaultScope::Workspace,
            )
            .is_err()
    );
    state
        .save_word_count_method_default(
            WordCountMethod::MicrosoftWord,
            WordCountDefaultScope::Global,
        )
        .expect("save global");
    assert_eq!(
        state.session.word_count_method(),
        WordCountMethod::MicrosoftWord
    );
    assert_eq!(
        crate::profile::DesktopSettings::load(&profile.settings_path())
            .unwrap()
            .word_count_method,
        WordCountMethod::MicrosoftWord
    );

    // Attach an active workspace and test workspace-scoped override + pinning.
    let hooks = Arc::new(MockWorkspaceHooks::default());
    state.edition_hooks = Arc::clone(&hooks) as Arc<dyn EditionHooks>;
    let global_baseline = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    state = state.with_active_workspace(ActiveWorkspaceState {
        path: root.join("client.workspace"),
        id: "ws-1".to_owned(),
        display_name: "Client A".to_owned(),
        thumbnails_dir: root.join("thumbs"),
        global_baseline,
        current_overrides: Map::new(),
    });
    assert_eq!(
        state.word_count_default_origin(),
        WordCountDefaultOrigin::WorkspaceInherited
    );

    // Saving for workspace updates session and .workspace overrides without altering global settings.json.
    state
        .save_word_count_method_default(
            WordCountMethod::LibreOfficeWriter,
            WordCountDefaultScope::Workspace,
        )
        .expect("save workspace override");
    assert_eq!(
        state.word_count_default_origin(),
        WordCountDefaultOrigin::WorkspaceOverride
    );
    assert_eq!(
        state.session.word_count_method(),
        WordCountMethod::LibreOfficeWriter
    );
    assert_eq!(
        crate::profile::DesktopSettings::load(&profile.settings_path())
            .unwrap()
            .word_count_method,
        WordCountMethod::MicrosoftWord
    );
    assert_eq!(
        hooks
            .persisted
            .lock()
            .unwrap()
            .last()
            .and_then(|m| m.get("word_count_method")),
        Some(&json!("libreOfficeWriter"))
    );

    // Concurrent unrelated edit to global settings.json must be preserved when saving Global from workspace.
    let mut concurrent_global =
        crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    concurrent_global.dark_canvas = true;
    concurrent_global.save(&profile.settings_path()).unwrap();

    state
        .save_word_count_method_default(
            WordCountMethod::AlphabeticOnly,
            WordCountDefaultScope::Global,
        )
        .expect("save global from workspace");
    let after_global = crate::profile::DesktopSettings::load(&profile.settings_path()).unwrap();
    assert_eq!(
        after_global.word_count_method,
        WordCountMethod::AlphabeticOnly
    );
    assert!(after_global.dark_canvas);
    assert_eq!(
        state.word_count_default_origin(),
        WordCountDefaultOrigin::WorkspaceInherited
    );
    assert_eq!(
        state.word_count_global_default(),
        WordCountMethod::AlphabeticOnly
    );
    assert_eq!(
        state.session.word_count_method(),
        WordCountMethod::AlphabeticOnly
    );
    assert!(
        !hooks
            .persisted
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .contains_key("word_count_method")
    );

    // Pinning the same method as global in workspace creates an explicit WorkspaceOverride,
    // and Reset to Global restores baseline and clears overrides.
    state
        .save_word_count_method_default(
            WordCountMethod::AlphabeticOnly,
            WordCountDefaultScope::Workspace,
        )
        .expect("pin workspace method");
    assert_eq!(
        state.word_count_default_origin(),
        WordCountDefaultOrigin::WorkspaceOverride
    );
    state
        .save_word_count_method_default(
            WordCountMethod::Whitespace,
            WordCountDefaultScope::Workspace,
        )
        .expect("override workspace method");
    assert_eq!(
        state.session.word_count_method(),
        WordCountMethod::Whitespace
    );

    state.reset_active_workspace_overrides().expect("reset ws");
    assert_eq!(
        state.word_count_default_origin(),
        WordCountDefaultOrigin::WorkspaceInherited
    );
    assert_eq!(
        state.session.word_count_method(),
        WordCountMethod::AlphabeticOnly
    );

    let _ = std::fs::remove_dir_all(&root);
}
