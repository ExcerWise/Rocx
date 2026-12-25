use super::*;

#[test]
fn dialog_f1_help_and_shortcut_bypass_work_for_all_dialogs() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_i18n::Locale;

    assert!(super::super::is_bare_f1_keystroke(
        &Keystroke::parse("f1").expect("f1")
    ));
    assert!(!super::super::is_bare_f1_keystroke(&Keystroke {
        key: "f1".into(),
        key_char: None,
        modifiers: Modifiers {
            shift: true,
            ..Default::default()
        },
    }));
    assert!(super::super::should_bypass_dialog_shortcuts(
        ActiveDialog::Settings,
        true
    ));
    assert!(!super::super::should_bypass_dialog_shortcuts(
        ActiveDialog::Settings,
        false
    ));
    assert!(!super::super::should_bypass_dialog_shortcuts(
        ActiveDialog::About,
        true
    ));
    for dlg in [
        ActiveDialog::About,
        ActiveDialog::GoTo,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::PasteSpecial,
        ActiveDialog::InsertTable,
        ActiveDialog::ColorPicker,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
    ] {
        assert!(
            crate::ui::help::dialog_help_url(dlg, Locale::En).is_some(),
            "expected help URL for {dlg:?}"
        );
    }
}

#[test]
fn issue5_and_issue7_doc_properties_and_settings_widths_prevent_overlap() {
    assert!(super::super::dialog_width_for_kind(&ActiveDialog::DocumentProperties) >= 640.0);
    assert!(super::super::dialog_width_for_kind(&ActiveDialog::Settings) >= 760.0);
}

#[test]
fn issue8_tabbed_dialogs_pin_fixed_panel_heights() {
    for dlg in [
        ActiveDialog::Settings,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::TableProperties,
        ActiveDialog::Font,
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::ShapeResize,
        ActiveDialog::InsertMediaOle,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::FindReplace { replace: true },
        ActiveDialog::InsertBarcode,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::Watermark,
    ] {
        let h = super::super::tabbed_dialog_panel_height_px(dlg);
        assert!(
            matches!(h, Some(v) if v >= 200.0),
            "{dlg:?} must pin a fixed tab panel height"
        );
        let panel_h = h.unwrap();
        let win_h = super::super::dialog_default_height_for_kind(&dlg);
        assert!(
            win_h >= panel_h + super::super::tabbed_dialog_chrome_height_px(dlg),
            "{dlg:?} window height ({win_h}) must fit largest panel ({panel_h}) plus chrome"
        );
    }
    assert_eq!(
        super::super::tabbed_dialog_panel_height_px(ActiveDialog::FindReplace { replace: false }),
        super::super::tabbed_dialog_panel_height_px(ActiveDialog::FindReplace { replace: true })
    );
    assert_eq!(
        super::super::tabbed_dialog_panel_height_px(ActiveDialog::ImageProperties),
        super::super::tabbed_dialog_panel_height_px(ActiveDialog::ImageCrop)
    );
    assert_eq!(
        super::super::tabbed_dialog_panel_height_px(ActiveDialog::About),
        None
    );
}

#[test]
fn dialog_resizability_defaults_to_false_with_explicit_exceptions() {
    let all_dialogs = [
        ActiveDialog::Font,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::BordersAndShading,
        ActiveDialog::PageSetup,
        ActiveDialog::TableProperties,
        ActiveDialog::SplitCell,
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::Hyperlink,
        ActiveDialog::Bookmark,
        ActiveDialog::Equation,
        ActiveDialog::Watermark,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::FindReplace { replace: true },
        ActiveDialog::WordCount,
        ActiveDialog::NewStyle,
        ActiveDialog::ModifyStyle,
        ActiveDialog::ManageStyles,
        ActiveDialog::TableStyle,
        ActiveDialog::Spelling,
        ActiveDialog::Language,
        ActiveDialog::Print,
        ActiveDialog::About,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::UnsavedChangesPrompt,
        ActiveDialog::CompareDocuments,
        ActiveDialog::SaveNamedVersion,
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::PasteSpecial,
        ActiveDialog::PageBorders,
        ActiveDialog::ProtectDocument,
        ActiveDialog::Settings,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::DocumentProperties,
        ActiveDialog::InsertTable,
        ActiveDialog::DropCap,
        ActiveDialog::LineNumbers,
        ActiveDialog::TableFormula,
        ActiveDialog::TableSort,
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        ActiveDialog::MultilevelList,
        ActiveDialog::Caption,
        ActiveDialog::TableOfFigures,
        ActiveDialog::CrossReference,
        ActiveDialog::MarkIndexEntry,
        ActiveDialog::InsertIndex,
        ActiveDialog::ManageSources,
        ActiveDialog::InsertCitation,
        ActiveDialog::MasterDocument,
        ActiveDialog::MasterApplyTemplate,
        ActiveDialog::ConvertToMasterPrompt,
        ActiveDialog::ConvertToMasterDocument,
        ActiveDialog::MultiOpenPrompt,
        ActiveDialog::MarkTocEntry,
        ActiveDialog::CompressImage,
        ActiveDialog::InsertShape,
        ActiveDialog::ShapeProperties,
        ActiveDialog::ShapeResize,
        ActiveDialog::SmartArt,
        ActiveDialog::InsertBarcode,
        ActiveDialog::InsertMediaOle,
        ActiveDialog::ContentControl,
        ActiveDialog::Thesaurus,
        ActiveDialog::Hyphenation,
        ActiveDialog::MergeDocuments,
        ActiveDialog::PrivacyInspector,
        ActiveDialog::Redaction,
        ActiveDialog::ExportLossPrompt,
        ActiveDialog::ColorPicker,
        ActiveDialog::BatchExport,
        ActiveDialog::ImportNotices,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
        ActiveDialog::UpdateCheck,
    ];
    for dlg in all_dialogs {
        let expected = matches!(dlg, ActiveDialog::Print | ActiveDialog::ImportNotices);
        assert_eq!(
            super::super::dialog_is_resizable(&dlg),
            expected,
            "unexpected resizability for {dlg:?}"
        );
        let h = super::super::dialog_default_height_for_kind(&dlg);
        assert!(
            (220.0..=720.0).contains(&h),
            "{dlg:?} height ({h}) must be within non-clipping dialog bounds"
        );
    }
}

#[test]
fn issue11_batch_export_slot_routes_to_dialog_and_validates_state() {
    assert_eq!(
        crate::chrome_router::dialog_for_slot("file.exportMulti"),
        Some(ActiveDialog::BatchExport)
    );
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    assert!(super::super::dialog_width_for_kind(&ActiveDialog::BatchExport) >= 540.0);
    let title = super::super::dialog_title_for_kind(&ActiveDialog::BatchExport, cat);
    assert!(!title.is_empty() && !title.starts_with("??"));

    let mut st = super::super::shell_dialogs::BatchExportDialogState::default();
    assert!(st.is_selected("pdf"));
    st.clear_all();
    assert!(st.validate(cat).is_err());
    st.select_all();
    st.output_dir = String::new();
    assert!(st.validate(cat).is_err());

    let tmp = std::env::temp_dir().join(format!(
        "rocx-issue11-dlg-state-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp).unwrap();
    st.output_dir = tmp.to_string_lossy().into_owned();
    let (dir, fmts) = st.validate(cat).expect("valid batch export state");
    assert_eq!(dir, tmp);
    assert_eq!(fmts.len(), crate::native_io::BATCH_EXPORT_FORMATS.len());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn issue9_qat_customizable_slots_all_resolve_icons() {
    for slot_id in rocx_commands::QAT_CUSTOMIZABLE_SLOTS {
        let icon = crate::ui::slot_widgets::slot_icon(slot_id);
        assert!(
            !matches!(icon, gpui_kit::assets::IconName::SlidersHorizontal),
            "QAT slot `{slot_id}` fell back to generic SlidersHorizontal icon"
        );
    }
}

#[test]
fn issue13_paste_special_use_as_default_persists_when_checked() {
    let legacy: crate::profile::DesktopSettings =
        serde_json::from_str("{}").expect("legacy settings deserialize");
    assert_eq!(
        legacy.default_paste_mode,
        crate::profile::DefaultPasteMode::KeepSourceFormatting
    );

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-issue13-paste-def-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Hello" }),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.selectAll").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.copy").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();

    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::super::DialogHost::default();
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special = super::super::formatting_dialogs::PasteSpecialDialogState {
        mode: super::super::formatting_dialogs::PasteSpecialMode::PlainText,
        use_as_default: false,
        validation_error: None,
    };
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    assert_eq!(
        state.settings.default_paste_mode,
        crate::profile::DefaultPasteMode::KeepSourceFormatting
    );

    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special = super::super::formatting_dialogs::PasteSpecialDialogState {
        mode: super::super::formatting_dialogs::PasteSpecialMode::MergeFormatting,
        use_as_default: true,
        validation_error: None,
    };
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    assert_eq!(
        state.settings.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    let reloaded = profile.ensure_initialized().expect("reload settings");
    assert_eq!(
        reloaded.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn paste_special_preselects_mode_and_checks_use_as_default_when_previously_saved() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-paste-special-preselect-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Hello" }),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.selectAll").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.copy").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();

    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::super::DialogHost::default();

    // 1. Fresh settings: defaults to KeepSource and use_as_default = false.
    super::super::prepare_paste_special_state_on_open(&mut host, &state.settings);
    assert_eq!(
        host.paste_special.mode,
        super::super::formatting_dialogs::PasteSpecialMode::KeepSource
    );
    assert!(!host.paste_special.use_as_default);

    // 2. User picks PlainText without checking use_as_default and confirms.
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special.mode = super::super::formatting_dialogs::PasteSpecialMode::PlainText;
    host.paste_special.use_as_default = false;
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    assert_eq!(
        state.settings.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::KeepTextOnly)
    );
    assert!(!state.settings.has_custom_default_paste_mode);
    assert_eq!(
        state.settings.default_paste_mode,
        crate::profile::DefaultPasteMode::KeepSourceFormatting
    );

    let reloaded = profile
        .ensure_initialized()
        .expect("reload after non-default");
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::KeepTextOnly)
    );
    assert!(!reloaded.has_custom_default_paste_mode);
    super::super::prepare_paste_special_state_on_open(&mut host, &reloaded);
    assert_eq!(
        host.paste_special.mode,
        super::super::formatting_dialogs::PasteSpecialMode::PlainText
    );
    assert!(!host.paste_special.use_as_default);

    // 3. User picks MergeFormatting with use_as_default checked and confirms.
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special.mode = super::super::formatting_dialogs::PasteSpecialMode::MergeFormatting;
    host.paste_special.use_as_default = true;
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    let reloaded = profile.ensure_initialized().expect("reload after default");
    assert_eq!(
        reloaded.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::MergeFormatting)
    );
    assert!(reloaded.has_custom_default_paste_mode);

    super::super::prepare_paste_special_state_on_open(&mut host, &reloaded);
    assert_eq!(
        host.paste_special.mode,
        super::super::formatting_dialogs::PasteSpecialMode::MergeFormatting
    );
    assert!(host.paste_special.use_as_default);

    // 4. User unchecks use_as_default and confirms KeepSource -> clears has_custom_default_paste_mode
    //    and remembers KeepSource while preserving MergeFormatting as default_paste_mode.
    state.chrome.active_dialog = ActiveDialog::PasteSpecial;
    host.mounted_dialog = ActiveDialog::PasteSpecial;
    host.paste_special.mode = super::super::formatting_dialogs::PasteSpecialMode::KeepSource;
    host.paste_special.use_as_default = false;
    assert!(super::super::confirm_dialog_state_transition(
        &mut state,
        &mut host,
        ActiveDialog::PasteSpecial
    ));
    let reloaded = profile.ensure_initialized().expect("reload after uncheck");
    assert_eq!(
        reloaded.default_paste_mode,
        crate::profile::DefaultPasteMode::MergeFormatting
    );
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(crate::profile::DefaultPasteMode::KeepSourceFormatting)
    );
    assert!(!reloaded.has_custom_default_paste_mode);

    super::super::prepare_paste_special_state_on_open(&mut host, &reloaded);
    assert_eq!(
        host.paste_special.mode,
        super::super::formatting_dialogs::PasteSpecialMode::KeepSource
    );
    assert!(!host.paste_special.use_as_default);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dialog_persistence_keys_and_width_budgets_cover_chrome_and_scrollbar_gutter() {
    let mut keys = std::collections::BTreeSet::new();
    let all_dialogs = [
        ActiveDialog::Font,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::BordersAndShading,
        ActiveDialog::PageSetup,
        ActiveDialog::TableProperties,
        ActiveDialog::SplitCell,
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::Hyperlink,
        ActiveDialog::Bookmark,
        ActiveDialog::Equation,
        ActiveDialog::Watermark,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::WordCount,
        ActiveDialog::NewStyle,
        ActiveDialog::ModifyStyle,
        ActiveDialog::ManageStyles,
        ActiveDialog::TableStyle,
        ActiveDialog::Spelling,
        ActiveDialog::Language,
        ActiveDialog::Print,
        ActiveDialog::About,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::UnsavedChangesPrompt,
        ActiveDialog::CompareDocuments,
        ActiveDialog::SaveNamedVersion,
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::PasteSpecial,
        ActiveDialog::PageBorders,
        ActiveDialog::ProtectDocument,
        ActiveDialog::Settings,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::DocumentProperties,
        ActiveDialog::InsertTable,
        ActiveDialog::DropCap,
        ActiveDialog::LineNumbers,
        ActiveDialog::TableFormula,
        ActiveDialog::TableSort,
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        ActiveDialog::MultilevelList,
        ActiveDialog::Caption,
        ActiveDialog::TableOfFigures,
        ActiveDialog::CrossReference,
        ActiveDialog::MarkIndexEntry,
        ActiveDialog::InsertIndex,
        ActiveDialog::ManageSources,
        ActiveDialog::InsertCitation,
        ActiveDialog::MasterDocument,
        ActiveDialog::MasterApplyTemplate,
        ActiveDialog::ConvertToMasterPrompt,
        ActiveDialog::ConvertToMasterDocument,
        ActiveDialog::MultiOpenPrompt,
        ActiveDialog::MarkTocEntry,
        ActiveDialog::CompressImage,
        ActiveDialog::InsertShape,
        ActiveDialog::ShapeProperties,
        ActiveDialog::ShapeResize,
        ActiveDialog::SmartArt,
        ActiveDialog::InsertBarcode,
        ActiveDialog::InsertMediaOle,
        ActiveDialog::ContentControl,
        ActiveDialog::Thesaurus,
        ActiveDialog::Hyphenation,
        ActiveDialog::MergeDocuments,
        ActiveDialog::PrivacyInspector,
        ActiveDialog::Redaction,
        ActiveDialog::ExportLossPrompt,
        ActiveDialog::ColorPicker,
        ActiveDialog::BatchExport,
        ActiveDialog::ImportNotices,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::LanguagesOverview,
        ActiveDialog::UpdateCheck,
    ];
    for dlg in all_dialogs {
        let key = super::super::dialog_persistence_key(&dlg);
        assert!(
            !key.is_empty() && key != "none" && keys.insert(key),
            "duplicate or invalid persistence key `{key}` for {dlg:?}"
        );
        let w = super::super::dialog_width_for_kind(&dlg);
        assert!(
            w >= 500.0,
            "{dlg:?} width ({w}) must fit controls + 40px padding + {}px scrollbar gutter",
            super::super::DIALOG_SCROLLBAR_GUTTER_PX
        );
    }
}

#[test]
fn normalize_hex_or_auto_accepts_hash_prefixed_and_shorthand_hex() {
    let cat = catalog(Locale::En);
    assert_eq!(
        super::super::normalize_hex_or_auto("#ff00aa", true, cat).unwrap(),
        Some("FF00AA".to_owned())
    );
    assert_eq!(
        super::super::normalize_hex_or_auto("#f0a", true, cat).unwrap(),
        Some("FF00AA".to_owned())
    );
    assert_eq!(
        super::super::normalize_hex_or_auto("auto", true, cat).unwrap(),
        None
    );
    assert!(super::super::normalize_hex_or_auto("#12", false, cat).is_err());
}

#[test]
fn confirm_insert_shape_records_recent_shape_template() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-recent-shape-{nanos}"));
    let profile = crate::profile::ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut host = super::super::DialogHost::default();
    host.insert_shape.template_id = "line_arrow".to_owned();
    super::super::apply_confirmed_dialog_state_core(
        &mut state,
        &mut host,
        ActiveDialog::InsertShape,
    );
    assert_eq!(state.settings.recent_shapes, vec!["line_arrow".to_owned()]);
    let reloaded = profile.ensure_initialized().expect("reload settings");
    assert_eq!(reloaded.recent_shapes, vec!["line_arrow".to_owned()]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dialog_host_deferred_mount_tracks_generation_and_deduplicates_syncs() {
    let mut host = super::super::DialogHost::default();
    assert!(!host.should_mount_dialog(ActiveDialog::None));
    assert!(host.should_mount_dialog(ActiveDialog::Paragraph));

    let gen1 = host.begin_dialog_mount(ActiveDialog::Paragraph);
    assert!(
        !host.should_mount_dialog(ActiveDialog::Paragraph),
        "repeated sync while Paragraph mount is pending must be deduplicated"
    );
    assert!(host.is_pending_mount_current(ActiveDialog::Paragraph, gen1));
    assert!(host.should_mount_dialog(ActiveDialog::PageSetup));

    let gen2 = host.begin_dialog_mount(ActiveDialog::PageSetup);
    assert_ne!(gen1, gen2);
    assert!(!host.is_pending_mount_current(ActiveDialog::Paragraph, gen1));
    assert!(!host.fail_dialog_mount(ActiveDialog::Paragraph, gen1));
    assert!(host.is_pending_mount_current(ActiveDialog::PageSetup, gen2));

    host.mounted_dialog = ActiveDialog::PageSetup;
    assert!(host.fail_dialog_mount(ActiveDialog::PageSetup, gen2));
    assert_eq!(host.mounted_dialog, ActiveDialog::None);
    assert_eq!(host.pending_dialog_mount, None);

    let gen3 = host.begin_dialog_mount(ActiveDialog::Font);
    host.cancel_pending_dialog_mount();
    assert!(!host.is_pending_mount_current(ActiveDialog::Font, gen3));
    assert!(host.should_mount_dialog(ActiveDialog::Font));
}

fn assert_modeless_and_modal_edition_slots_isolated(host: &mut super::super::DialogHost) {
    use crate::launcher::{
        EditionActionCategory, EditionActionDescriptor, EditionActionResultItem,
    };

    use super::super::EditionActionSlot;

    let make_desc = |id: &str, label: &str| EditionActionDescriptor {
        id: id.to_owned(),
        label: label.to_owned(),
        description: String::new(),
        category: EditionActionCategory::Governance,
        submit_label: "Run".to_owned(),
        fields: Vec::new(),
    };
    let modeless = host.edition_action_state_mut(EditionActionSlot::Modeless);
    modeless.open(make_desc("pro.quality.inspect", "Quality Inspector"));
    modeless.result_items = vec![EditionActionResultItem {
        id: "q-1".to_owned(),
        badge: "WARNING".to_owned(),
        tone: "warning".to_owned(),
        category: Some("style".to_owned()),
        category_label: Some("Styles".to_owned()),
        title: "style.heading-level".to_owned(),
        location: "Body · Paragraph 1".to_owned(),
        message: "Skipped heading".to_owned(),
        evidence: None,
        actions: Vec::new(),
    }];
    modeless.toggle_result_category("style");
    modeless.select_result_item("q-1");

    host.edition_action_state_mut(EditionActionSlot::Modal)
        .open(make_desc("pro.other", "Other Action"));

    let modeless_ref = host.edition_action_state(EditionActionSlot::Modeless);
    assert_eq!(
        modeless_ref.action.as_ref().map(|a| a.id.as_str()),
        Some("pro.quality.inspect")
    );
    assert_eq!(modeless_ref.result_items.len(), 1);
    assert_eq!(
        modeless_ref.selected_result_category.as_deref(),
        Some("style")
    );
    assert_eq!(modeless_ref.selected_result_id.as_deref(), Some("q-1"));

    let modal_ref = host.edition_action_state(EditionActionSlot::Modal);
    assert_eq!(
        modal_ref.action.as_ref().map(|a| a.id.as_str()),
        Some("pro.other")
    );
    assert!(modal_ref.result_items.is_empty());
}

#[test]
fn dialog_host_modeless_edition_lifecycle_and_modal_isolation() {
    use super::super::DialogHost;

    let mut host = DialogHost::default();
    assert!(host.should_mount_modeless_edition());
    host.mark_restore_modeless_edition_on_modal_close();
    assert!(!host.take_restore_modeless_edition_on_modal_close());

    let modeless_gen = host.begin_modeless_edition_mount();
    assert!(!host.should_mount_modeless_edition());
    assert!(host.is_pending_modeless_edition_mount_current(modeless_gen));

    // Marking restore while modeless mount is pending records restoration.
    host.mark_restore_modeless_edition_on_modal_close();
    assert!(host.restore_modeless_edition_on_modal_close);

    // Modal dialog mount/fail/cancel operations must never disturb the modeless slot.
    let modal_gen = host.begin_dialog_mount(ActiveDialog::PageSetup);
    assert!(host.is_pending_mount_current(ActiveDialog::PageSetup, modal_gen));
    assert!(host.is_pending_modeless_edition_mount_current(modeless_gen));
    assert!(host.fail_dialog_mount(ActiveDialog::PageSetup, modal_gen));
    assert!(host.is_pending_modeless_edition_mount_current(modeless_gen));
    let modal_gen2 = host.begin_dialog_mount(ActiveDialog::PrivacyInspector);
    host.cancel_pending_dialog_mount();
    assert!(!host.is_pending_mount_current(ActiveDialog::PrivacyInspector, modal_gen2));
    assert!(host.is_pending_modeless_edition_mount_current(modeless_gen));

    // Stale generation cannot fail or overwrite the current modeless mount.
    assert!(!host.fail_modeless_edition_mount(modeless_gen.wrapping_sub(1)));
    assert!(host.is_pending_modeless_edition_mount_current(modeless_gen));

    assert_modeless_and_modal_edition_slots_isolated(&mut host);

    // take consumes once; clear resets explicitly.
    assert!(host.take_restore_modeless_edition_on_modal_close());
    assert!(!host.take_restore_modeless_edition_on_modal_close());
    host.mark_restore_modeless_edition_on_modal_close();
    host.clear_restore_modeless_edition_on_modal_close();
    assert!(!host.restore_modeless_edition_on_modal_close);

    // Canceling or failing modeless mount restores eligibility and invalidates the generation.
    host.cancel_pending_modeless_edition_mount();
    assert!(!host.is_pending_modeless_edition_mount_current(modeless_gen));
    assert!(host.should_mount_modeless_edition());

    let modeless_gen2 = host.begin_modeless_edition_mount();
    assert!(host.fail_modeless_edition_mount(modeless_gen2));
    assert!(host.should_mount_modeless_edition());
}

#[test]
fn dialog_host_suppress_workspace_reactivation_only_arms_for_open_dialogs_and_clears_once() {
    let mut host = super::super::DialogHost::default();
    assert!(!host.suppress_workspace_reactivation_if_dialog_open());
    assert!(!host.take_suppress_workspace_reactivation());

    for dialog in [ActiveDialog::CompareDocuments, ActiveDialog::MergeDocuments] {
        host.mounted_dialog = dialog;
        assert!(host.suppress_workspace_reactivation_if_dialog_open());
        assert!(host.take_suppress_workspace_reactivation());
        assert!(!host.take_suppress_workspace_reactivation());
    }

    host.mounted_dialog = ActiveDialog::CompareDocuments;
    assert!(host.suppress_workspace_reactivation_if_dialog_open());
    let _ = host.begin_dialog_mount(ActiveDialog::Font);
    assert!(!host.take_suppress_workspace_reactivation());
}

#[test]
fn dialog_alignment_icons_match_toolbar_slot_icons() {
    use gpui_kit::assets::IconName;

    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        super::super::horizontal_align_icon("left"),
        slot_icon("paragraph.alignLeft")
    );
    assert_eq!(
        super::super::horizontal_align_icon("center"),
        slot_icon("paragraph.alignCenter")
    );
    assert_eq!(
        super::super::horizontal_align_icon("right"),
        slot_icon("paragraph.alignRight")
    );
    assert_eq!(
        super::super::horizontal_align_icon("both"),
        slot_icon("paragraph.alignJustify")
    );
    assert_eq!(
        super::super::horizontal_align_icon("decimal"),
        IconName::Hash
    );
    assert_eq!(
        super::super::horizontal_align_icon("bar"),
        IconName::SeparatorVertical
    );

    assert_eq!(
        super::super::vertical_align_icon("top"),
        IconName::AlignVerticalJustifyStart
    );
    assert_eq!(
        super::super::vertical_align_icon("center"),
        slot_icon("table.cellAlign")
    );
    assert_eq!(
        super::super::vertical_align_icon("middle"),
        slot_icon("table.cellAlign")
    );
    assert_eq!(
        super::super::vertical_align_icon("bottom"),
        IconName::AlignVerticalJustifyEnd
    );
    assert_eq!(
        super::super::vertical_align_icon("both"),
        IconName::AlignVerticalSpaceBetween
    );
    assert_eq!(
        super::super::vertical_align_icon("justify"),
        IconName::AlignVerticalSpaceBetween
    );
}

#[test]
fn color_picker_window_uses_two_column_dimensions_and_is_non_resizable() {
    assert_eq!(
        super::super::dialog_width_for_kind(&ActiveDialog::ColorPicker),
        super::super::color_picker::COLOR_PICKER_DIALOG_WIDTH_PX
    );
    assert_eq!(
        super::super::dialog_default_height_for_kind(&ActiveDialog::ColorPicker),
        super::super::color_picker::COLOR_PICKER_DIALOG_HEIGHT_PX
    );
    assert!(!super::super::dialog_is_resizable(
        &ActiveDialog::ColorPicker
    ));
}

#[test]
fn audit_fit_dialog_widths_and_heights_cover_controls_without_clipping() {
    for (kind, min_height) in [
        (ActiveDialog::ContentControl, 720.0),
        (ActiveDialog::PageSetup, 720.0),
        (ActiveDialog::Equation, 720.0),
        (ActiveDialog::MultilevelList, 700.0),
        (ActiveDialog::InsertTable, 600.0),
        (ActiveDialog::CompressImage, 620.0),
        (ActiveDialog::LineNumbers, 575.0),
        (ActiveDialog::BordersAndShading, 500.0),
        (ActiveDialog::InsertCitation, 490.0),
        (ActiveDialog::About, 370.0),
    ] {
        assert!(super::super::dialog_default_height_for_kind(&kind) >= min_height);
    }

    for (kind, min_width) in [
        (ActiveDialog::ManageSources, 920.0),
        (ActiveDialog::Paragraph, 800.0),
        (ActiveDialog::TableProperties, 800.0),
        (ActiveDialog::PageSetup, 710.0),
        (ActiveDialog::Hyphenation, 700.0),
        (ActiveDialog::Thesaurus, 680.0),
        (ActiveDialog::ImageProperties, 680.0),
        (ActiveDialog::CompressImage, 640.0),
        (ActiveDialog::InsertTable, 630.0),
        (ActiveDialog::DropCap, 630.0),
        (ActiveDialog::LineNumbers, 630.0),
        (ActiveDialog::MarkTocEntry, 630.0),
    ] {
        assert!(super::super::dialog_width_for_kind(&kind) >= min_width);
    }

    assert!(
        super::super::tabbed_dialog_chrome_height_px(ActiveDialog::InsertMediaOle) >= 220.0,
        "InsertMediaOle must budget chrome height for bottom security notice"
    );
    assert!(super::super::tabbed_dialog_panel_height_px(ActiveDialog::Settings) >= Some(590.0));
    assert!(
        super::super::tabbed_dialog_panel_height_px(ActiveDialog::TableProperties) >= Some(510.0)
    );
}

#[test]
fn dropdown_selector_selected_option_label_handles_match_fallback_and_empty() {
    let empty: Vec<(u8, String)> = Vec::new();
    assert_eq!(super::super::selected_option_label(&empty, &1), "");

    let opts = vec![
        (1u8, "Alpha".to_owned()),
        (2u8, "Beta".to_owned()),
        (3u8, "Gamma".to_owned()),
    ];
    assert_eq!(super::super::selected_option_label(&opts, &2), "Beta");
    assert_eq!(super::super::selected_option_label(&opts, &99), "Alpha");
}

#[test]
fn dropdown_selector_index_label_handles_in_bounds_out_of_bounds_and_empty() {
    let empty: Vec<String> = Vec::new();
    assert_eq!(
        super::super::selected_option_label_by_index(&empty, Some(0)),
        ""
    );
    assert_eq!(
        super::super::selected_option_label_by_index(&empty, None),
        ""
    );

    let labels = vec!["First".to_owned(), "Second".to_owned(), "Third".to_owned()];
    assert_eq!(
        super::super::selected_option_label_by_index(&labels, Some(1)),
        "Second"
    );
    assert_eq!(
        super::super::selected_option_label_by_index(&labels, Some(99)),
        "First"
    );
    assert_eq!(
        super::super::selected_option_label_by_index(&labels, None),
        "First"
    );
}

#[test]
fn dropdown_selector_scroll_cap_and_gutter_activate_above_eight_items() {
    assert_eq!(super::super::dropdown_scroll_max_height(0), None);
    assert_eq!(super::super::dropdown_scroll_max_height(8), None);
    assert_eq!(
        super::super::dropdown_scroll_max_height(9),
        Some(super::super::DROPDOWN_MAX_HEIGHT_PX)
    );
    assert_eq!(super::super::dropdown_item_right_padding(8), 0.0);
    assert_eq!(
        super::super::dropdown_item_right_padding(9),
        super::super::DROPDOWN_SCROLLBAR_GUTTER_PX
    );
    const {
        assert!(super::super::DROPDOWN_SCROLLBAR_GUTTER_PX >= 16.0);
    }
}

#[test]
fn radio_selector_disabled_flags_preserve_per_item_state_and_pad_short_slices() {
    assert_eq!(
        super::super::resolve_disabled_flags(3, &[false, true]),
        vec![false, true, false]
    );
    assert_eq!(
        super::super::resolve_disabled_flags(2, &[true, false, true]),
        vec![true, false]
    );
    assert_eq!(
        super::super::resolve_disabled_flags(3, &[]),
        vec![false, false, false]
    );
}

#[test]
fn radio_selector_narrow_pane_stacks_above_two_options() {
    assert!(super::super::radio_horizontal_for_narrow_pane(0));
    assert!(super::super::radio_horizontal_for_narrow_pane(2));
    assert!(!super::super::radio_horizontal_for_narrow_pane(3));
    assert!(!super::super::radio_horizontal_for_narrow_pane(4));
}
