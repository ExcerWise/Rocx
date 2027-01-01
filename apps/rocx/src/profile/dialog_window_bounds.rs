use super::{
    BTreeSet, CompliancePackInfo, CustomDictionary, DEFAULT_PANE_WIDTH_PX, DEFAULT_QAT_SLOTS,
    DialogWindowPlacement, DictionaryPackInfo, DictionaryPackSource, DisplayWorkArea,
    DocumentLibrarySettings, DownloadedDictionaryEntry, EditorSession, FileBackup,
    HunspellDictionary, LanguageTag, Locale, MAX_COMPLIANCE_PACK_BYTES, MAX_DICTIONARY_BYTES,
    MAX_DOCUMENT_LIBRARY_FOLDERS, MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS,
    MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS, MAX_FIND_REPLACE_HISTORY,
    MAX_FIND_REPLACE_HISTORY_ENTRY_BYTES, MAX_INSTALLED_DICTIONARIES, MAX_RECENT_SHAPES,
    MAX_RECENT_SYMBOLS, MAX_THESAURUS_BYTES, MeasurementSystem, PaneDockSide, Path, PathBuf,
    ProfileError, ProfilePaths, RectF, ThesaurusIndex, append_custom_word, ensure_dir_no_symlink,
    load_custom_dictionary, read_bounded_required, reject_if_symlink, resolve_sandboxed_read_path,
    resolve_sandboxed_write_path, resolve_template_language_folder_exact, save_custom_dictionary,
    write_atomic_via_sibling_temp,
};

/// Resolves the startup template language folder tag from CLI locale, settings locale, and OS locale.
#[must_use]
pub(crate) fn resolve_startup_template_lang_tag(
    cli_locale: Option<Locale>,
    settings_locale: Locale,
    measurement_system: Option<MeasurementSystem>,
) -> &'static str {
    resolve_startup_template_lang_tag_with_os(
        cli_locale,
        settings_locale,
        measurement_system,
        sys_locale::get_locale,
    )
}

#[must_use]
pub(crate) fn resolve_startup_template_lang_tag_with_os<F>(
    cli_locale: Option<Locale>,
    settings_locale: Locale,
    measurement_system: Option<MeasurementSystem>,
    get_os_locale: F,
) -> &'static str
where
    F: FnOnce() -> Option<String>,
{
    let effective = cli_locale.unwrap_or(settings_locale);
    if effective != Locale::En {
        return effective.bcp47_tag();
    }
    if cli_locale.is_none()
        && measurement_system != Some(MeasurementSystem::Imperial)
        && let Some(os_tag) = get_os_locale()
        && resolve_template_language_folder_exact(&os_tag) == Some("en-GB")
    {
        return "en-GB";
    }
    "en"
}

/// Returns the default 5 core Quick Access Toolbar slot identifiers.
#[must_use]
pub fn default_qat_slots() -> Vec<String> {
    DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect()
}

pub(super) const fn default_pane_width_px() -> f32 {
    DEFAULT_PANE_WIDTH_PX
}

pub(super) const fn default_detached_previous_dock() -> PaneDockSide {
    PaneDockSide::Right
}

pub(super) fn clamp_dialog_to_work_area(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    area: &DisplayWorkArea,
) -> RectF {
    let clamped_w = width.min(area.visible_w.max(240.0)).max(240.0);
    let clamped_h = height.min(area.visible_h.max(160.0)).max(160.0);
    let max_x = (area.visible_x + area.visible_w - clamped_w).max(area.visible_x);
    let max_y = (area.visible_y + area.visible_h - clamped_h).max(area.visible_y);
    RectF {
        x: x.clamp(area.visible_x, max_x),
        y: y.clamp(area.visible_y, max_y),
        width: clamped_w,
        height: clamped_h,
    }
}

/// Resolves native dialog window bounds from saved multi-monitor placement, attached displays,
/// and parent workspace bounds, returning `(bounds, matched_display_index)`.
#[must_use]
pub fn resolve_dialog_window_bounds(
    saved: Option<&DialogWindowPlacement>,
    displays: &[DisplayWorkArea],
    parent_bounds: Option<RectF>,
    dialog_size: (f32, f32),
) -> (RectF, Option<usize>) {
    let width = dialog_size.0.max(240.0);
    let height = dialog_size.1.max(160.0);

    if displays.is_empty() {
        let fallback = match parent_bounds {
            Some(p) => RectF {
                x: p.x + (p.width - width) * 0.5,
                y: p.y + (p.height - height) * 0.5,
                width,
                height,
            },
            None => RectF {
                x: 100.0,
                y: 100.0,
                width,
                height,
            },
        };
        return (fallback, None);
    }

    if let Some(placed) = saved
        && placed.x_px.is_finite()
        && placed.y_px.is_finite()
    {
        let matched = placed
            .display_uuid
            .as_deref()
            .and_then(|uuid| {
                displays
                    .iter()
                    .position(|d| d.uuid.as_deref() == Some(uuid))
            })
            .or_else(|| {
                let probe_x = placed.x_px + 24.0;
                let probe_y = placed.y_px + 24.0;
                displays.iter().position(|d| {
                    probe_x >= d.visible_x
                        && probe_x <= d.visible_x + d.visible_w
                        && probe_y >= d.visible_y
                        && probe_y <= d.visible_y + d.visible_h
                })
            });
        if let Some(idx) = matched {
            return (
                clamp_dialog_to_work_area(placed.x_px, placed.y_px, width, height, &displays[idx]),
                Some(idx),
            );
        }
    }

    let parent_idx = parent_bounds
        .and_then(|pb| {
            displays
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| {
                    let area_a = pb.area_overlap(RectF {
                        x: a.visible_x,
                        y: a.visible_y,
                        width: a.visible_w,
                        height: a.visible_h,
                    });
                    let area_b = pb.area_overlap(RectF {
                        x: b.visible_x,
                        y: b.visible_y,
                        width: b.visible_w,
                        height: b.visible_h,
                    });
                    area_a.total_cmp(&area_b)
                })
                .map(|(i, _)| i)
        })
        .unwrap_or(0);
    let target = &displays[parent_idx];
    let (raw_x, raw_y) = match parent_bounds {
        Some(pb) => (
            pb.x + (pb.width - width) * 0.5,
            pb.y + (pb.height - height) * 0.5,
        ),
        None => (
            target.visible_x + (target.visible_w - width) * 0.5,
            target.visible_y + (target.visible_h - height) * 0.5,
        ),
    };
    (
        clamp_dialog_to_work_area(raw_x, raw_y, width, height, target),
        Some(parent_idx),
    )
}

/// Detects the application UI [`Locale`] from the OS locale or POSIX locale environment variables.
#[must_use]
pub fn detect_system_locale() -> Locale {
    detect_system_locale_with(sys_locale::get_locale, |key| std::env::var(key).ok())
}

/// Testable OS locale detection helper consulting `get_os_locale` then POSIX env vars,
/// falling back to [`Locale::En`].
#[must_use]
pub fn detect_system_locale_with<F, G>(get_os_locale: F, mut read_env: G) -> Locale
where
    F: FnOnce() -> Option<String>,
    G: FnMut(&str) -> Option<String>,
{
    if let Some(tag) = get_os_locale() {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            return Locale::from_bcp47(trimmed);
        }
    }
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(tag) = read_env(key) {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                return Locale::from_bcp47(trimmed);
            }
        }
    }
    Locale::En
}

/// Returns `true` when `ch` is a valid XML 1.0 character.
#[must_use]
pub const fn is_xml10_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000D}'
            | '\u{0020}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}'
    )
}

pub(super) fn normalize_library_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn sanitize_library_path_list(raw: &[PathBuf], cap: usize) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len().min(cap));
    for path in raw {
        let s = path.to_string_lossy();
        let trimmed = s.trim();
        if trimmed.is_empty()
            || trimmed.len() > 4096
            || trimmed.chars().any(|c| c.is_control() || !is_xml10_char(c))
        {
            continue;
        }
        let key = normalize_library_path_key(path);
        if seen.insert(key) {
            out.push(PathBuf::from(trimmed));
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

/// Sanitizes and bounds persisted Document Library folders, `Show Hidden` flags, and hidden documents.
#[must_use]
pub fn sanitize_document_library_settings(
    raw: &DocumentLibrarySettings,
) -> DocumentLibrarySettings {
    let folders = sanitize_library_path_list(&raw.folders, MAX_DOCUMENT_LIBRARY_FOLDERS);
    let mut seen = BTreeSet::new();
    let excluded_subfolders = raw
        .excluded_subfolders
        .iter()
        .filter(|(root, relative)| {
            folders.contains(root)
                && !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                && !relative.to_string_lossy().chars().any(char::is_control)
                && seen.insert((
                    normalize_library_path_key(root),
                    normalize_library_path_key(relative),
                ))
        })
        .cloned()
        .collect();
    DocumentLibrarySettings {
        folders,
        excluded_subfolders,
        show_hidden_folders: sanitize_library_path_list(
            &raw.show_hidden_folders,
            MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
        ),
        hidden_documents: sanitize_library_path_list(
            &raw.hidden_documents,
            MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS,
        ),
        collapsed_folders: sanitize_library_path_list(
            &raw.collapsed_folders,
            MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
        ),
        preview_size: raw.preview_size,
        sort_field: raw.sort_field,
        sort_direction: raw.sort_direction,
    }
}

pub(super) fn sanitize_rule_id_set(
    raw: &std::collections::BTreeSet<String>,
    cap: usize,
) -> std::collections::BTreeSet<String> {
    let mut clean = std::collections::BTreeSet::new();
    for rule in raw {
        let trimmed = rule.trim();
        if trimmed.is_empty()
            || trimmed.len() > 128
            || trimmed.chars().any(|c| c.is_control() || !is_xml10_char(c))
        {
            continue;
        }
        clean.insert(trimmed.to_owned());
        if clean.len() >= cap {
            break;
        }
    }
    clean
}

/// Validates a single symbol string for persistence (`<= 16` chars, `<= 64` bytes, no control chars, valid XML 1.0).
#[must_use]
pub fn is_valid_recent_symbol(raw: &str) -> bool {
    if raw.trim().is_empty() || raw.len() > 64 {
        return false;
    }
    let mut char_count = 0usize;
    for ch in raw.chars() {
        char_count += 1;
        if char_count > 16 || ch.is_control() || !is_xml10_char(ch) {
            return false;
        }
    }
    true
}

/// Sanitizes and deduplicates a persisted recent-symbol list, capping at [`MAX_RECENT_SYMBOLS`] (`16`).
#[must_use]
pub fn sanitize_recent_symbols(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_RECENT_SYMBOLS));
    for item in raw {
        if !is_valid_recent_symbol(item) {
            continue;
        }
        if out.iter().any(|existing| existing == item) {
            continue;
        }
        out.push(item.clone());
        if out.len() >= MAX_RECENT_SYMBOLS {
            break;
        }
    }
    out
}

/// Validates a shape template ID against the built-in catalog.
pub(super) fn is_valid_recent_shape(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && rocx_contracts::shape_template_catalog()
            .find_by_id(id)
            .is_some()
}

/// Sanitizes and deduplicates a persisted recent-shape template ID list, capping at [`MAX_RECENT_SHAPES`].
#[must_use]
pub fn sanitize_recent_shapes(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_RECENT_SHAPES));
    for item in raw {
        if !is_valid_recent_shape(item) || out.iter().any(|existing| existing == item) {
            continue;
        }
        out.push(item.clone());
        if out.len() >= MAX_RECENT_SHAPES {
            break;
        }
    }
    out
}

pub(super) fn is_valid_find_replace_history_entry(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_FIND_REPLACE_HISTORY_ENTRY_BYTES
        && raw
            .chars()
            .all(|ch| (!ch.is_control() || ch == '\t') && is_xml10_char(ch))
}

/// Sanitizes and deduplicates a persisted Find/Replace history list, capping at
/// [`MAX_FIND_REPLACE_HISTORY`] (`10`).
#[must_use]
pub fn sanitize_find_replace_history(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_FIND_REPLACE_HISTORY));
    for item in raw {
        if !is_valid_find_replace_history_entry(item) || out.iter().any(|existing| existing == item)
        {
            continue;
        }
        out.push(item.clone());
        if out.len() >= MAX_FIND_REPLACE_HISTORY {
            break;
        }
    }
    out
}

/// Sanitizes an optional persisted `dismissed_update_version` to a canonical `major.minor.patch` string.
#[must_use]
pub fn sanitize_dismissed_update_version(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() || raw.len() > 64 || raw.chars().any(|c| c.is_control() || !is_xml10_char(c))
    {
        return None;
    }
    let stripped = raw.strip_prefix('v').unwrap_or(raw);
    let mut parts = stripped.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{major}.{minor}.{patch}"))
}

/// Adds `word` to `session`'s active custom dictionary and persists it to `profile`'s dictionary file.
pub fn add_and_save_custom_word(
    profile: &ProfilePaths,
    word: &str,
    session: &mut EditorSession,
) -> Result<String, ProfileError> {
    let normalized = CustomDictionary::normalize_word(word);
    if normalized.is_empty() {
        return Err(ProfileError::InvalidData(
            "custom dictionary word must not be empty".to_owned(),
        ));
    }
    let dict_path = profile.custom_dictionary_path();
    let resolved_path = if session.sandbox().is_confined() {
        session
            .sandbox()
            .resolve_write_path(&dict_path)
            .map_err(|err| ProfileError::UnsafePath {
                path: dict_path,
                reason: err.to_string(),
            })?
    } else {
        dict_path
    };
    let _ = append_custom_word(&resolved_path, &normalized)?;
    let _ = session.proof_mut().add_custom_word(&normalized);
    Ok(normalized)
}

/// Removes `word` from `session`'s active custom dictionary and persists the change to `profile`.
pub fn remove_and_save_custom_word(
    profile: &ProfilePaths,
    word: &str,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let normalized = CustomDictionary::normalize_word(word);
    if normalized.is_empty() {
        return Err(ProfileError::InvalidData(
            "custom dictionary word must not be empty".to_owned(),
        ));
    }
    let dict_path = profile.custom_dictionary_path();
    let resolved_path = if session.sandbox().is_confined() {
        session
            .sandbox()
            .resolve_write_path(&dict_path)
            .map_err(|err| ProfileError::UnsafePath {
                path: dict_path,
                reason: err.to_string(),
            })?
    } else {
        dict_path
    };
    let mut dict = load_custom_dictionary(&resolved_path)?;
    let removed_disk = dict.remove(&normalized);
    if removed_disk {
        save_custom_dictionary(&resolved_path, &dict)?;
    }
    let removed_mem = session.proof_mut().remove_custom_word(&normalized);
    Ok(removed_disk || removed_mem)
}

/// Installs a user Hunspell `.aff`/`.dic` dictionary pair from files into `session` and persists it into `<profile>/dictionaries/`.
pub fn install_and_persist_user_dictionary(
    profile: &ProfilePaths,
    language: &LanguageTag,
    aff_path: &Path,
    dic_path: &Path,
    session: &mut EditorSession,
) -> Result<DictionaryPackInfo, ProfileError> {
    let read_aff = resolve_sandboxed_read_path(session.sandbox(), aff_path)?;
    let read_dic = resolve_sandboxed_read_path(session.sandbox(), dic_path)?;
    let aff_bytes = read_bounded_required(&read_aff, MAX_DICTIONARY_BYTES)?;
    let dic_bytes = read_bounded_required(&read_dic, MAX_DICTIONARY_BYTES)?;
    let aff = String::from_utf8(aff_bytes).map_err(|_| {
        ProfileError::InvalidData(format!(
            "dictionary file `{}` is not valid UTF-8",
            aff_path.display()
        ))
    })?;
    let dic = String::from_utf8(dic_bytes).map_err(|_| {
        ProfileError::InvalidData(format!(
            "dictionary file `{}` is not valid UTF-8",
            dic_path.display()
        ))
    })?;
    install_and_persist_user_dictionary_bytes(profile, language, &aff, &dic, session)
}

/// Validates, persists, and activates a UTF-8 Hunspell `.aff`/`.dic` pair under `<profile>/dictionaries/`.
pub fn install_and_persist_user_dictionary_bytes(
    profile: &ProfilePaths,
    language: &LanguageTag,
    aff: &str,
    dic: &str,
    session: &mut EditorSession,
) -> Result<DictionaryPackInfo, ProfileError> {
    if aff.len().saturating_add(dic.len()) > MAX_DICTIONARY_BYTES {
        return Err(ProfileError::InvalidData(format!(
            "dictionary exceeds byte cap ({MAX_DICTIONARY_BYTES})"
        )));
    }
    HunspellDictionary::from_aff_dic_bytes(aff, dic)
        .map_err(|e| ProfileError::InvalidData(e.to_string()))?;

    let dict_dir = profile.dictionaries_dir();
    let target_aff = dict_dir.join(format!("{}.aff", language.as_str()));
    let target_dic = dict_dir.join(format!("{}.dic", language.as_str()));
    let write_aff = resolve_sandboxed_write_path(session.sandbox(), &target_aff)?;
    let write_dic = resolve_sandboxed_write_path(session.sandbox(), &target_dic)?;
    ensure_dir_no_symlink(&dict_dir)?;
    let aff_backup = FileBackup::capture(&write_aff, MAX_DICTIONARY_BYTES)?;
    let dic_backup = FileBackup::capture(&write_dic, MAX_DICTIONARY_BYTES)?;

    write_atomic_via_sibling_temp(&write_aff, aff.as_bytes())?;
    if let Err(err) = write_atomic_via_sibling_temp(&write_dic, dic.as_bytes()) {
        aff_backup.rollback();
        return Err(err);
    }

    match session
        .proof_mut()
        .install_user_dictionary(language.clone(), aff, dic)
    {
        Ok(info) => Ok(info),
        Err(err) => {
            aff_backup.rollback();
            dic_backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Atomically validates, persists, and activates a multi-language Hunspell dictionary bundle under `<profile>/dictionaries/`.
pub fn install_and_persist_user_dictionary_bundle(
    profile: &ProfilePaths,
    entries: &[DownloadedDictionaryEntry],
    session: &mut EditorSession,
) -> Result<Vec<DictionaryPackInfo>, ProfileError> {
    if entries.is_empty() {
        return Err(ProfileError::InvalidData(
            "dictionary bundle contains no entries".to_owned(),
        ));
    }

    let mut projected_keys: BTreeSet<String> = session
        .proof()
        .list_dictionary_packs()
        .into_iter()
        .map(|p| p.language)
        .collect();
    let mut seen_bundle_keys = BTreeSet::new();
    for entry in entries {
        let key = entry.language.as_str().to_owned();
        if !seen_bundle_keys.insert(key.clone()) {
            return Err(ProfileError::InvalidData(format!(
                "duplicate language `{key}` in dictionary bundle"
            )));
        }
        if entry.aff.len().saturating_add(entry.dic.len()) > MAX_DICTIONARY_BYTES {
            return Err(ProfileError::InvalidData(format!(
                "dictionary `{key}` exceeds byte cap ({MAX_DICTIONARY_BYTES})"
            )));
        }
        HunspellDictionary::from_aff_dic_bytes(&entry.aff, &entry.dic)
            .map_err(|e| ProfileError::InvalidData(e.to_string()))?;
        projected_keys.insert(key);
    }

    if projected_keys.len() > MAX_INSTALLED_DICTIONARIES {
        return Err(ProfileError::InvalidData(format!(
            "installed dictionary count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
        )));
    }

    let dict_dir = profile.dictionaries_dir();
    ensure_dir_no_symlink(&dict_dir)?;
    let mut backups = Vec::with_capacity(entries.len() * 2);
    for entry in entries {
        let key = entry.language.as_str();
        let write_aff =
            resolve_sandboxed_write_path(session.sandbox(), &dict_dir.join(format!("{key}.aff")))?;
        let write_dic =
            resolve_sandboxed_write_path(session.sandbox(), &dict_dir.join(format!("{key}.dic")))?;
        backups.push((
            FileBackup::capture(&write_aff, MAX_DICTIONARY_BYTES)?,
            FileBackup::capture(&write_dic, MAX_DICTIONARY_BYTES)?,
        ));
    }

    for (entry, (aff_backup, dic_backup)) in entries.iter().zip(backups.iter()) {
        if let Err(err) = write_atomic_via_sibling_temp(&aff_backup.path, entry.aff.as_bytes())
            .and_then(|()| write_atomic_via_sibling_temp(&dic_backup.path, entry.dic.as_bytes()))
        {
            rollback_dictionary_backups(&backups);
            return Err(err);
        }
    }

    let mut installed = Vec::with_capacity(entries.len());
    for entry in entries {
        match session.proof_mut().install_user_dictionary(
            entry.language.clone(),
            &entry.aff,
            &entry.dic,
        ) {
            Ok(info) => installed.push(info),
            Err(err) => {
                for prev in &installed {
                    let _ = session
                        .proof_mut()
                        .remove_user_dictionary(&LanguageTag::parse(&prev.language));
                }
                rollback_dictionary_backups(&backups);
                return Err(ProfileError::InvalidData(err.to_string()));
            }
        }
    }
    Ok(installed)
}

pub(super) fn rollback_dictionary_backups(backups: &[(FileBackup, FileBackup)]) {
    for (aff_backup, dic_backup) in backups {
        aff_backup.rollback();
        dic_backup.rollback();
    }
}

/// Removes all user-installed member dictionaries belonging to a downloaded bundle, skipping already-absent members.
pub fn remove_and_delete_user_dictionary_bundle(
    profile: &ProfilePaths,
    languages: &[LanguageTag],
    session: &mut EditorSession,
) -> Result<usize, ProfileError> {
    let user_langs: BTreeSet<String> = session
        .proof()
        .list_dictionary_packs()
        .into_iter()
        .filter(|p| p.source == DictionaryPackSource::User)
        .map(|p| p.language)
        .collect();

    let mut removed = 0usize;
    for language in languages {
        if !user_langs.contains(language.as_str()) {
            continue;
        }
        if remove_and_delete_user_dictionary(profile, language, session)? {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Removes a user-installed dictionary from `session` and deletes its `<profile>/dictionaries/<lang>.{aff,dic}` files if present.
pub fn remove_and_delete_user_dictionary(
    profile: &ProfilePaths,
    language: &LanguageTag,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let pack = session
        .proof()
        .list_dictionary_packs()
        .into_iter()
        .find(|p| p.language == language.as_str());
    match pack {
        None => return Ok(false),
        Some(info) if info.source == DictionaryPackSource::Bundled => {
            return Err(ProfileError::InvalidData(format!(
                "cannot remove bundled dictionary pack '{}'",
                language.as_str()
            )));
        }
        Some(_) => {}
    }

    let dict_dir = profile.dictionaries_dir();
    reject_if_symlink(&dict_dir)?;
    let cand_aff = dict_dir.join(format!("{}.aff", language.as_str()));
    let cand_dic = dict_dir.join(format!("{}.dic", language.as_str()));
    let resolved_aff = resolve_sandboxed_write_path(session.sandbox(), &cand_aff)?;
    let resolved_dic = resolve_sandboxed_write_path(session.sandbox(), &cand_dic)?;
    let aff_backup = FileBackup::capture(&resolved_aff, MAX_DICTIONARY_BYTES)?;
    let dic_backup = FileBackup::capture(&resolved_dic, MAX_DICTIONARY_BYTES)?;

    if aff_backup.prev_bytes.is_some() {
        std::fs::remove_file(&aff_backup.path)?;
    }
    if dic_backup.prev_bytes.is_some()
        && let Err(err) = std::fs::remove_file(&dic_backup.path)
    {
        aff_backup.rollback();
        return Err(ProfileError::Io(err));
    }

    match session.proof_mut().remove_user_dictionary(language) {
        Ok(removed) => Ok(removed),
        Err(err) => {
            aff_backup.rollback();
            dic_backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Validates, persists, and activates a normalized MyThes `.dat` thesaurus pack under `<profile>/dictionaries/`.
///
/// Returns the number of distinct headwords indexed on success.
pub fn install_and_persist_user_thesaurus_bytes(
    profile: &ProfilePaths,
    language: &LanguageTag,
    raw_dat: &str,
    session: &mut EditorSession,
) -> Result<usize, ProfileError> {
    if raw_dat.len() > MAX_THESAURUS_BYTES {
        return Err(ProfileError::InvalidData(format!(
            "thesaurus exceeds byte cap ({MAX_THESAURUS_BYTES})"
        )));
    }
    let index = ThesaurusIndex::from_dat_str(raw_dat)
        .map_err(|e| ProfileError::InvalidData(e.to_string()))?;
    let headword_count = index.len();

    let dict_dir = profile.dictionaries_dir();
    let target_dat = dict_dir.join(format!("thesaurus_{}.dat", language.as_str()));
    let write_dat = resolve_sandboxed_write_path(session.sandbox(), &target_dat)?;
    ensure_dir_no_symlink(&dict_dir)?;
    let backup = FileBackup::capture(&write_dat, MAX_THESAURUS_BYTES)?;

    write_atomic_via_sibling_temp(&write_dat, raw_dat.as_bytes())?;
    match session
        .proof_mut()
        .thesaurus_mut()
        .install_user_thesaurus(language.clone(), raw_dat)
    {
        Ok(()) => {
            session.proof_mut().clear_cache();
            Ok(headword_count)
        }
        Err(err) => {
            backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Removes a user-installed thesaurus from `session` and deletes `<profile>/dictionaries/thesaurus_<lang>.dat`.
pub fn remove_and_delete_user_thesaurus(
    profile: &ProfilePaths,
    language: &LanguageTag,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let key = language.as_str();
    if !session.proof().thesaurus().is_user_installed(key) {
        if session.proof().thesaurus().get(key).is_some() {
            return Err(ProfileError::InvalidData(format!(
                "cannot remove bundled thesaurus pack '{key}'"
            )));
        }
        return Ok(false);
    }

    let dict_dir = profile.dictionaries_dir();
    reject_if_symlink(&dict_dir)?;
    let cand_dat = dict_dir.join(format!("thesaurus_{key}.dat"));
    let resolved_dat = resolve_sandboxed_write_path(session.sandbox(), &cand_dat)?;
    let backup = FileBackup::capture(&resolved_dat, MAX_THESAURUS_BYTES)?;

    if backup.prev_bytes.is_some() {
        std::fs::remove_file(&backup.path)?;
    }

    match session
        .proof_mut()
        .thesaurus_mut()
        .remove_user_thesaurus(language)
    {
        Ok(removed) => {
            session.proof_mut().clear_cache();
            Ok(removed)
        }
        Err(err) => {
            backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Installs a user JSON compliance rule package into `session` and persists it into `<profile>/compliance/<id>.json`.
pub fn install_and_persist_user_compliance_pack(
    profile: &ProfilePaths,
    json_path: &Path,
    session: &mut EditorSession,
) -> Result<CompliancePackInfo, ProfileError> {
    if session.policy().block_user_compliance_packs {
        return Err(ProfileError::InvalidData(
            "user compliance packs are blocked by enterprise policy".to_owned(),
        ));
    }
    let read_path = resolve_sandboxed_read_path(session.sandbox(), json_path)?;
    let bytes = read_bounded_required(&read_path, MAX_COMPLIANCE_PACK_BYTES)?;
    let raw_json = String::from_utf8(bytes).map_err(|_| {
        ProfileError::InvalidData(format!(
            "compliance pack `{}` is not valid UTF-8",
            json_path.display()
        ))
    })?;
    let compiled = rocx_proof::parse_and_compile_pack(&raw_json)
        .map_err(|e| ProfileError::InvalidData(e.to_string()))?;

    let comp_dir = profile.compliance_dir();
    let target_json = comp_dir.join(format!("{}.json", compiled.pack.id));
    let write_json = resolve_sandboxed_write_path(session.sandbox(), &target_json)?;
    ensure_dir_no_symlink(&comp_dir)?;
    let backup = FileBackup::capture(&write_json, MAX_COMPLIANCE_PACK_BYTES)?;
    write_atomic_via_sibling_temp(&write_json, raw_json.as_bytes())?;

    match session
        .proof_mut()
        .install_user_compliance_pack_json(&raw_json)
    {
        Ok(info) => Ok(info),
        Err(err) => {
            backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Removes a user compliance rule package override from `session` and deletes its `<profile>/compliance/<id>.json`
/// (or legacy `<lang>.json`) file if present.
pub fn remove_and_delete_user_compliance_pack_by_id(
    profile: &ProfilePaths,
    pack_id: &str,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    if session.policy().block_user_compliance_packs {
        return Err(ProfileError::InvalidData(
            "user compliance packs are blocked by enterprise policy".to_owned(),
        ));
    }
    let pack = session
        .proof()
        .list_compliance_packs()
        .into_iter()
        .find(|p| p.id == pack_id);
    let info = match pack {
        None => return Ok(false),
        Some(info) if info.source == DictionaryPackSource::Bundled => {
            return Err(ProfileError::InvalidData(format!(
                "cannot remove bundled compliance package '{}'",
                info.id
            )));
        }
        Some(info) if info.source == DictionaryPackSource::Managed || info.locked => {
            return Err(ProfileError::InvalidData(format!(
                "cannot remove managed compliance package '{}'",
                info.id
            )));
        }
        Some(info) => info,
    };

    let comp_dir = profile.compliance_dir();
    reject_if_symlink(&comp_dir)?;
    let cand_by_id = comp_dir.join(format!("{}.json", info.id));
    let resolved_by_id = resolve_sandboxed_write_path(session.sandbox(), &cand_by_id)?;
    let backup_id = FileBackup::capture(&resolved_by_id, MAX_COMPLIANCE_PACK_BYTES)?;
    if backup_id.prev_bytes.is_some() {
        std::fs::remove_file(&backup_id.path)?;
    }

    let mut backup_legacy = None;
    if info.id != info.language {
        let cand_legacy = comp_dir.join(format!("{}.json", info.language));
        let resolved_legacy = resolve_sandboxed_write_path(session.sandbox(), &cand_legacy)?;
        let cap = FileBackup::capture(&resolved_legacy, MAX_COMPLIANCE_PACK_BYTES)?;
        let matches_id = cap.prev_bytes.as_deref().is_some_and(|bytes| {
            std::str::from_utf8(bytes)
                .ok()
                .and_then(|s| rocx_proof::parse_and_compile_pack(s).ok())
                .is_some_and(|c| c.pack.id == info.id)
        });
        if matches_id {
            std::fs::remove_file(&cap.path)?;
            backup_legacy = Some(cap);
        }
    }

    match session
        .proof_mut()
        .remove_user_compliance_pack_by_id(&info.id)
    {
        Ok(removed) => Ok(removed),
        Err(err) => {
            backup_id.rollback();
            if let Some(b) = backup_legacy {
                b.rollback();
            }
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Removes a user compliance rule package override from `session` by language tag (legacy compatibility).
pub fn remove_and_delete_user_compliance_pack(
    profile: &ProfilePaths,
    language: &LanguageTag,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let matching_id = session
        .proof()
        .list_compliance_packs()
        .into_iter()
        .find(|p| p.language == language.as_str() && p.source == DictionaryPackSource::User)
        .or_else(|| {
            session
                .proof()
                .list_compliance_packs()
                .into_iter()
                .find(|p| p.language == language.as_str())
        })
        .map(|p| p.id);
    let Some(pack_id) = matching_id else {
        return Ok(false);
    };
    remove_and_delete_user_compliance_pack_by_id(profile, &pack_id, session)
}

/// Exports an installed compliance rule package as pretty-printed JSON to `dest_path`.
pub fn export_compliance_pack_to_file(
    _profile: &ProfilePaths,
    pack_id: &str,
    dest_path: &Path,
    session: &EditorSession,
) -> Result<PathBuf, ProfileError> {
    let raw_json = session
        .proof()
        .export_compliance_pack_json(pack_id)
        .map_err(|e| ProfileError::InvalidData(e.to_string()))?;
    let write_path = resolve_sandboxed_write_path(session.sandbox(), dest_path)?;
    if let Some(parent) = write_path.parent()
        && !parent.as_os_str().is_empty()
    {
        ensure_dir_no_symlink(parent)?;
    }
    write_atomic_via_sibling_temp(&write_path, raw_json.as_bytes())?;
    Ok(write_path)
}
