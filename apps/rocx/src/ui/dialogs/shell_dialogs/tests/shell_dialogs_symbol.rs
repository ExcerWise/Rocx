use super::*;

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
    super::super::apply_settings_changes_to_state(&mut state, &changes);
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
        !super::super::shortcut_command_label("paragraph.align", r#"{"align":"center"}"#, cat)
            .is_empty()
    );
    assert!(!super::super::shortcut_command_label("ui.openFind", "{}", cat).is_empty());
}

#[test]
fn keyboard_shortcut_labels_resolve_without_sentinels_across_all_14_locales() {
    use rocx_commands::{CustomKeymap, KeyPlatform, list_effective_shortcuts};

    let defaults = CustomKeymap::default();
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &(cmd, key) in super::super::COMMAND_LABEL_KEYS {
            let translated = cat.translate(key);
            assert!(
                !translated.trim().is_empty() && !translated.starts_with("??"),
                "broken COMMAND_LABEL_KEYS entry ({cmd:?}, {key:?}) in {locale:?}: {translated}"
            );
            let label = super::super::shortcut_command_label(cmd, "{}", cat);
            assert!(
                !label.trim().is_empty() && !label.contains("??") && label != cmd,
                "command `{cmd}` fell back to sentinel or raw id in {locale:?}: {label}"
            );
        }

        for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
            for entry in list_effective_shortcuts(platform, &defaults) {
                let label =
                    super::super::shortcut_command_label(&entry.command, &entry.params_json, cat);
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
            let label = super::super::shortcut_command_label(cmd, params, cat);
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
        super::super::docprops_metadata_field_specs(&st)
            .iter()
            .all(|f| !f.disabled)
    );
    st.is_read_only = true;
    let specs = super::super::docprops_metadata_field_specs(&st);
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
        super::super::resolve_docprops_author("Existing Author".to_owned(), "andreas", false),
        "Existing Author"
    );
    assert_eq!(
        super::super::resolve_docprops_author(String::new(), "andreas", false),
        "andreas"
    );
    assert_eq!(
        super::super::resolve_docprops_author(String::new(), "Author", false),
        ""
    );
    assert_eq!(
        super::super::resolve_docprops_author(String::new(), "andreas", true),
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
        super::super::parse_bcp47_pack_tag("sv_SE").expect("sv_SE"),
        LanguageTag::parse("sv-SE")
    );
    assert_eq!(
        super::super::parse_bcp47_pack_tag("fr").expect("fr"),
        LanguageTag::parse("fr")
    );
    for bad in ["", "x", "123", "und", "en--US"] {
        assert!(
            super::super::parse_bcp47_pack_tag(bad).is_err(),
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
    let fr_tag = super::super::parse_bcp47_pack_tag("fr_FR").expect("fr-FR");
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
    let step1 = super::super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::super::FileDialogKind::InstallDictionary,
        &only_aff,
        cat,
    );
    assert_eq!(step1, super::super::PickedDictionaryStep::OpenDicPicker);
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
    let step2 = super::super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::super::FileDialogKind::InstallDictionaryDic,
        &other_dic,
        cat,
    );
    assert_eq!(
        step2,
        super::super::PickedDictionaryStep::InstallPair(only_aff.clone(), other_dic.clone())
    );
    assert!(cfg.dictionary_install_guidance.is_none());
    assert!(cfg.pending_install_aff_path.is_none());
    assert!(cfg.validation_error.is_none());

    // 2. Picking .dic without sibling .aff sets formatted .aff error with zero placeholders.
    let step3 = super::super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::super::FileDialogKind::InstallDictionary,
        &only_dic,
        cat,
    );
    assert_eq!(step3, super::super::PickedDictionaryStep::HandledError);
    let err = cfg.validation_error.as_deref().expect("missing aff error");
    assert!(err.contains("de_CH.dic"), "err `{err}`");
    assert!(err.contains(".aff"), "err `{err}`");
    assert!(!err.contains('{') && !err.contains('}'));

    // 3. Picking .dic when sibling .aff exists pairs automatically.
    let pair_aff = dir.join("de_CH.aff");
    std::fs::write(&pair_aff, "SET UTF-8\n").expect("write matching aff");
    let step4 = super::super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::super::FileDialogKind::InstallDictionary,
        &only_dic,
        cat,
    );
    assert_eq!(
        step4,
        super::super::PickedDictionaryStep::InstallPair(pair_aff, only_dic)
    );
    assert!(cfg.validation_error.is_none());

    // 4. Unsupported extension surfaces localized error.
    let step5 = super::super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::super::FileDialogKind::InstallDictionary,
        &bad_ext,
        cat,
    );
    assert_eq!(step5, super::super::PickedDictionaryStep::HandledError);
    assert!(cfg.validation_error.is_some());
}

#[test]
fn dictionary_picker_rejects_non_bcp47_stems_instead_of_collapsing_to_primary() {
    for bogus in ["my-custom-dict", "en-dictionary", "en-US-custom", "zh-Hans"] {
        assert!(
            super::super::parse_bcp47_pack_tag(bogus).is_err(),
            "bogus filename stem `{bogus}` must be rejected instead of collapsing"
        );
    }
    assert_eq!(
        super::super::parse_bcp47_pack_tag("zh_Hans_CN").expect("zh_Hans_CN"),
        rocx_proof::LanguageTag::parse("zh-CN")
    );
    assert_eq!(
        super::super::parse_bcp47_pack_tag("es_419").expect("es_419"),
        rocx_proof::LanguageTag::parse("es-419")
    );

    let cat = catalog(Locale::En);
    let tmp = TempDirGuard::new("m19_bogus_dict_stem");
    let aff = tmp.0.join("my-custom-dict.aff");
    let dic = tmp.0.join("my-custom-dict.dic");
    std::fs::write(&aff, "SET UTF-8\n").expect("write aff");
    std::fs::write(&dic, "1\nhello\n").expect("write dic");
    let mut cfg = SettingsDialogState::default();
    let step = super::super::resolve_picked_dictionary_pair(
        &mut cfg,
        super::super::FileDialogKind::InstallDictionary,
        &aff,
        cat,
    );
    assert_eq!(step, super::super::PickedDictionaryStep::HandledError);
    assert!(cfg.validation_error.is_some());
}
