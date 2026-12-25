use super::*;

impl SettingsDialogState {
    /// Captures active preferences from `DocumentWindowState`.
    #[must_use]
    pub fn from_state(state: &DocumentWindowState) -> Self {
        let session = &state.session;
        let grid = session.grid_config().sanitized();
        let dir = match session.direction_override() {
            None => DirectionChoice::Auto,
            Some(TextDirection::Ltr) => DirectionChoice::Ltr,
            Some(TextDirection::Rtl) => DirectionChoice::Rtl,
        };
        let dict_words = load_custom_dictionary(&state.profile.custom_dictionary_path())
            .map(|d| d.words().iter().cloned().collect())
            .unwrap_or_else(|_| {
                session
                    .proof()
                    .custom_dictionary()
                    .words()
                    .iter()
                    .cloned()
                    .collect()
            });
        let author = state
            .settings
            .reviewer_author
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| session.author().name.clone());
        let custom_shortcuts = state.settings.custom_shortcuts.sanitized();
        let initial_action_id = list_effective_shortcuts(
            crate::keymap_bridge::current_key_platform(),
            &custom_shortcuts,
        )
        .into_iter()
        .find(|e| {
            state
                .chrome
                .feature_visibility
                .is_command_visible(&e.command)
        })
        .map(|e| e.action_id);
        let composer_mode = read_paragraph_composer(session.package());
        let composer_editable = CommandId::new("doc.setParagraphComposer")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let lt_cfg = session.proof().languagetool_config().clone();
        let assoc_identity = install_identity_for_edition(state.edition_hooks.edition());
        let file_associations = query_current_user_associations(
            assoc_identity,
            std::env::current_exe().ok().as_deref(),
        )
        .unwrap_or_default();
        Self {
            tab: SettingsTab::General,
            show_start_screen: state.settings.show_start_screen,
            filter_fonts_by_language: state.settings.filter_fonts_by_language,
            offer_master_doc_conversion: !state.settings.suppress_master_doc_conversion_prompt,
            auto_save_interval: state.settings.auto_save_interval,
            word_count_method: state.session.word_count_method(),
            chrome_mode: session.chrome_mode(),
            ribbon_collapsed: session.ribbon_collapsed(),
            measurement_system: state.measurement_system,
            locale: session.locale(),
            direction: dir,
            theme: session.ui_theme_preference(),
            dark_canvas: session.dark_canvas(),
            ui_scale_pct_text: format_percent(f64::from(session.ui_scale().factor() * 100.0)),
            grid_spacing_pt_text: format_length(f64::from(grid.grid_spacing_pt), LengthUnit::Pt),
            baseline_step_pt_text: format_length(f64::from(grid.baseline_step_pt), LengthUnit::Pt),
            show_gridlines: session.show_gridlines(),
            snap_to_grid: session.snap_to_grid(),
            show_baseline_grid: session.show_baseline_grid(),
            show_boundaries: session.show_boundaries(),
            show_style_spotlight: session.show_style_spotlight(),
            show_language_tags: session.show_language_tags(),
            initial_composer_mode: composer_mode,
            composer_mode,
            composer_editable,
            qat_slots: sanitize_qat_slots(&state.chrome.qat_slots),
            reviewer_author: author,
            dictionary_packs: session.proof().list_dictionary_packs(),
            user_thesaurus_locales: session
                .proof()
                .thesaurus()
                .user_installed_locales()
                .into_iter()
                .collect(),
            pack_catalog_open: false,
            pack_catalog_filter: PackCatalogFilter::All,
            expanded_bundle_id: None,
            bundle_selected_languages: BTreeMap::new(),
            downloading_pack_id: None,
            pack_download_status: None,
            pending_install_aff_path: None,
            dictionary_install_guidance: None,
            custom_dict_words: dict_words,
            new_dict_word: String::new(),
            proofing_rules: session.proof().rule_config().clone(),
            languagetool_enabled: lt_cfg.enabled,
            languagetool_endpoint: lt_cfg.endpoint,
            languagetool_allow_remote: lt_cfg.allow_remote,
            languagetool_timeout_ms_text: lt_cfg.timeout_ms.to_string(),
            languagetool_test_status: None,
            custom_shortcuts,
            keyboard_search_query: String::new(),
            selected_shortcut_action_id: initial_action_id,
            capturing_shortcut: false,
            pending_conflict: None,
            file_associations,
            file_associations_status: None,
            file_associations_error: None,
            feature_visibility: state.chrome.feature_visibility,
            validation_error: None,
        }
    }

    /// Applies an association preset in `Settings -> File Associations`.
    pub fn apply_association_preset(&mut self, preset: AssociationPreset) {
        self.file_associations = AssociationSelection::from_preset(preset);
        self.file_associations_status = None;
        self.file_associations_error = None;
    }

    /// Toggles a single document format in `Settings -> File Associations`.
    pub fn toggle_association_format(&mut self, format: FormatId) {
        let enabled = !self.file_associations.contains(&format);
        self.file_associations.set_enabled(format, enabled);
        self.file_associations_status = None;
        self.file_associations_error = None;
    }

    /// Registers or clears the selected OS document-type associations for `edition`.
    pub fn apply_file_associations_for_edition(
        &mut self,
        edition: rocx_contracts::EditionInfo,
        cat: &Catalog,
    ) {
        let identity = install_identity_for_edition(edition);
        let exe = std::env::current_exe().ok();
        match apply_current_user_associations(
            identity,
            exe.as_deref(),
            self.file_associations.clone(),
        ) {
            Ok(report) => {
                let count = report.registered_formats.len().to_string();
                self.file_associations_status = Some(fmt_key(
                    cat,
                    "dialogs.settings.assocAppliedStatus",
                    &[("count", count.as_str())],
                ));
                self.file_associations_error = None;
            }
            Err(err) => {
                self.file_associations_status = None;
                self.file_associations_error = Some(err.to_string());
            }
        }
    }

    /// Registers or clears the selected OS document-type associations for `edition_display_name`.
    #[allow(dead_code)]
    pub fn apply_file_associations(&mut self, edition_display_name: &str, cat: &Catalog) {
        let identity = install_identity_for_display_name(edition_display_name);
        let exe = std::env::current_exe().ok();
        match apply_current_user_associations(
            identity,
            exe.as_deref(),
            self.file_associations.clone(),
        ) {
            Ok(report) => {
                let count = report.registered_formats.len().to_string();
                self.file_associations_status = Some(fmt_key(
                    cat,
                    "dialogs.settings.assocAppliedStatus",
                    &[("count", count.as_str())],
                ));
                self.file_associations_error = None;
            }
            Err(err) => {
                let msg = err.to_string();
                self.file_associations_status = None;
                self.file_associations_error = Some(fmt_key(
                    cat,
                    "dialogs.settings.assocErrorStatus",
                    &[("message", msg.as_str())],
                ));
            }
        }
    }

    /// Returns host-only preference changes without re-running validation.
    #[must_use]
    pub fn host_changes(&self) -> SettingsHostChanges {
        let trimmed_author = self.reviewer_author.trim();
        let reviewer_author = (!trimmed_author.is_empty()).then(|| trimmed_author.to_owned());
        let timeout_ms = eval_integer_usize(&self.languagetool_timeout_ms_text)
            .ok()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(LanguageToolConfig::DEFAULT_TIMEOUT_MS)
            .clamp(
                LanguageToolConfig::MIN_TIMEOUT_MS,
                LanguageToolConfig::MAX_TIMEOUT_MS,
            );
        SettingsHostChanges {
            show_start_screen: self.show_start_screen,
            filter_fonts_by_language: self.filter_fonts_by_language,
            offer_master_doc_conversion: self.offer_master_doc_conversion,
            auto_save_interval: self.auto_save_interval,
            word_count_method: self.word_count_method,
            measurement_system: self.measurement_system,
            qat_slots: sanitize_qat_slots(&self.qat_slots),
            reviewer_author,
            custom_shortcuts: self.custom_shortcuts.sanitized(),
            proofing_rules: self.proofing_rules.clone(),
            languagetool: LanguageToolConfig {
                enabled: self.languagetool_enabled,
                endpoint: self.languagetool_endpoint.trim().to_owned(),
                allow_remote: self.languagetool_allow_remote,
                timeout_ms,
            },
            feature_visibility: self.feature_visibility,
        }
    }

    /// Returns effective shortcuts matching `keyboard_search_query` on `platform`.
    #[must_use]
    pub fn filtered_shortcuts(
        &self,
        platform: KeyPlatform,
        cat: &Catalog,
    ) -> Vec<EffectiveShortcutEntry> {
        let visible: Vec<EffectiveShortcutEntry> =
            list_effective_shortcuts(platform, &self.custom_shortcuts)
                .into_iter()
                .filter(|entry| self.feature_visibility.is_command_visible(&entry.command))
                .collect();
        let q = self.keyboard_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return visible;
        }
        visible
            .into_iter()
            .filter(|entry| {
                let label = shortcut_command_label(&entry.command, &entry.params_json, cat)
                    .to_ascii_lowercase();
                let cmd_lower = entry.command.to_ascii_lowercase();
                let chord_lower = entry
                    .effective_chord
                    .map(|c| format_chord(platform, c).to_ascii_lowercase())
                    .unwrap_or_default();
                label.contains(&q) || cmd_lower.contains(&q) || chord_lower.contains(&q)
            })
            .collect()
    }

    /// Ensures `selected_shortcut_action_id` points to a valid entry in `filtered_shortcuts`.
    pub fn ensure_valid_keyboard_selection(&mut self, platform: KeyPlatform, cat: &Catalog) {
        let entries = self.filtered_shortcuts(platform, cat);
        if let Some(selected) = &self.selected_shortcut_action_id
            && entries.iter().any(|e| &e.action_id == selected)
        {
            return;
        }
        self.selected_shortcut_action_id = entries.into_iter().next().map(|e| e.action_id);
        self.pending_conflict = None;
        self.capturing_shortcut = false;
    }

    /// Returns the currently selected effective shortcut row on `platform`.
    #[must_use]
    pub fn selected_shortcut_entry(&self, platform: KeyPlatform) -> Option<EffectiveShortcutEntry> {
        let target_id = self.selected_shortcut_action_id.as_deref()?;
        list_effective_shortcuts(platform, &self.custom_shortcuts)
            .into_iter()
            .find(|e| {
                e.action_id == target_id && self.feature_visibility.is_command_visible(&e.command)
            })
    }

    /// Validates and stages a newly captured `chord` for the selected shortcut row.
    pub fn handle_captured_chord(
        &mut self,
        platform: KeyPlatform,
        chord: ShortcutKeyChord,
        cat: &Catalog,
    ) {
        if CustomKeymap::validate_chord(chord).is_err() {
            self.validation_error = Some(cat.translate("dialogs.settings.keyboardInvalidChord"));
            self.pending_conflict = None;
            return;
        }
        let Some(entry) = self.selected_shortcut_entry(platform) else {
            self.capturing_shortcut = false;
            return;
        };
        match self.custom_shortcuts.bind_shortcut(
            platform,
            &entry.command,
            &entry.params_json,
            chord,
            false,
        ) {
            Ok(None) => {
                self.capturing_shortcut = false;
                self.pending_conflict = None;
                self.validation_error = None;
            }
            Ok(Some(conflict)) => {
                self.capturing_shortcut = false;
                self.pending_conflict = Some(conflict);
                self.validation_error = None;
            }
            Err(err) => {
                self.capturing_shortcut = false;
                self.pending_conflict = None;
                self.validation_error = Some(err);
            }
        }
    }

    /// Confirms reassigning the conflicting chord in `pending_conflict` to the selected action.
    pub fn confirm_reassign_conflict(&mut self, platform: KeyPlatform) {
        let Some(conflict) = self.pending_conflict.take() else {
            return;
        };
        let Some(entry) = self.selected_shortcut_entry(platform) else {
            return;
        };
        match self.custom_shortcuts.bind_shortcut(
            platform,
            &entry.command,
            &entry.params_json,
            conflict.chord,
            true,
        ) {
            Ok(_) => {
                self.capturing_shortcut = false;
                self.validation_error = None;
            }
            Err(err) => {
                self.validation_error = Some(err);
            }
        }
    }

    /// Explicitly unbinds the currently selected shortcut row.
    pub fn unbind_selected_shortcut(&mut self, platform: KeyPlatform) {
        let Some(entry) = self.selected_shortcut_entry(platform) else {
            return;
        };
        match self
            .custom_shortcuts
            .unbind_shortcut(&entry.command, &entry.params_json)
        {
            Ok(()) => {
                self.capturing_shortcut = false;
                self.pending_conflict = None;
                self.validation_error = None;
            }
            Err(err) => {
                self.validation_error = Some(err);
            }
        }
    }

    /// Restores the currently selected shortcut row to its default chord.
    pub fn reset_selected_shortcut(&mut self) {
        if let Some(action_id) = &self.selected_shortcut_action_id {
            self.custom_shortcuts.reset_action(action_id);
        }
        self.capturing_shortcut = false;
        self.pending_conflict = None;
        self.validation_error = None;
    }

    /// Clears all custom keyboard shortcut overrides back to defaults.
    pub fn reset_all_shortcuts(&mut self) {
        self.custom_shortcuts.reset_all();
        self.capturing_shortcut = false;
        self.pending_conflict = None;
        self.validation_error = None;
    }

    /// Toggles `slot_id` in the staged Quick Access Toolbar list.
    pub fn toggle_qat_slot(&mut self, slot_id: &str) {
        let Some(&canonical) = QAT_CUSTOMIZABLE_SLOTS.iter().find(|&&s| s == slot_id) else {
            return;
        };
        if let Some(pos) = self.qat_slots.iter().position(|s| s == canonical) {
            self.qat_slots.remove(pos);
        } else {
            self.qat_slots.push(canonical.to_owned());
        }
        self.qat_slots = sanitize_qat_slots(&self.qat_slots);
    }

    /// Validates `new_dict_word` and adds it to the user custom dictionary immediately.
    pub fn add_dictionary_word(
        &mut self,
        profile: &ProfilePaths,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<String, String> {
        let word = self.new_dict_word.trim().to_owned();
        if word.is_empty() || word.chars().any(|c| c.is_whitespace() || c.is_control()) {
            let err = cat.translate("dialogs.settings.customDictAddError");
            self.validation_error = Some(err.clone());
            return Err(err);
        }
        let added = add_and_save_custom_word(profile, &word, session).map_err(|e| e.to_string())?;
        self.custom_dict_words = session
            .proof()
            .custom_dictionary()
            .words()
            .iter()
            .cloned()
            .collect();
        self.new_dict_word.clear();
        self.validation_error = None;
        Ok(added)
    }

    /// Removes `word` from the user custom dictionary immediately and persists the change.
    pub fn remove_dictionary_word(
        &mut self,
        profile: &ProfilePaths,
        word: &str,
        session: &mut EditorSession,
    ) -> Result<bool, String> {
        let removed =
            remove_and_save_custom_word(profile, word, session).map_err(|e| e.to_string())?;
        self.custom_dict_words = session
            .proof()
            .custom_dictionary()
            .words()
            .iter()
            .cloned()
            .collect();
        self.validation_error = None;
        Ok(removed)
    }

    /// Refreshes the active installed dictionary and user thesaurus pack summaries from `session`.
    pub fn refresh_dictionary_packs(&mut self, session: &EditorSession) {
        self.dictionary_packs = session.proof().list_dictionary_packs();
        self.user_thesaurus_locales = session
            .proof()
            .thesaurus()
            .user_installed_locales()
            .into_iter()
            .collect();
    }

    /// Returns `true` when `language` is currently installed as a user Hunspell dictionary.
    #[must_use]
    pub fn is_user_dictionary_installed(&self, language: &str) -> bool {
        self.dictionary_packs
            .iter()
            .any(|p| p.language == language && p.source == DictionaryPackSource::User)
    }

    /// Returns how many member languages of a bundle pack are currently installed as user dictionaries.
    #[must_use]
    pub fn installed_bundle_member_count(&self, spec: &DownloadablePackSpec) -> usize {
        spec.members
            .iter()
            .filter(|m| self.is_user_dictionary_installed(m.language))
            .count()
    }

    /// Returns the active language selection set for `spec` (defaulting to uninstalled members if unset).
    #[must_use]
    pub fn selected_bundle_languages(&self, spec: &DownloadablePackSpec) -> BTreeSet<String> {
        if let Some(selected) = self.bundle_selected_languages.get(spec.id) {
            return selected.clone();
        }
        default_bundle_selection(self, spec)
    }

    /// Expands or collapses the member selection panel for a multi-language bundle pack.
    pub fn toggle_bundle_picker(&mut self, spec: &DownloadablePackSpec) {
        if self.expanded_bundle_id.as_deref() == Some(spec.id) {
            self.expanded_bundle_id = None;
            return;
        }
        self.expanded_bundle_id = Some(spec.id.to_owned());
        let initial = default_bundle_selection(self, spec);
        self.bundle_selected_languages
            .entry(spec.id.to_owned())
            .or_insert(initial);
    }

    /// Toggles whether `language` is selected for installation from `spec`.
    pub fn toggle_bundle_language(&mut self, spec: &DownloadablePackSpec, language: &str) {
        let initial = default_bundle_selection(self, spec);
        let entry = self
            .bundle_selected_languages
            .entry(spec.id.to_owned())
            .or_insert(initial);
        if !entry.remove(language) {
            entry.insert(language.to_owned());
        }
    }

    /// Selects every member language of `spec`.
    pub fn select_all_bundle_languages(&mut self, spec: &DownloadablePackSpec) {
        let all = spec.members.iter().map(|m| m.language.to_owned()).collect();
        self.bundle_selected_languages
            .insert(spec.id.to_owned(), all);
    }

    /// Clears all selected languages for `pack_id`.
    pub fn clear_bundle_languages(&mut self, pack_id: &str) {
        self.bundle_selected_languages
            .insert(pack_id.to_owned(), BTreeSet::new());
    }

    /// Returns `true` when `spec` is currently installed as a user pack/override.
    #[must_use]
    pub fn is_catalog_pack_installed(&self, spec: &DownloadablePackSpec) -> bool {
        match spec.kind {
            PackKind::Dictionary => self.is_user_dictionary_installed(spec.language),
            PackKind::DictionaryBundle => {
                !spec.members.is_empty()
                    && self.installed_bundle_member_count(spec) == spec.members.len()
            }
            PackKind::Thesaurus => self.user_thesaurus_locales.contains(spec.language),
        }
    }

    /// Returns the downloadable catalog packs matching [`Self::pack_catalog_filter`].
    #[must_use]
    pub fn filtered_catalog_packs(&self) -> Vec<&'static DownloadablePackSpec> {
        EXTENDED_PACK_CATALOG
            .iter()
            .filter(|spec| match self.pack_catalog_filter {
                PackCatalogFilter::All => true,
                PackCatalogFilter::Dictionaries => {
                    matches!(spec.kind, PackKind::Dictionary | PackKind::DictionaryBundle)
                }
                PackCatalogFilter::Thesauri => spec.kind == PackKind::Thesaurus,
            })
            .collect()
    }

    /// Persists and activates a downloaded extended pack payload, updating status and pack lists.
    pub fn apply_downloaded_pack(
        &mut self,
        profile: &ProfilePaths,
        spec: &DownloadablePackSpec,
        payload: DownloadedPackPayload,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<String, String> {
        let msg = match payload {
            DownloadedPackPayload::Dictionary {
                language, aff, dic, ..
            } => {
                let info = install_and_persist_user_dictionary_bytes(
                    profile, &language, &aff, &dic, session,
                )
                .map_err(|e| e.to_string())?;
                let count_str = info.word_count.to_string();
                fmt_key(
                    cat,
                    "dialogs.settings.proofingCatalogInstalledDict",
                    &[("name", spec.display_name), ("count", &count_str)],
                )
            }
            DownloadedPackPayload::DictionaryBundle { entries } => {
                let installed =
                    install_and_persist_user_dictionary_bundle(profile, &entries, session)
                        .map_err(|e| e.to_string())?;
                let lang_str = installed.len().to_string();
                let count_str: usize = installed.iter().map(|i| i.word_count).sum();
                let count_fmt = count_str.to_string();
                fmt_key(
                    cat,
                    "dialogs.settings.proofingCatalogInstalledBundle",
                    &[
                        ("name", spec.display_name),
                        ("languages", &lang_str),
                        ("count", &count_fmt),
                    ],
                )
            }
            DownloadedPackPayload::Thesaurus { language, dat, .. } => {
                let count =
                    install_and_persist_user_thesaurus_bytes(profile, &language, &dat, session)
                        .map_err(|e| e.to_string())?;
                let count_str = count.to_string();
                fmt_key(
                    cat,
                    "dialogs.settings.proofingCatalogInstalledThes",
                    &[("name", spec.display_name), ("count", &count_str)],
                )
            }
        };
        self.refresh_dictionary_packs(session);
        if spec.kind == PackKind::DictionaryBundle {
            if self.is_catalog_pack_installed(spec) {
                self.bundle_selected_languages.remove(spec.id);
                if self.expanded_bundle_id.as_deref() == Some(spec.id) {
                    self.expanded_bundle_id = None;
                }
            } else {
                let remaining = default_bundle_selection(self, spec);
                self.bundle_selected_languages
                    .insert(spec.id.to_owned(), remaining);
            }
        }
        self.pack_download_status = Some(Ok(msg.clone()));
        self.validation_error = None;
        Ok(msg)
    }

    /// Removes a downloaded extended dictionary or thesaurus pack and refreshes active lists.
    pub fn remove_extended_pack(
        &mut self,
        profile: &ProfilePaths,
        spec: &DownloadablePackSpec,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<bool, String> {
        let tag = LanguageTag::parse(spec.language);
        let removed = match spec.kind {
            PackKind::Dictionary => remove_and_delete_user_dictionary(profile, &tag, session)
                .map_err(|e| e.to_string())?,
            PackKind::DictionaryBundle => {
                let tags: Vec<LanguageTag> = spec
                    .members
                    .iter()
                    .map(|m| LanguageTag::parse(m.language))
                    .collect();
                remove_and_delete_user_dictionary_bundle(profile, &tags, session)
                    .map_err(|e| e.to_string())?
                    > 0
            }
            PackKind::Thesaurus => remove_and_delete_user_thesaurus(profile, &tag, session)
                .map_err(|e| e.to_string())?,
        };
        self.refresh_dictionary_packs(session);
        if spec.kind == PackKind::DictionaryBundle {
            self.bundle_selected_languages.remove(spec.id);
        }
        if removed {
            let msg = fmt_key(
                cat,
                "dialogs.settings.proofingCatalogRemoved",
                &[("name", spec.display_name)],
            );
            self.pack_download_status = Some(Ok(msg));
        }
        self.validation_error = None;
        Ok(removed)
    }

    /// Installs a user Hunspell `.aff`/`.dic` dictionary pack and persists it under `<profile>/dictionaries/`.
    pub fn install_dictionary_pair(
        &mut self,
        profile: &ProfilePaths,
        language: &LanguageTag,
        aff_path: &std::path::Path,
        dic_path: &std::path::Path,
        session: &mut EditorSession,
    ) -> Result<DictionaryPackInfo, String> {
        let info =
            install_and_persist_user_dictionary(profile, language, aff_path, dic_path, session)
                .map_err(|e| e.to_string())?;
        self.refresh_dictionary_packs(session);
        self.dictionary_install_guidance = None;
        self.validation_error = None;
        Ok(info)
    }

    /// Removes a user-installed dictionary pack from `session` and `<profile>/dictionaries/`.
    pub fn remove_dictionary_pack(
        &mut self,
        profile: &ProfilePaths,
        language: &str,
        session: &mut EditorSession,
    ) -> Result<bool, String> {
        let tag = LanguageTag::parse(language);
        let removed =
            remove_and_delete_user_dictionary(profile, &tag, session).map_err(|e| e.to_string())?;
        self.refresh_dictionary_packs(session);
        self.dictionary_install_guidance = None;
        self.validation_error = None;
        Ok(removed)
    }

    /// Enables or disables a single built-in grammar/style rule identifier.
    pub fn toggle_proofing_rule(&mut self, rule_id: &str, enabled: bool) {
        let trimmed = rule_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if enabled {
            self.proofing_rules.disabled_rules.remove(trimmed);
        } else {
            self.proofing_rules
                .disabled_rules
                .insert(trimmed.to_owned());
        }
        self.validation_error = None;
    }

    pub(super) fn parse_languagetool_config_raw(
        &self,
        cat: &Catalog,
    ) -> Result<LanguageToolConfig, String> {
        let raw_timeout = eval_integer_usize(&self.languagetool_timeout_ms_text)
            .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        let timeout_ms = u32::try_from(raw_timeout)
            .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        if !(LanguageToolConfig::MIN_TIMEOUT_MS..=LanguageToolConfig::MAX_TIMEOUT_MS)
            .contains(&timeout_ms)
        {
            return Err(fmt_key(
                cat,
                "dialogs.validation.outOfRange",
                &[
                    ("min", &LanguageToolConfig::MIN_TIMEOUT_MS.to_string()),
                    ("max", &LanguageToolConfig::MAX_TIMEOUT_MS.to_string()),
                ],
            ));
        }
        let cfg = LanguageToolConfig {
            enabled: self.languagetool_enabled,
            endpoint: self.languagetool_endpoint.trim().to_owned(),
            allow_remote: self.languagetool_allow_remote,
            timeout_ms,
        };
        cfg.validate().map_err(|e| e.to_string())?;
        Ok(cfg)
    }

    /// Parses and validates the staged [`LanguageToolConfig`].
    pub fn build_languagetool_config(&self, cat: &Catalog) -> Result<LanguageToolConfig, String> {
        let cfg = self.parse_languagetool_config_raw(cat)?;
        if cfg.enabled {
            validate_languagetool_endpoint(&cfg).map_err(|e| e.to_string())?;
        }
        Ok(cfg)
    }

    /// Tests connectivity to the staged LanguageTool endpoint using `transport`.
    pub fn test_languagetool_connection_with(
        &mut self,
        transport: &dyn LanguageToolTransport,
        cat: &Catalog,
    ) -> Result<String, String> {
        let mut cfg = match self.parse_languagetool_config_raw(cat) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.languagetool_test_status = Some(Err(err.clone()));
                return Err(err);
            }
        };
        cfg.enabled = true;
        if let Err(err) = validate_languagetool_endpoint(&cfg) {
            let msg = fmt_key(
                cat,
                "dialogs.settings.proofingLtInvalidEndpoint",
                &[("reason", &err.to_string())],
            );
            self.languagetool_test_status = Some(Err(msg.clone()));
            return Err(msg);
        }
        let outcome = run_languagetool_connection_probe(transport, &cfg, cat);
        self.languagetool_test_status = Some(outcome.clone());
        outcome
    }

    /// Produces canonical session commands plus host-only preference updates.
    pub fn build_commands_and_changes(
        &self,
        cat: &Catalog,
    ) -> Result<(Vec<CommandRequest>, SettingsHostChanges), String> {
        let scale = parse_ui_scale_pct(&self.ui_scale_pct_text, cat)?;
        let grid_pt = parse_grid_pt(&self.grid_spacing_pt_text, cat)?;
        let base_pt = parse_grid_pt(&self.baseline_step_pt_text, cat)?;
        let lt_cfg = self.build_languagetool_config(cat)?;

        let chrome_str = match self.chrome_mode {
            ChromeMode::ModernRibbon => "modernRibbon",
            ChromeMode::ClassicMenus => "classicMenus",
        };
        let theme_str = match self.theme {
            UiThemePreference::System => "system",
            UiThemePreference::Light => "light",
            UiThemePreference::Dark => "dark",
            UiThemePreference::HighContrastDark => "highContrastDark",
        };

        // Note: `view.set_locale` resets `direction_override`, so always apply `view.direction` after it.
        let trimmed_author = self.reviewer_author.trim();
        if !trimmed_author.is_empty() {
            AuthorIdentity::new(trimmed_author, None).map_err(|e| e.to_string())?;
        }
        let mut cmds = vec![
            cmd_req("view.chrome_mode", json!({ "mode": chrome_str })),
            cmd_req(
                "view.set_locale",
                json!({ "locale": self.locale.bcp47_tag() }),
            ),
            cmd_req(
                "view.direction",
                json!({ "direction": self.direction.as_cmd_str() }),
            ),
            cmd_req("view.setTheme", json!({ "theme": theme_str })),
            cmd_req(
                "view.toggleDarkCanvas",
                json!({ "darkCanvas": self.dark_canvas }),
            ),
            cmd_req(
                "view.toggleRibbonCollapsed",
                json!({ "collapsed": self.ribbon_collapsed }),
            ),
            cmd_req("view.setUiScale", json!({ "scale": scale })),
            cmd_req(
                "view.setGridConfig",
                json!({ "gridSpacingPt": grid_pt, "baselineStepPt": base_pt }),
            ),
            cmd_req(
                "view.toggleGridlines",
                json!({ "showGridlines": self.show_gridlines }),
            ),
            cmd_req(
                "view.toggleSnapToGrid",
                json!({ "snapToGrid": self.snap_to_grid }),
            ),
            cmd_req(
                "view.toggleBaselineGrid",
                json!({ "showBaselineGrid": self.show_baseline_grid }),
            ),
            cmd_req(
                "view.toggleBoundaries",
                json!({ "showBoundaries": self.show_boundaries }),
            ),
            cmd_req(
                "view.toggleStyleSpotlight",
                json!({ "showStyleSpotlight": self.show_style_spotlight }),
            ),
            cmd_req(
                "view.toggleLanguageTags",
                json!({ "showLanguageTags": self.show_language_tags }),
            ),
        ];
        let disabled_rules: Vec<&str> = self
            .proofing_rules
            .disabled_rules
            .iter()
            .map(String::as_str)
            .collect();
        cmds.push(cmd_req(
            "proof.setGrammarConfig",
            json!({
                "checkSpelling": self.proofing_rules.check_spelling,
                "checkGrammar": self.proofing_rules.check_grammar,
                "checkStyle": self.proofing_rules.check_style,
                "disabledRules": disabled_rules,
                "languageTool": {
                    "enabled": lt_cfg.enabled,
                    "endpoint": lt_cfg.endpoint,
                    "allowRemote": lt_cfg.allow_remote,
                    "timeoutMs": lt_cfg.timeout_ms,
                },
            }),
        ));
        if self.composer_mode != self.initial_composer_mode {
            let mode_str = match self.composer_mode {
                ParagraphComposerMode::Greedy => "greedy",
                ParagraphComposerMode::MultiLine => "multiLine",
            };
            cmds.push(cmd_req(
                "doc.setParagraphComposer",
                json!({ "mode": mode_str }),
            ));
        }
        Ok((cmds, self.host_changes()))
    }
}
