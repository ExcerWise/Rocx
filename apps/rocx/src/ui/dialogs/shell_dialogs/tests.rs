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

    assert_eq!(SettingsTab::ALL.len(), 8);
    assert!(SettingsTab::ALL.contains(&SettingsTab::References));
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
fn document_properties_external_docx_and_edition_extra_fields_roundtrip() {
    use crate::launcher::{EditionDocumentPropertyField, EditionHooks};

    struct PropHooks;
    impl EditionHooks for PropHooks {
        fn document_properties_extra_fields(
            &self,
            _session: &EditorSession,
            _external_custom_props: Option<&[rocx_contracts::DocumentCustomProperty]>,
        ) -> Vec<EditionDocumentPropertyField> {
            vec![EditionDocumentPropertyField {
                key: "rocx.test.condition".to_owned(),
                label: "Condition".to_owned(),
                placeholder: "flag".to_owned(),
                hint: String::new(),
                value: String::new(),
            }]
        }

        fn validate_document_property_extra(&self, _key: &str, value: &str) -> Result<(), String> {
            if value.contains("bad") {
                Err("invalid condition".to_owned())
            } else {
                Ok(())
            }
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("linked.docx");
    let mut blank = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let bytes = blank
        .export_to_bytes(rocx_io::FormatId::Docx)
        .expect("export");
    std::fs::write(&target, bytes).expect("write");

    let sandbox = rocx_commands::PathSandbox::confined(
        vec![dir.path().to_path_buf()],
        vec![dir.path().to_path_buf()],
    );
    let mut cfg = SessionConfig::default();
    cfg.sandbox = sandbox;
    let host_sess = EditorSession::new_blank(cfg).expect("host");
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let hooks = PropHooks;

    let mut dp = DocumentPropertiesDialogState::from_external_docx(&host_sess, &target)
        .expect("load external");
    dp.edition_extra_fields.push(EditionDocumentPropertyField {
        key: "rocx.test.condition".to_owned(),
        label: "Condition".to_owned(),
        placeholder: "flag".to_owned(),
        hint: String::new(),
        value: "bad_expr".to_owned(),
    });
    assert!(dp.save_external_docx(&host_sess, &hooks, cat).is_err());

    dp.edition_extra_fields[0].value = "include_sub".to_owned();
    dp.save_external_docx(&host_sess, &hooks, cat)
        .expect("save external");

    let reloaded = DocumentPropertiesDialogState::from_external_docx(&host_sess, &target)
        .expect("reload external");
    assert!(
        reloaded
            .custom_properties
            .iter()
            .any(|p| p.name == "rocx.test.condition" && p.value == "include_sub")
    );
}

mod extended_pack_catalog;
mod shell_dialogs_symbol;
