use super::*;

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
    cfg.pack_catalog_filter = super::super::PackCatalogFilter::Dictionaries;
    assert_eq!(cfg.filtered_catalog_packs().len(), 15);
    cfg.pack_catalog_filter = super::super::PackCatalogFilter::Thesauri;
    assert_eq!(cfg.filtered_catalog_packs().len(), 10);
    cfg.pack_catalog_filter = super::super::PackCatalogFilter::All;

    let kb = super::super::format_catalog_size(cat, 620);
    assert!(kb.contains("620") && !kb.contains('{'));
    let mb = super::super::format_catalog_size(cat, 4689);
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
    let mut st = super::super::ImportNoticesDialogState::from_session(&session);
    assert_eq!(st.filtered_notices().len(), 2);
    st.filter = super::super::ImportNoticeFilter::Loss;
    assert_eq!(st.filtered_notices().len(), 1);
    assert_eq!(st.filtered_notices()[0].message, "SmartArt dropped");
    st.filter = super::super::ImportNoticeFilter::Truncated;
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

    let mut viewport = super::super::import_notices_scroll_viewport();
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
        Some(px(super::super::super::DIALOG_SCROLLBAR_GUTTER_PX).into()),
        "scrolling ImportNotices viewport must preserve 16px right scrollbar gutter after p_2()"
    );
    assert_eq!(
        vp_style.max_size.height,
        Some(Length::from(px(
            super::super::IMPORT_NOTICES_LIST_MAX_HEIGHT_PX
        )))
    );

    let mut outer =
        super::super::wrap_import_notices_outer_frame(div(), Hsla::default(), Hsla::default());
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
    assert_eq!(dlg.auto_save_interval, super::super::AutoSaveInterval::Off);

    dlg.ribbon_collapsed = true;
    dlg.auto_save_interval = super::super::AutoSaveInterval::Seconds30;
    let cat = catalog(Locale::En);
    let (cmds, changes) = dlg.build_commands_and_changes(cat).expect("build settings");
    assert!(cmds.iter().any(|c| {
        c.command.as_str() == "view.toggleRibbonCollapsed"
            && c.params["collapsed"] == serde_json::json!(true)
    }));
    super::super::apply_settings_changes_to_state(&mut state, &changes);
    assert_eq!(
        state.settings.auto_save_interval,
        super::super::AutoSaveInterval::Seconds30
    );
}

#[test]
fn settings_features_roundtrip_shortcuts_and_symbol_filtering() {
    use super::super::{FeatureGroup, FeatureVisibility};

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
    super::super::apply_settings_changes_to_state(&mut state, &changes);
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

    super::super::apply_settings_changes_to_state(&mut state, &changes);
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
    super::super::apply_settings_changes_to_state(&mut state, &dlg.host_changes());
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
    super::super::apply_settings_changes_to_state(&mut state, &dlg_reset.host_changes());
    assert!(!state.chrome.toolbar_layouts.contains_key("qat"));

    let reloaded_reset = DesktopSettings::load(&profile.settings_path()).unwrap();
    assert_eq!(
        reloaded_reset.qat_slots,
        crate::profile::default_qat_slots()
    );
    assert!(!reloaded_reset.toolbar_layouts.contains_key("qat"));
}

#[test]
fn dictionary_list_container_places_border_on_outer_wrapper_and_reserves_gutter() {
    use gpui_kit::{Hsla, Length, Overflow, Styled as _, div, px};

    let mut viewport = super::super::dictionary_list_scroll_viewport();
    let vp_style = viewport.style();
    assert!(
        vp_style.border_widths.top.is_none()
            && vp_style.border_widths.right.is_none()
            && vp_style.border_widths.bottom.is_none()
            && vp_style.border_widths.left.is_none(),
        "scrolling dictionary viewport must not carry borders that scroll with contents"
    );
    assert_eq!(
        vp_style.padding.right,
        Some(px(super::super::super::DIALOG_SCROLLBAR_GUTTER_PX).into()),
        "scrolling dictionary viewport must reserve 18px right scrollbar gutter"
    );
    assert_eq!(
        vp_style.max_size.height,
        Some(Length::from(px(
            super::super::DICTIONARY_LIST_MAX_HEIGHT_PX
        )))
    );

    let mut outer = super::super::wrap_dictionary_list_outer_frame(div(), Hsla::default());
    let outer_style = outer.style();
    assert!(
        outer_style.border_widths.top.is_some()
            && outer_style.border_widths.right.is_some()
            && outer_style.border_widths.bottom.is_some()
            && outer_style.border_widths.left.is_some(),
        "outer non-scrolling wrapper must own the border"
    );
    assert_eq!(outer_style.overflow.y, Some(Overflow::Hidden));
    assert_eq!(
        outer_style.max_size.height,
        Some(Length::from(px(
            super::super::DICTIONARY_LIST_MAX_HEIGHT_PX
        )))
    );
}
