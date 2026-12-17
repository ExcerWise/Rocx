use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::{ChromeMode, EditorSession, SessionConfig};
use rocx_contracts::{DocumentViewMode, UiThemePreference};
use rocx_i18n::{Locale, catalog};
use rocx_store::{TemplateUpdateOutcome, read_core_properties};

use crate::measurement::MeasurementSystem;
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::DocumentWindowState;

use super::{
    DirectionChoice, DocumentPropertiesDialogState, GoToDialogState, GoToTargetKind,
    InsertSymbolDialogState, SettingsDialogState, SettingsTab, SymbolCategory,
    TableGridPickerState,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rocx-shell-dlg-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn verify_symbol_and_goto_core(cat: &rocx_i18n::Catalog, settings: &DesktopSettings) {
    let mut sym = InsertSymbolDialogState::from_settings(settings);
    assert_eq!(sym.recent_symbols, vec!["§", "€"]);
    sym.search_query = "U+20AC".to_owned();
    let filtered = sym.filtered_entries();
    assert!(!filtered.is_empty(), "U+20AC must match Euro sign");
    assert_eq!(filtered[0].glyph, "€");
    sym.search_query.clear();
    sym.category = SymbolCategory::Common;
    let common = sym.filtered_entries();
    assert!(common.len() > 8);
    sym.selected_glyph = common[0].glyph.to_owned();
    assert!(sym.select_by_arrow(1, 0));
    assert_eq!(sym.selected_glyph, common[8].glyph);
    let sym_cmd = sym.to_command(cat).expect("valid symbol command");
    assert_eq!(sym_cmd.command.as_str(), "insert.symbol");

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut goto = GoToDialogState::from_session(&session);
    goto.target_kind = GoToTargetKind::Page;
    goto.input_text = "+2".to_owned();
    let rel_cmd = goto.build_value_command(cat).expect("relative goto");
    assert_eq!(rel_cmd.command.as_str(), "nav.goTo");
    assert_eq!(rel_cmd.params["value"], "+2");
    goto.input_text = "invalid_num".to_owned();
    assert!(goto.build_value_command(cat).is_err());

    goto.target_kind = GoToTargetKind::Bookmark;
    goto.input_text = "#Intro".to_owned();
    let bm_cmd = goto.build_value_command(cat).expect("bookmark goto");
    assert_eq!(bm_cmd.params["kind"], "bookmark");
    assert_eq!(bm_cmd.params["name"], "Intro");
    assert_eq!(goto.build_step_command(true).params["direction"], "next");
}

fn verify_docprops_settings_and_table_core(cat: &rocx_i18n::Catalog, profile: &ProfilePaths) {
    let mut prop_session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut props = DocumentPropertiesDialogState::from_session(&mut prop_session);
    assert!(props.paragraphs >= 1);
    props.title = "Quarterly Report".to_owned();
    props.author = "Ada Lovelace".to_owned();
    let prop_cmd = props.to_command(cat).expect("valid doc.setProperties");
    assert_eq!(prop_cmd.command.as_str(), "doc.setProperties");
    assert_eq!(prop_cmd.params["title"], "Quarterly Report");
    prop_session
        .execute_command(prop_cmd)
        .expect("commit properties");
    assert_eq!(
        read_core_properties(prop_session.package())
            .title
            .as_deref(),
        Some("Quarterly Report")
    );
    props.keywords = "x".repeat(5000);
    assert!(props.to_command(cat).is_err(), "must reject > 4 KiB");
    props.keywords = "ok\u{0001}".to_owned();
    assert!(props.to_command(cat).is_err(), "must reject XML 1.0 ctrl");

    assert_eq!(SettingsTab::ALL.len(), 7);
    assert!(SettingsTab::ALL.contains(&SettingsTab::Keyboard));
    assert!(SettingsTab::ALL.contains(&SettingsTab::FileAssociations));
    assert!(SettingsTab::ALL.contains(&SettingsTab::Features));
    assert_eq!(
        SettingsTab::Features.label_key(),
        "dialogs.settings.featuresTab"
    );
    assert_eq!(
        SettingsTab::FileAssociations.label_key(),
        "dialogs.settings.fileAssociationsTab"
    );
    let win_state = DocumentWindowState::from_startup(
        prop_session,
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut cfg = SettingsDialogState::from_state(&win_state);
    cfg.apply_association_preset(rocx_install::AssociationPreset::Recommended);
    assert!(cfg.file_associations.contains(&rocx_io::FormatId::Docx));
    assert!(cfg.file_associations.contains(&rocx_io::FormatId::Dotx));
    assert!(!cfg.file_associations.contains(&rocx_io::FormatId::Docm));
    assert!(!cfg.file_associations.contains(&rocx_io::FormatId::Dotm));
    assert!(!cfg.file_associations.contains(&rocx_io::FormatId::Pdf));
    cfg.apply_association_preset(rocx_install::AssociationPreset::Office);
    assert!(cfg.file_associations.contains(&rocx_io::FormatId::Docm));
    assert!(cfg.file_associations.contains(&rocx_io::FormatId::Dotm));
    cfg.toggle_association_format(rocx_io::FormatId::Pdf);
    assert!(cfg.file_associations.contains(&rocx_io::FormatId::Pdf));
    cfg.apply_association_preset(rocx_install::AssociationPreset::None);
    assert!(cfg.file_associations.is_empty());

    cfg.ui_scale_pct_text = "125%".to_owned();
    let (cmds, _) = cfg.build_commands_and_changes(cat).expect("valid settings");
    assert!(
        cmds.iter().any(|c| c.command.as_str() == "view.setUiScale"),
        "settings must emit view.setUiScale"
    );
    cfg.ui_scale_pct_text = "300%".to_owned();
    assert!(cfg.build_commands_and_changes(cat).is_err());

    verify_table_grid_core(cat);
}

fn verify_table_grid_core(cat: &rocx_i18n::Catalog) {
    let mut grid = TableGridPickerState::default();
    grid.hover(8, 10);
    assert_eq!(grid.hovered, Some((8, 10)));
    assert!(grid.caption(cat).contains("10") && grid.caption(cat).contains('8'));
    let payload = TableGridPickerState::insert_payload(8, 10).expect("10x8 valid");
    assert_eq!(payload["rows"], 8);
    assert_eq!(payload["cols"], 10);
    assert!(TableGridPickerState::insert_payload(9, 10).is_none());
    assert!(TableGridPickerState::insert_payload(8, 11).is_none());
}

#[test]
fn shell_dialogs_symbol_goto_properties_settings_and_table_grid_validate_and_dispatch() {
    let cat = catalog(Locale::En);
    let tmp = TempDirGuard::new("t7");
    let profile = ProfilePaths::from_root(&tmp.0);
    let mut settings = profile.ensure_initialized().expect("init profile");
    settings.recent_symbols = vec!["§".to_owned(), "€".to_owned()];

    verify_symbol_and_goto_core(cat, &settings);
    verify_docprops_settings_and_table_core(cat, &profile);
}

fn verify_recent_symbols_and_symbol_edges(
    cat: &rocx_i18n::Catalog,
    profile: &ProfilePaths,
    mut settings: DesktopSettings,
) -> DesktopSettings {
    for i in 0..20 {
        let ch = char::from_u32(0x03B1 + i).expect("greek");
        assert!(settings.record_recent_symbol(&ch.to_string()));
    }
    settings.recent_symbols.push("\u{0000}bad".to_owned());
    settings.recent_symbols.push("   ".to_owned());
    let path = profile.settings_path();
    settings.save(&path).expect("save bounded symbols");
    let loaded = DesktopSettings::load(&path).expect("load sanitized symbols");
    assert_eq!(loaded.recent_symbols.len(), 16);
    assert!(loaded.recent_symbols.iter().all(|s| !s.contains('\0')));

    let mut sym = InsertSymbolDialogState::from_settings(&loaded);
    sym.search_query = "Copyright".to_owned();
    assert_eq!(sym.filtered_entries()[0].glyph, "©");
    sym.search_query.clear();
    for category in SymbolCategory::ALL {
        sym.category = category;
        assert!(!sym.filtered_entries().is_empty());
    }
    sym.category = SymbolCategory::Common;
    sym.selected_glyph = sym.filtered_entries()[8].glyph.to_owned();
    assert!(sym.select_by_arrow(-1, 0));
    assert_eq!(sym.selected_glyph, sym.filtered_entries()[0].glyph);
    sym.selected_glyph = "\u{0007}".to_owned();
    assert!(sym.to_command(cat).is_err());
    loaded
}

fn verify_goto_and_readonly_docprops_edges(cat: &rocx_i18n::Catalog) {
    verify_goto_target_edges(cat);
    verify_docprops_and_custom_props_edges(cat);
}

fn verify_goto_target_edges(cat: &rocx_i18n::Catalog) {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut goto = GoToDialogState::from_session(&session);
    for kind in GoToTargetKind::ALL {
        goto.target_kind = kind;
        assert!(!kind.as_cmd_kind().is_empty());
        assert!(!cat.translate(kind.label_key()).starts_with("??"));
        let _ = kind.icon();
        assert_eq!(
            kind.uses_object_list(),
            !matches!(kind, GoToTargetKind::Page | GoToTargetKind::Line)
        );
    }
    let mut nav = crate::ui::object_navigator::ObjectNavigatorModel::default();
    nav.categories
        .push(crate::ui::object_navigator::NavigatorCategoryGroup {
            kind: crate::ui::object_navigator::NavigatorObjectKind::Tables,
            total_count: 1,
            items: vec![crate::ui::object_navigator::NavigatorObjectItem {
                kind: crate::ui::object_navigator::NavigatorObjectKind::Tables,
                index: 0,
                label: "Table 1 (3x2)".to_owned(),
                detail: "p. 2".to_owned(),
                target_paragraph_id: Some(rocx_contracts::NodeId(42)),
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index: Some(1),
            }],
        });
    goto.populate_from_navigator(&nav);
    goto.target_kind = GoToTargetKind::Table;
    goto.selected_object_index = Some(0);
    let table_cmd = goto.build_value_command(cat).expect("selected table cmd");
    assert_eq!(table_cmd.params["paragraphId"], 42);
    goto.selected_object_index = None;
    goto.target_kind = GoToTargetKind::Page;
    goto.input_text = "0".to_owned();
    assert!(goto.build_value_command(cat).is_err());
    goto.input_text = "+0".to_owned();
    assert!(goto.build_value_command(cat).is_err());
    goto.input_text = "1".to_owned();
    assert_eq!(
        goto.build_value_command(cat).expect("page 1").params["value"],
        1
    );
    goto.target_kind = GoToTargetKind::Bookmark;
    goto.input_text = " # ".to_owned();
    assert!(goto.build_value_command(cat).is_err());

    let mut remembered = std::collections::BTreeMap::new();
    let mut last_target = GoToTargetKind::Page;
    let mut g_state = GoToDialogState::prepare_from_session(&session, &remembered, last_target);
    assert_eq!(g_state.target_kind, GoToTargetKind::Page);
    assert_eq!(g_state.input_text, "1");
    g_state.input_text = "5".to_owned();
    g_state.switch_target(GoToTargetKind::Section, &mut remembered, &mut last_target);
    assert_eq!(g_state.target_kind, GoToTargetKind::Section);
    assert_eq!(g_state.input_text, "1");
    g_state.input_text = "3".to_owned();
    g_state.switch_target(GoToTargetKind::Page, &mut remembered, &mut last_target);
    assert_eq!(g_state.input_text, "5");
    remembered.insert(GoToTargetKind::Page, "5".to_owned());
    last_target = GoToTargetKind::Section;
    remembered.insert(GoToTargetKind::Section, "3".to_owned());
    let reopened = GoToDialogState::prepare_from_session(&session, &remembered, last_target);
    assert_eq!(reopened.target_kind, GoToTargetKind::Section);
    assert_eq!(reopened.input_text, "3");
}

fn verify_docprops_and_custom_props_edges(cat: &rocx_i18n::Catalog) {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank2");
    session.set_view_mode(DocumentViewMode::ReadMode);
    let ro_props = DocumentPropertiesDialogState::from_session(&mut session);
    assert!(ro_props.is_read_only);
    assert!(ro_props.to_command(cat).is_err());

    let mut props_session = EditorSession::new_blank(SessionConfig::default()).expect("blank3");
    let mut dp = DocumentPropertiesDialogState::from_session(&mut props_session);
    dp.title = "Saved Title".to_owned();
    dp.keywords = "alpha, beta".to_owned();
    dp.first_page_number_text = "4".to_owned();
    dp.custom_new_name = "Project".to_owned();
    dp.custom_new_type = rocx_contracts::CustomPropertyType::Text;
    dp.custom_new_value = "Rocx".to_owned();
    assert!(dp.add_custom_property(cat));
    dp.custom_new_name = "Count".to_owned();
    dp.custom_new_type = rocx_contracts::CustomPropertyType::Number;
    dp.custom_new_value = "not-a-number".to_owned();
    assert!(!dp.add_custom_property(cat));
    assert!(dp.validation_error.is_some());
    dp.custom_new_value = "9".to_owned();
    assert!(dp.add_custom_property(cat));

    props_session
        .execute_command(dp.to_command(cat).expect("cmd"))
        .expect("commit");
    let dp_reloaded = DocumentPropertiesDialogState::from_session(&mut props_session);
    assert_eq!(dp_reloaded.title, "Saved Title");
    assert_eq!(dp_reloaded.keywords, "alpha, beta");
    assert_eq!(dp_reloaded.first_page_number_text, "4");
    assert_eq!(dp_reloaded.initial_first_page_number, Some(4));
    assert_eq!(dp_reloaded.custom_properties.len(), 2);
    assert_eq!(dp_reloaded.custom_properties[0].name, "Project");
}

fn verify_settings_execution_and_persistence_edges(
    cat: &rocx_i18n::Catalog,
    profile: &ProfilePaths,
    loaded: DesktopSettings,
) {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        loaded,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut cfg = SettingsDialogState::from_state(&state);
    cfg.locale = Locale::Ar;
    cfg.direction = DirectionChoice::Ltr;
    cfg.chrome_mode = ChromeMode::ClassicMenus;
    cfg.measurement_system = MeasurementSystem::Imperial;
    cfg.theme = UiThemePreference::Dark;
    cfg.dark_canvas = true;
    cfg.show_gridlines = true;
    cfg.snap_to_grid = true;
    cfg.show_baseline_grid = true;
    cfg.show_boundaries = true;
    cfg.show_style_spotlight = true;
    cfg.composer_mode = rocx_contracts::ParagraphComposerMode::MultiLine;
    cfg.grid_spacing_pt_text = "18 pt".to_owned();
    cfg.baseline_step_pt_text = "14 pt".to_owned();
    cfg.ui_scale_pct_text = "150%".to_owned();
    cfg.reviewer_author = "Grace Hopper".to_owned();
    cfg.new_dict_word = "RocxWordTest".to_owned();
    cfg.add_dictionary_word(profile, &mut state.session, cat)
        .expect("add custom dict word");
    assert!(cfg.custom_dict_words.iter().any(|w| w == "rocxwordtest"));
    cfg.new_dict_word = "two words".to_owned();
    assert!(
        cfg.add_dictionary_word(profile, &mut state.session, cat)
            .is_err()
    );

    let (cmds, host_changes) = cfg.build_commands_and_changes(cat).expect("build cmds");
    for cmd in cmds {
        state
            .session
            .execute_command(cmd)
            .expect("exec setting cmd");
    }
    assert_eq!(state.session.locale(), Locale::Ar);
    assert_eq!(state.session.direction(), rocx_i18n::TextDirection::Ltr);
    assert_eq!(state.session.chrome_mode(), ChromeMode::ClassicMenus);
    assert_eq!(state.session.ui_theme_preference(), UiThemePreference::Dark);
    assert_eq!(
        rocx_store::read_paragraph_composer(state.session.package()),
        rocx_contracts::ParagraphComposerMode::MultiLine
    );
    assert!((state.session.ui_scale().factor() - 1.5).abs() < 0.01);
    assert_eq!(host_changes.measurement_system, MeasurementSystem::Imperial);
    assert_eq!(
        host_changes.reviewer_author.as_deref(),
        Some("Grace Hopper")
    );

    cfg.grid_spacing_pt_text = "2 pt".to_owned();
    assert!(cfg.build_commands_and_changes(cat).is_err());

    let mut grid = TableGridPickerState::default();
    grid.hover(3, 4);
    assert_eq!(grid.hovered, Some((3, 4)));
    grid.hover(0, 4);
    assert_eq!(grid.hovered, None);
    assert_eq!(
        grid.caption(cat),
        cat.translate("dialogs.insertTable.dialogTitle")
    );

    state.measurement_system = MeasurementSystem::Imperial;
    state.settings.measurement_system = Some(MeasurementSystem::Imperial);
    state
        .sync_and_persist_settings()
        .expect("persist measurement");
    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload settings");
    assert_eq!(
        reloaded.measurement_system,
        Some(MeasurementSystem::Imperial)
    );
    let restored = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).expect("blank2"),
        profile.clone(),
        reloaded,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert_eq!(restored.measurement_system, MeasurementSystem::Imperial);
}

#[test]
fn symbol_recent_persistence_goto_edges_docprops_readonly_and_settings_tabs_edge_cases() {
    let cat = catalog(Locale::En);
    let tmp = TempDirGuard::new("edges");
    let profile = ProfilePaths::from_root(&tmp.0);
    let settings = profile.ensure_initialized().expect("init");
    let loaded = verify_recent_symbols_and_symbol_edges(cat, &profile, settings);
    verify_goto_and_readonly_docprops_edges(cat);
    verify_settings_execution_and_persistence_edges(cat, &profile, loaded);
}

#[test]
fn shell_dialogs_ui_i18n_keys_resolve_cleanly_across_all_locales() {
    const KEYS: &[&str] = &[
        "common.close",
        "desktop.chromeModeClassic",
        "desktop.chromeModeModern",
        "desktop.find",
        "desktop.interfaceLanguage",
        "desktop.replace",
        "dialogs.docProps.author",
        "dialogs.docProps.category",
        "dialogs.docProps.created",
        "dialogs.docProps.description",
        "dialogs.docProps.invalidField",
        "dialogs.docProps.keywords",
        "dialogs.docProps.lastModifiedBy",
        "dialogs.docProps.metadataSection",
        "dialogs.docProps.modified",
        "dialogs.docProps.readOnlyNote",
        "dialogs.docProps.statsSection",
        "dialogs.docProps.subject",
        "dialogs.docProps.timestampsSection",
        "dialogs.docProps.title",
        "dialogs.goTo.bookmarkName",
        "dialogs.goTo.dialogTitle",
        "dialogs.goTo.hintBookmark",
        "dialogs.goTo.hintNumber",
        "dialogs.goTo.invalidInput",
        "dialogs.goTo.next",
        "dialogs.goTo.previous",
        "dialogs.goTo.targetBookmark",
        "dialogs.goTo.targetComment",
        "dialogs.goTo.targetEndnote",
        "dialogs.goTo.targetFootnote",
        "dialogs.goTo.targetGraphic",
        "dialogs.goTo.targetHeading",
        "dialogs.goTo.targetKind",
        "dialogs.goTo.targetLine",
        "dialogs.goTo.targetPage",
        "dialogs.goTo.targetSection",
        "dialogs.goTo.targetTable",
        "dialogs.goTo.valueLabel",
        "dialogs.insertSymbol.catArrows",
        "dialogs.insertSymbol.catBoxShapes",
        "dialogs.insertSymbol.catCommon",
        "dialogs.insertSymbol.catCurrency",
        "dialogs.insertSymbol.catGreek",
        "dialogs.insertSymbol.catLatinExt",
        "dialogs.insertSymbol.catMath",
        "dialogs.insertSymbol.catPunctuation",
        "dialogs.insertSymbol.emptySearch",
        "dialogs.insertSymbol.recentHeading",
        "dialogs.insertSymbol.selectedCodepoint",
        "dialogs.insertTable.dialogTitle",
        "dialogs.insertTable.moreAction",
        "dialogs.settings.addDictionaryWord",
        "dialogs.settings.appearanceTab",
        "dialogs.settings.authorName",
        "dialogs.settings.baselineStepPt",
        "dialogs.settings.chromeMode",
        "dialogs.settings.customDictAddError",
        "dialogs.settings.darkCanvas",
        "dialogs.settings.dialogTitle",
        "dialogs.settings.directionAuto",
        "dialogs.settings.directionLtr",
        "dialogs.settings.directionRtl",
        "dialogs.settings.editingTab",
        "dialogs.settings.generalTab",
        "dialogs.settings.gridSpacingPt",
        "dialogs.settings.interfaceDirection",
        "dialogs.settings.keyboardCapturePrompt",
        "dialogs.settings.keyboardCapturing",
        "dialogs.settings.keyboardCommandCol",
        "dialogs.settings.keyboardConflictWarn",
        "dialogs.settings.keyboardCustomBadge",
        "dialogs.settings.keyboardEmptySearch",
        "dialogs.settings.keyboardHookHint",
        "dialogs.settings.keyboardInvalidChord",
        "dialogs.settings.keyboardNoSelection",
        "dialogs.settings.keyboardReassign",
        "dialogs.settings.keyboardResetAll",
        "dialogs.settings.keyboardResetSelected",
        "dialogs.settings.keyboardSearchPlaceholder",
        "dialogs.settings.keyboardShortcutCol",
        "dialogs.settings.keyboardTab",
        "dialogs.settings.keyboardUnbind",
        "dialogs.settings.keyboardUnbound",
        "dialogs.settings.measurementImperial",
        "dialogs.settings.measurementMetric",
        "dialogs.settings.measurementUnit",
        "dialogs.settings.proofingTab",
        "dialogs.settings.showStartScreen",
        "dialogs.validation.invalidNumber",
        "navigator.images",
        "navigator.tables",
        "qat.resetDefaults",
        "qat.title",
        "view.baselineGrid",
        "view.boundaries",
        "view.gridlines",
        "view.snapToGrid",
        "view.styleSpotlight",
        "view.theme",
        "view.themeDark",
        "view.themeHighContrastDark",
        "view.themeLight",
        "view.themeSystem",
        "view.uiScale",
        "wordCount.charsWithSpaces",
        "wordCount.pages",
        "wordCount.paragraphs",
        "wordCount.words",
    ];

    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in KEYS {
            let text = cat.translate(key);
            assert!(
                !text.trim().is_empty() && !text.starts_with("??"),
                "missing shell_dialogs key `{key}` in {locale:?}: {text}"
            );
        }
    }
}

#[test]
fn settings_keyboard_tab_search_capture_conflict_reassign_unbind_reset_and_persistence() {
    use rocx_commands::{KeyCode, KeyModifiers, KeyPlatform, ShortcutKeyChord};

    let cat = catalog(Locale::En);
    let tmp = TempDirGuard::new("kbd-tab");
    let profile = ProfilePaths::from_root(&tmp.0);
    let settings = profile.ensure_initialized().expect("init");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let mut cfg = SettingsDialogState::from_state(&state);
    cfg.tab = SettingsTab::Keyboard;

    // Search by command id, localized label, or chord.
    cfg.keyboard_search_query = "text.bold".to_owned();
    let bold_matches = cfg.filtered_shortcuts(KeyPlatform::Windows, cat);
    assert_eq!(bold_matches.len(), 1);
    assert_eq!(bold_matches[0].action_id, "text.bold");

    cfg.keyboard_search_query = "Ctrl+I".to_owned();
    let italic_matches = cfg.filtered_shortcuts(KeyPlatform::Windows, cat);
    assert!(italic_matches.iter().any(|e| e.action_id == "text.italic"));

    // Select text.bold and reject bare char capture.
    cfg.keyboard_search_query.clear();
    cfg.selected_shortcut_action_id = Some("text.bold".to_owned());
    cfg.capturing_shortcut = true;
    cfg.handle_captured_chord(
        KeyPlatform::Windows,
        ShortcutKeyChord {
            modifiers: KeyModifiers::NONE,
            key: KeyCode::Char('a'),
        },
        cat,
    );
    assert!(cfg.validation_error.is_some());

    // Capture conflicting Ctrl+I -> populates pending_conflict; confirm_reassign_conflict resolves.
    let ctrl_i = ShortcutKeyChord {
        modifiers: KeyModifiers::PRIMARY,
        key: KeyCode::Char('i'),
    };
    cfg.handle_captured_chord(KeyPlatform::Windows, ctrl_i, cat);
    let conflict = cfg.pending_conflict.clone().expect("conflict expected");
    assert_eq!(conflict.existing_command, "text.italic");
    cfg.confirm_reassign_conflict(KeyPlatform::Windows);
    assert!(cfg.pending_conflict.is_none());
    assert_eq!(
        cfg.selected_shortcut_entry(KeyPlatform::Windows)
            .expect("bold entry")
            .effective_chord,
        Some(ctrl_i)
    );

    // Commit via apply_settings_changes_to_state and verify persistence on disk.
    let (_, changes) = cfg.build_commands_and_changes(cat).expect("valid settings");
    super::apply_settings_changes_to_state(&mut state, &changes);
    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload");
    assert_eq!(
        reloaded
            .custom_shortcuts
            .overrides
            .get("text.bold")
            .and_then(|o| o.chord),
        Some(ctrl_i)
    );
    assert_eq!(
        reloaded
            .custom_shortcuts
            .overrides
            .get("text.italic")
            .map(|o| o.chord),
        Some(None)
    );

    // Unbind, Reset Selected, Reset All Defaults.
    let mut cfg2 = SettingsDialogState::from_state(&state);
    cfg2.selected_shortcut_action_id = Some("text.bold".to_owned());
    cfg2.unbind_selected_shortcut(KeyPlatform::Windows);
    assert_eq!(
        cfg2.selected_shortcut_entry(KeyPlatform::Windows)
            .expect("bold unbound")
            .effective_chord,
        None
    );
    cfg2.reset_selected_shortcut();
    assert_eq!(
        cfg2.selected_shortcut_entry(KeyPlatform::Windows)
            .expect("bold reset")
            .effective_chord,
        Some(ShortcutKeyChord {
            modifiers: KeyModifiers::PRIMARY,
            key: KeyCode::Char('b'),
        })
    );
    cfg2.reset_all_shortcuts();
    assert!(cfg2.custom_shortcuts.overrides.is_empty());

    // Command labels resolve cleanly for parameterized and ui.* commands.
    assert!(
        !super::shortcut_command_label("paragraph.align", r#"{"align":"center"}"#, cat).is_empty()
    );
    assert!(!super::shortcut_command_label("ui.openFind", "{}", cat).is_empty());
}

#[test]
fn keyboard_shortcut_labels_resolve_without_sentinels_across_all_14_locales() {
    use rocx_commands::{CustomKeymap, KeyPlatform, list_effective_shortcuts};

    let defaults = CustomKeymap::default();
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &(cmd, key) in super::COMMAND_LABEL_KEYS {
            let translated = cat.translate(key);
            assert!(
                !translated.trim().is_empty() && !translated.starts_with("??"),
                "broken COMMAND_LABEL_KEYS entry ({cmd:?}, {key:?}) in {locale:?}: {translated}"
            );
            let label = super::shortcut_command_label(cmd, "{}", cat);
            assert!(
                !label.trim().is_empty() && !label.contains("??") && label != cmd,
                "command `{cmd}` fell back to sentinel or raw id in {locale:?}: {label}"
            );
        }

        for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
            for entry in list_effective_shortcuts(platform, &defaults) {
                let label = super::shortcut_command_label(&entry.command, &entry.params_json, cat);
                assert!(
                    !label.trim().is_empty()
                        && !label.contains("??")
                        && !label.contains("Plain Text"),
                    "shortcut `{}` ({}) produced bad label in {locale:?}: {label}",
                    entry.command,
                    entry.params_json
                );
            }
        }

        for (cmd, params) in [
            ("edit.paste", r#"{"mode":"keepSourceFormatting"}"#),
            ("edit.paste", r#"{"mode":"keepTextOnly"}"#),
            ("paragraph.lineSpacing", r#"{"multiple":1.5}"#),
            ("paragraph.indent", r#"{"deltaTwips":720}"#),
            ("paragraph.indent", r#"{"deltaTwips":-720}"#),
            ("paragraph.listToggle", r#"{"kind":"bullet"}"#),
        ] {
            let label = super::shortcut_command_label(cmd, params, cat);
            assert!(
                !label.trim().is_empty()
                    && !label.contains("??")
                    && !label.contains("Plain Text")
                    && label != cmd,
                "parameterized shortcut `{cmd}` {params} failed in {locale:?}: {label}"
            );
        }
    }
}

#[test]
fn keyboard_selection_follows_filtered_results_and_clears_when_empty() {
    use rocx_commands::KeyPlatform;

    let cat = catalog(Locale::En);
    let mut cfg = SettingsDialogState {
        selected_shortcut_action_id: Some("text.bold".to_owned()),
        capturing_shortcut: true,
        ..SettingsDialogState::default()
    };

    // Search hiding `text.bold` advances selection to first matching filtered row and stops capture.
    cfg.keyboard_search_query = "Ctrl+I".to_owned();
    cfg.ensure_valid_keyboard_selection(KeyPlatform::Windows, cat);
    assert_ne!(
        cfg.selected_shortcut_action_id.as_deref(),
        Some("text.bold")
    );
    let selected_id = cfg
        .selected_shortcut_action_id
        .clone()
        .expect("matching row selected");
    let filtered_ids: Vec<String> = cfg
        .filtered_shortcuts(KeyPlatform::Windows, cat)
        .into_iter()
        .map(|e| e.action_id)
        .collect();
    assert!(filtered_ids.contains(&selected_id));
    assert_eq!(selected_id, filtered_ids[0]);
    assert!(!cfg.capturing_shortcut);
    assert!(cfg.pending_conflict.is_none());

    // Search matching zero rows clears selection so Unbind/capture cannot mutate a hidden command.
    cfg.keyboard_search_query = "no-matching-command-xyz-123".to_owned();
    cfg.ensure_valid_keyboard_selection(KeyPlatform::Windows, cat);
    assert_eq!(cfg.selected_shortcut_action_id, None);
    assert_eq!(cfg.selected_shortcut_entry(KeyPlatform::Windows), None);
    cfg.unbind_selected_shortcut(KeyPlatform::Windows);
    assert!(cfg.custom_shortcuts.overrides.is_empty());
}

#[test]
fn document_properties_metadata_fields_are_disabled_when_read_only() {
    let mut st = DocumentPropertiesDialogState::default();
    assert!(
        super::docprops_metadata_field_specs(&st)
            .iter()
            .all(|f| !f.disabled)
    );
    st.is_read_only = true;
    let specs = super::docprops_metadata_field_specs(&st);
    assert_eq!(specs.len(), 6);
    assert!(specs.iter().all(|f| f.disabled));

    let cat = catalog(Locale::En);
    let mut custom_st = DocumentPropertiesDialogState {
        created: "2026-01-01".to_owned(),
        modified: "2026-01-02".to_owned(),
        last_modified_by: "Tester".to_owned(),
        pages: 3,
        words: 420,
        chars_with_spaces: 2400,
        paragraphs: 12,
        tables: 2,
        images: 1,
        ..Default::default()
    };
    custom_st.custom_new_name = "   ".to_owned();
    custom_st.custom_new_value = "val".to_owned();
    assert!(!custom_st.add_custom_property(cat));
    assert!(custom_st.validation_error.is_some());
    custom_st.custom_new_name = "Test".to_owned();
    custom_st.custom_new_value = "x".to_owned();
    assert!(custom_st.add_custom_property(cat));
    assert!(custom_st.validation_error.is_none());
    assert_eq!(custom_st.custom_properties.len(), 1);
    custom_st.remove_custom_property(0);
    assert!(custom_st.custom_properties.is_empty());
    assert_eq!(custom_st.pages, 3);
    assert_eq!(custom_st.words, 420);
    assert_eq!(custom_st.last_modified_by, "Tester");

    assert_eq!(
        super::resolve_docprops_author("Existing Author".to_owned(), "andreas", false),
        "Existing Author"
    );
    assert_eq!(
        super::resolve_docprops_author(String::new(), "andreas", false),
        "andreas"
    );
    assert_eq!(
        super::resolve_docprops_author(String::new(), "Author", false),
        ""
    );
    assert_eq!(
        super::resolve_docprops_author(String::new(), "andreas", true),
        ""
    );

    let cfg = SessionConfig {
        author: rocx_contracts::AuthorIdentity::new("jsmith", None).expect("author identity"),
        ..SessionConfig::default()
    };
    let mut session = EditorSession::new_blank(cfg).expect("session");
    let loaded = DocumentPropertiesDialogState::from_session(&mut session);
    assert_eq!(loaded.author, "jsmith");
}

#[test]
fn settings_proofing_tab_manages_packs_rules_and_languagetool_validation() {
    use rocx_contracts::LanguageToolConfig;
    use rocx_proof::{LanguageTag, LanguageToolTransport, ProofError};

    struct MockLtTransport {
        response: Result<Vec<u8>, String>,
    }

    impl LanguageToolTransport for MockLtTransport {
        fn post_check(
            &self,
            _cfg: &LanguageToolConfig,
            _form_body: &str,
        ) -> Result<Vec<u8>, ProofError> {
            match &self.response {
                Ok(bytes) => Ok(bytes.clone()),
                Err(msg) => Err(ProofError::LanguageTool(msg.clone())),
            }
        }
    }

    assert_eq!(
        super::parse_bcp47_pack_tag("sv_SE").expect("sv_SE"),
        LanguageTag::parse("sv-SE")
    );
    assert_eq!(
        super::parse_bcp47_pack_tag("fr").expect("fr"),
        LanguageTag::parse("fr")
    );
    for bad in ["", "x", "123", "und", "en--US"] {
        assert!(
            super::parse_bcp47_pack_tag(bad).is_err(),
            "expected invalid BCP-47 filename `{bad}` to error"
        );
    }

    let cat = catalog(Locale::En);
    let tmp = TempDirGuard::new("m19_proofing");
    let profile = ProfilePaths::from_root(&tmp.0);
    profile.ensure_initialized().expect("init profile");
    let aff_src = profile.root().join("fr_FR.aff");
    let dic_src = profile.root().join("fr_FR.dic");
    std::fs::write(&aff_src, "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz'\n").expect("aff");
    std::fs::write(&dic_src, "2\nbonjour\nmonde\n").expect("dic");

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut cfg = SettingsDialogState::default();
    let fr_tag = super::parse_bcp47_pack_tag("fr_FR").expect("fr-FR");
    let installed = cfg
        .install_dictionary_pair(&profile, &fr_tag, &aff_src, &dic_src, &mut session)
        .expect("install fr-FR pack");
    assert_eq!(installed.language, "fr-FR");
    assert!(cfg.dictionary_packs.iter().any(|p| {
        p.language == "fr-FR" && p.source == rocx_contracts::DictionaryPackSource::User
    }));
    assert!(profile.dictionaries_dir().join("fr-FR.aff").is_file());
    assert!(profile.dictionaries_dir().join("fr-FR.dic").is_file());

    assert!(
        cfg.remove_dictionary_pack(&profile, "fr-FR", &mut session)
            .expect("remove pack")
    );
    assert!(!profile.dictionaries_dir().join("fr-FR.aff").exists());

    // Timeout bounds & endpoint SSRF checks
    cfg.languagetool_timeout_ms_text = "50".to_owned();
    assert!(cfg.build_languagetool_config(cat).is_err());
    cfg.languagetool_timeout_ms_text = "50000".to_owned();
    assert!(cfg.build_languagetool_config(cat).is_err());
    cfg.languagetool_timeout_ms_text = "100".to_owned();
    assert_eq!(
        cfg.build_languagetool_config(cat)
            .expect("min bound")
            .timeout_ms,
        100
    );
    cfg.languagetool_timeout_ms_text = "2500".to_owned();
    cfg.languagetool_enabled = true;
    cfg.languagetool_allow_remote = false;
    cfg.languagetool_endpoint = "https://api.languagetool.org/v2/check".to_owned();
    assert!(cfg.build_languagetool_config(cat).is_err());

    let unreachable_mock = MockLtTransport {
        response: Err("connection refused".to_owned()),
    };
    assert!(
        cfg.test_languagetool_connection_with(&unreachable_mock, cat)
            .is_err()
    );
    assert!(matches!(cfg.languagetool_test_status, Some(Err(_))));

    cfg.languagetool_endpoint = "http://example.com:8081/v2/check".to_owned();
    assert!(
        cfg.test_languagetool_connection_with(&unreachable_mock, cat)
            .is_err()
    );
    assert!(matches!(cfg.languagetool_test_status, Some(Err(_))));

    cfg.languagetool_endpoint = "http://127.0.0.1:8081/v2/check".to_owned();
    assert!(
        cfg.test_languagetool_connection_with(&unreachable_mock, cat)
            .is_err()
    );
    let ok_mock = MockLtTransport {
        response: Ok(br#"{"matches":[]}"#.to_vec()),
    };
    let ok_msg = cfg
        .test_languagetool_connection_with(&ok_mock, cat)
        .expect("loopback connected");
    assert!(ok_msg.contains("127.0.0.1:8081"));
    assert!(matches!(cfg.languagetool_test_status, Some(Ok(_))));

    let _ = std::fs::remove_dir_all(profile.root());
}

#[test]
fn dictionary_pack_picker_formats_guidance_and_errors_without_placeholders() {
    let cat = catalog(Locale::En);
    let tmp = TempDirGuard::new("m19_dict_picker");
    let dir = &tmp.0;
    let only_aff = dir.join("sv_SE.aff");
    let only_dic = dir.join("de_CH.dic");
    let other_dic = dir.join("custom.dic");
    let bad_ext = dir.join("notes.txt");
    std::fs::write(&only_aff, "SET UTF-8\n").expect("write aff");
    std::fs::write(&only_dic, "1\nhallo\n").expect("write dic");
    std::fs::write(&other_dic, "1\nhej\n").expect("write other dic");
    std::fs::write(&bad_ext, "nope").expect("write txt");

    let mut cfg = SettingsDialogState::default();

    // 1. Picking .aff without sibling .dic opens second picker and sets formatted guidance.
    let step1 = super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::FileDialogKind::InstallDictionary,
        &only_aff,
        cat,
    );
    assert_eq!(step1, super::PickedDictionaryStep::OpenDicPicker);
    assert_eq!(
        cfg.pending_install_aff_path.as_deref(),
        Some(only_aff.as_path())
    );
    assert!(cfg.validation_error.is_none());
    let guidance = cfg
        .dictionary_install_guidance
        .as_deref()
        .expect("guidance");
    assert!(guidance.contains("sv_SE.aff"), "guidance `{guidance}`");
    assert!(guidance.contains(".dic"), "guidance `{guidance}`");
    assert!(!guidance.contains('{') && !guidance.contains('}'));

    // Completing second step clears guidance and pairs (.aff, .dic).
    let step2 = super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::FileDialogKind::InstallDictionaryDic,
        &other_dic,
        cat,
    );
    assert_eq!(
        step2,
        super::PickedDictionaryStep::InstallPair(only_aff.clone(), other_dic.clone())
    );
    assert!(cfg.dictionary_install_guidance.is_none());
    assert!(cfg.pending_install_aff_path.is_none());
    assert!(cfg.validation_error.is_none());

    // 2. Picking .dic without sibling .aff sets formatted .aff error with zero placeholders.
    let step3 = super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::FileDialogKind::InstallDictionary,
        &only_dic,
        cat,
    );
    assert_eq!(step3, super::PickedDictionaryStep::HandledError);
    let err = cfg.validation_error.as_deref().expect("missing aff error");
    assert!(err.contains("de_CH.dic"), "err `{err}`");
    assert!(err.contains(".aff"), "err `{err}`");
    assert!(!err.contains('{') && !err.contains('}'));

    // 3. Picking .dic when sibling .aff exists pairs automatically.
    let pair_aff = dir.join("de_CH.aff");
    std::fs::write(&pair_aff, "SET UTF-8\n").expect("write matching aff");
    let step4 = super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::FileDialogKind::InstallDictionary,
        &only_dic,
        cat,
    );
    assert_eq!(
        step4,
        super::PickedDictionaryStep::InstallPair(pair_aff, only_dic)
    );
    assert!(cfg.validation_error.is_none());

    // 4. Unsupported extension surfaces localized error.
    let step5 = super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::FileDialogKind::InstallDictionary,
        &bad_ext,
        cat,
    );
    assert_eq!(step5, super::PickedDictionaryStep::HandledError);
    assert!(cfg.validation_error.is_some());
}

#[test]
fn dictionary_picker_rejects_non_bcp47_stems_instead_of_collapsing_to_primary() {
    for bogus in ["my-custom-dict", "en-dictionary", "en-US-custom", "zh-Hans"] {
        assert!(
            super::parse_bcp47_pack_tag(bogus).is_err(),
            "bogus filename stem `{bogus}` must be rejected instead of collapsing"
        );
    }
    assert_eq!(
        super::parse_bcp47_pack_tag("zh_Hans_CN").expect("zh_Hans_CN"),
        rocx_proof::LanguageTag::parse("zh-CN")
    );
    assert_eq!(
        super::parse_bcp47_pack_tag("es_419").expect("es_419"),
        rocx_proof::LanguageTag::parse("es-419")
    );

    let cat = catalog(Locale::En);
    let tmp = TempDirGuard::new("m19_bogus_dict_stem");
    let aff = tmp.0.join("my-custom-dict.aff");
    let dic = tmp.0.join("my-custom-dict.dic");
    std::fs::write(&aff, "SET UTF-8\n").expect("write aff");
    std::fs::write(&dic, "1\nhello\n").expect("write dic");
    let mut cfg = SettingsDialogState::default();
    let step = super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::FileDialogKind::InstallDictionary,
        &aff,
        cat,
    );
    assert_eq!(step, super::PickedDictionaryStep::HandledError);
    assert!(cfg.validation_error.is_some());
}

#[test]
fn extended_pack_catalog_state_filters_installs_and_removes_packs() {
    let tmp = TempDirGuard::new("ext_pack_catalog");
    let profile = ProfilePaths::from_root(tmp.0.join("profile"));
    profile.ensure_initialized().expect("init profile");
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    let mut cfg = SettingsDialogState::default();
    cfg.refresh_dictionary_packs(&session);

    assert_eq!(cfg.filtered_catalog_packs().len(), 25);
    cfg.pack_catalog_filter = super::PackCatalogFilter::Dictionaries;
    assert_eq!(cfg.filtered_catalog_packs().len(), 15);
    cfg.pack_catalog_filter = super::PackCatalogFilter::Thesauri;
    assert_eq!(cfg.filtered_catalog_packs().len(), 10);
    cfg.pack_catalog_filter = super::PackCatalogFilter::All;

    let kb = super::format_catalog_size(cat, 620);
    assert!(kb.contains("620") && !kb.contains('{'));
    let mb = super::format_catalog_size(cat, 4689);
    assert!(mb.contains("4.6") && !mb.contains('{'));

    // Install extended dictionary (standalone pl-PL) and verify state + removal.
    let pl_spec = rocx_proof::find_catalog_pack("dict-pl-PL").expect("dict-pl-PL");
    assert!(!cfg.is_catalog_pack_installed(pl_spec));
    let dict_payload = crate::pack_download::DownloadedPackPayload::Dictionary {
        language: rocx_proof::LanguageTag::parse("pl-PL"),
        aff: "SET UTF-8\nTRY aeiou\n".to_owned(),
        dic: "2\ndom\nszybki\n".to_owned(),
        word_count: 2,
    };
    let dict_msg = cfg
        .apply_downloaded_pack(&profile, pl_spec, dict_payload, &mut session, cat)
        .expect("apply dict");
    assert!(dict_msg.contains("Polish") && dict_msg.contains('2') && !dict_msg.contains('{'));
    assert!(cfg.is_catalog_pack_installed(pl_spec));
    assert!(
        cfg.remove_extended_pack(&profile, pl_spec, &mut session, cat)
            .expect("remove pl-PL")
    );
    assert!(!cfg.is_catalog_pack_installed(pl_spec));

    // Install extended thesaurus override (de) and verify state + removal reverts to bundled.
    let de_thes = rocx_proof::find_catalog_pack("thes-de").expect("thes-de");
    assert!(!cfg.is_catalog_pack_installed(de_thes));
    let thes_payload = crate::pack_download::DownloadedPackPayload::Thesaurus {
        language: rocx_proof::LanguageTag::parse("de"),
        dat: "UTF-8\nschnell|1\n(adj)|rasch|blitzschnell\n".to_owned(),
        headword_count: 1,
    };
    let thes_msg = cfg
        .apply_downloaded_pack(&profile, de_thes, thes_payload, &mut session, cat)
        .expect("apply de thesaurus");
    assert!(
        thes_msg.contains("German Thesaurus") && thes_msg.contains('1') && !thes_msg.contains('{')
    );
    assert!(cfg.is_catalog_pack_installed(de_thes));
    assert!(
        cfg.remove_extended_pack(&profile, de_thes, &mut session, cat)
            .expect("remove de thesaurus")
    );
    assert!(!cfg.is_catalog_pack_installed(de_thes));
    assert!(session.proof().thesaurus().get("de").is_some());

    // Install multi-language Brazilian Indigenous bundle, test partial removal & restore, then full removal.
    let br_spec = rocx_proof::find_catalog_pack("pack-br-indigenous").expect("pack-br-indigenous");
    assert!(!cfg.is_catalog_pack_installed(br_spec));
    let bundle_entries: Vec<crate::pack_download::DownloadedDictionaryEntry> = br_spec
        .members
        .iter()
        .map(|m| crate::pack_download::DownloadedDictionaryEntry {
            language: rocx_proof::LanguageTag::parse(m.language),
            aff: "SET UTF-8\n".to_owned(),
            dic: "1\nparana\n".to_owned(),
            word_count: 1,
        })
        .collect();
    let bundle_msg = cfg
        .apply_downloaded_pack(
            &profile,
            br_spec,
            crate::pack_download::DownloadedPackPayload::DictionaryBundle {
                entries: bundle_entries.clone(),
            },
            &mut session,
            cat,
        )
        .expect("apply bundle");
    assert!(bundle_msg.contains("Brazilian Indigenous") && !bundle_msg.contains('{'));
    assert!(cfg.is_catalog_pack_installed(br_spec));

    assert!(
        crate::profile::remove_and_delete_user_dictionary(
            &profile,
            &rocx_proof::LanguageTag::parse("yrl-BR"),
            &mut session
        )
        .expect("remove single member")
    );
    cfg.refresh_dictionary_packs(&session);
    assert!(!cfg.is_catalog_pack_installed(br_spec));

    assert!(
        cfg.remove_extended_pack(&profile, br_spec, &mut session, cat)
            .expect("remove remaining bundle")
    );
    assert!(!cfg.is_catalog_pack_installed(br_spec));
}

#[test]
fn selective_bundle_picker_selects_partially_installs_and_removes_languages() {
    let tmp = TempDirGuard::new("selective_bundle_picker");
    let profile = ProfilePaths::from_root(tmp.0.join("profile"));
    profile.ensure_initialized().expect("init profile");
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let mut cfg = SettingsDialogState::default();
    cfg.refresh_dictionary_packs(&session);

    let na_spec = rocx_proof::find_catalog_pack("pack-na-indigenous").expect("pack-na-indigenous");
    assert_eq!(cfg.installed_bundle_member_count(na_spec), 0);
    cfg.toggle_bundle_picker(na_spec);
    assert_eq!(
        cfg.expanded_bundle_id.as_deref(),
        Some("pack-na-indigenous")
    );
    assert_eq!(
        cfg.selected_bundle_languages(na_spec).len(),
        na_spec.members.len()
    );

    cfg.clear_bundle_languages(na_spec.id);
    assert!(cfg.selected_bundle_languages(na_spec).is_empty());
    cfg.toggle_bundle_language(na_spec, "nv-US");
    cfg.toggle_bundle_language(na_spec, "chr-US");
    assert_eq!(cfg.selected_bundle_languages(na_spec).len(), 2);

    let partial_entries = vec![
        crate::pack_download::DownloadedDictionaryEntry {
            language: rocx_proof::LanguageTag::parse("chr-US"),
            aff: "SET UTF-8\n".to_owned(),
            dic: "1\n\u{13A0}\u{13A2}\n".to_owned(),
            word_count: 1,
        },
        crate::pack_download::DownloadedDictionaryEntry {
            language: rocx_proof::LanguageTag::parse("nv-US"),
            aff: "SET UTF-8\n".to_owned(),
            dic: "1\nabid\n".to_owned(),
            word_count: 1,
        },
    ];
    cfg.apply_downloaded_pack(
        &profile,
        na_spec,
        crate::pack_download::DownloadedPackPayload::DictionaryBundle {
            entries: partial_entries,
        },
        &mut session,
        cat,
    )
    .expect("apply partial NA bundle");
    assert_eq!(cfg.installed_bundle_member_count(na_spec), 2);
    assert!(!cfg.is_catalog_pack_installed(na_spec));
    assert!(!cfg.selected_bundle_languages(na_spec).contains("nv-US"));

    let add_one = vec![crate::pack_download::DownloadedDictionaryEntry {
        language: rocx_proof::LanguageTag::parse("lkt-US"),
        aff: "SET UTF-8\n".to_owned(),
        dic: "1\nLakȟóta\n".to_owned(),
        word_count: 1,
    }];
    cfg.apply_downloaded_pack(
        &profile,
        na_spec,
        crate::pack_download::DownloadedPackPayload::DictionaryBundle { entries: add_one },
        &mut session,
        cat,
    )
    .expect("install 3rd language");
    assert_eq!(cfg.installed_bundle_member_count(na_spec), 3);

    cfg.select_all_bundle_languages(na_spec);
    assert_eq!(
        cfg.selected_bundle_languages(na_spec).len(),
        na_spec.members.len()
    );
    cfg.toggle_bundle_picker(na_spec);
    assert!(cfg.expanded_bundle_id.is_none());

    assert!(
        cfg.remove_extended_pack(&profile, na_spec, &mut session, cat)
            .expect("remove partial NA bundle")
    );
    assert_eq!(cfg.installed_bundle_member_count(na_spec), 0);
}

#[test]
fn import_notices_state_filters_and_formats_report() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let notices = vec![
        rocx_contracts::ImportWarning {
            kind: rocx_contracts::ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: "SmartArt dropped".to_owned(),
        },
        rocx_contracts::ImportWarning {
            kind: rocx_contracts::ImportWarningKind::Repair,
            part: None,
            message: "Missing style fallback".to_owned(),
        },
    ];
    session.lifecycle_mut().import_warnings = notices;
    let mut st = super::ImportNoticesDialogState::from_session(&session);
    assert_eq!(st.filtered_notices().len(), 2);
    st.filter = super::ImportNoticeFilter::Loss;
    assert_eq!(st.filtered_notices().len(), 1);
    assert_eq!(st.filtered_notices()[0].message, "SmartArt dropped");
    st.filter = super::ImportNoticeFilter::Truncated;
    assert!(st.filtered_notices().is_empty());

    let cat = catalog(Locale::En);
    let report = st.to_plain_text_report(cat);
    assert!(report.contains("SmartArt dropped"));
    assert!(report.contains("word/document.xml"));
    assert!(report.contains("Missing style fallback"));
}

#[test]
fn import_notices_list_container_places_border_on_outer_wrapper_and_reserves_gutter() {
    use gpui_kit::{Hsla, Length, Overflow, Styled as _, div, px};

    let mut viewport = super::import_notices_scroll_viewport();
    let vp_style = viewport.style();
    assert!(
        vp_style.border_widths.top.is_none()
            && vp_style.border_widths.right.is_none()
            && vp_style.border_widths.bottom.is_none()
            && vp_style.border_widths.left.is_none(),
        "scrolling ImportNotices viewport must not carry borders that scroll with contents"
    );
    assert_eq!(
        vp_style.padding.right,
        Some(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX).into()),
        "scrolling ImportNotices viewport must preserve 16px right scrollbar gutter after p_2()"
    );
    assert_eq!(
        vp_style.max_size.height,
        Some(Length::from(px(super::IMPORT_NOTICES_LIST_MAX_HEIGHT_PX)))
    );

    let mut outer = super::wrap_import_notices_outer_frame(div(), Hsla::default(), Hsla::default());
    let outer_style = outer.style();
    assert!(
        outer_style.border_widths.top.is_some()
            && outer_style.border_widths.right.is_some()
            && outer_style.border_widths.bottom.is_some()
            && outer_style.border_widths.left.is_some(),
        "outer non-scrolling wrapper must own the border"
    );
    assert_eq!(outer_style.overflow.y, Some(Overflow::Hidden));
}

#[test]
fn settings_round_trips_ribbon_collapsed_and_auto_save_interval() {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-settings-autosave-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut dlg = SettingsDialogState::from_state(&state);
    assert!(!dlg.ribbon_collapsed);
    assert_eq!(dlg.auto_save_interval, super::AutoSaveInterval::Off);

    dlg.ribbon_collapsed = true;
    dlg.auto_save_interval = super::AutoSaveInterval::Seconds30;
    let cat = catalog(Locale::En);
    let (cmds, changes) = dlg.build_commands_and_changes(cat).expect("build settings");
    assert!(cmds.iter().any(|c| {
        c.command.as_str() == "view.toggleRibbonCollapsed"
            && c.params["collapsed"] == serde_json::json!(true)
    }));
    super::apply_settings_changes_to_state(&mut state, &changes);
    assert_eq!(
        state.settings.auto_save_interval,
        super::AutoSaveInterval::Seconds30
    );
}

#[test]
fn settings_features_roundtrip_shortcuts_and_symbol_filtering() {
    use super::{FeatureGroup, FeatureVisibility};

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-settings-features-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.chrome.active_ribbon_tab = "design";
    state.chrome.active_panel = crate::state::ActivePanel::Reviewing;

    let mut dlg = SettingsDialogState::from_state(&state);
    assert!(dlg.feature_visibility.is_enabled(FeatureGroup::Reviewing));
    let full_shortcuts = dlg.filtered_shortcuts(
        crate::keymap_bridge::current_key_platform(),
        catalog(Locale::En),
    );

    dlg.feature_visibility = FeatureVisibility::minimal();
    let minimal_shortcuts = dlg.filtered_shortcuts(
        crate::keymap_bridge::current_key_platform(),
        catalog(Locale::En),
    );
    assert!(
        minimal_shortcuts.len() < full_shortcuts.len(),
        "hiding feature groups must filter out shortcuts bound to hidden commands"
    );
    assert!(
        !minimal_shortcuts
            .iter()
            .any(|e| e.command == "review.toggleTrackChanges")
    );

    let cat = catalog(Locale::En);
    let (_, changes) = dlg.build_commands_and_changes(cat).expect("build settings");
    super::apply_settings_changes_to_state(&mut state, &changes);
    assert!(
        !state
            .chrome
            .feature_visibility
            .is_enabled(FeatureGroup::Reviewing)
    );
    assert!(
        !state
            .settings
            .feature_visibility
            .is_enabled(FeatureGroup::Reviewing)
    );
    assert_eq!(state.chrome.active_ribbon_tab, "home");
    assert_eq!(state.chrome.active_panel, crate::state::ActivePanel::None);

    let mut sym = InsertSymbolDialogState::from_settings(&state.settings);
    sym.category = SymbolCategory::Math;
    assert!(
        sym.filtered_entries_for_visibility(&FeatureVisibility::minimal())
            .is_empty(),
        "Math symbols must be hidden when Math feature group is disabled"
    );
    assert!(
        !sym.filtered_entries_for_visibility(&FeatureVisibility::all_enabled())
            .is_empty()
    );
}

#[test]
fn settings_offer_master_doc_conversion_inverts_and_persists_suppress_flag() {
    let dir = TempDirGuard::new("offer_master_setting");
    let profile = ProfilePaths::from_root(&dir.0);
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert!(!state.settings.suppress_master_doc_conversion_prompt);

    let mut dlg = SettingsDialogState::from_state(&state);
    assert!(dlg.offer_master_doc_conversion);

    dlg.offer_master_doc_conversion = false;
    let changes = dlg.host_changes();
    assert!(!changes.offer_master_doc_conversion);

    super::apply_settings_changes_to_state(&mut state, &changes);
    assert!(state.settings.suppress_master_doc_conversion_prompt);
    let reloaded = profile.ensure_initialized().unwrap();
    assert!(reloaded.suppress_master_doc_conversion_prompt);

    let dlg2 = SettingsDialogState::from_state(&state);
    assert!(!dlg2.offer_master_doc_conversion);
}

#[test]
fn settings_dialog_qat_customization_and_reset_sync_toolbar_layouts_and_persist() {
    let dir = TempDirGuard::new("settings_qat_sync");
    let profile = ProfilePaths::from_root(&dir.0);
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let mut dlg = SettingsDialogState::from_state(&state);
    dlg.toggle_qat_slot("text.bold");
    super::apply_settings_changes_to_state(&mut state, &dlg.host_changes());
    assert!(state.chrome.qat_slots.iter().any(|s| s == "text.bold"));
    assert_eq!(
        state.chrome.toolbar_layouts.get("qat").unwrap(),
        &state.chrome.qat_slots
    );

    let reloaded = DesktopSettings::load(&profile.settings_path()).unwrap();
    assert!(reloaded.qat_slots.iter().any(|s| s == "text.bold"));
    assert_eq!(
        reloaded.toolbar_layouts.get("qat").unwrap(),
        &reloaded.qat_slots
    );

    // Resetting QAT back to defaults removes toolbar_layouts["qat"] and persists.
    let mut dlg_reset = SettingsDialogState::from_state(&state);
    dlg_reset.qat_slots = crate::profile::default_qat_slots();
    super::apply_settings_changes_to_state(&mut state, &dlg_reset.host_changes());
    assert!(!state.chrome.toolbar_layouts.contains_key("qat"));

    let reloaded_reset = DesktopSettings::load(&profile.settings_path()).unwrap();
    assert_eq!(
        reloaded_reset.qat_slots,
        crate::profile::default_qat_slots()
    );
    assert!(!reloaded_reset.toolbar_layouts.contains_key("qat"));
}
