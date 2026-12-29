use super::*;

// Format names are shared with the loss dialog. File extensions remain literal.
pub(super) fn localized_filter_label(filter: &FileFilterSpec, locale: Locale) -> String {
    if locale == Locale::En {
        return filter.label.to_owned();
    }
    let cat = rocx_i18n::catalog(locale);
    let key = match filter.label {
        "Supported Documents" => "startScreen.openDocument",
        "Word Template" => "dialogs.masterTemplate.templatePath",
        "OpenDocument Text" => "exportLoss.format.odt",
        "Flat OpenDocument Text" => "exportLoss.format.fodt",
        "Hancom Hangul" => "exportLoss.format.hwpx",
        "Rich Text Format" => "exportLoss.format.rtf",
        "Plain Text" => "exportLoss.format.txt",
        "Web Page (HTML)" => "exportLoss.format.html",
        "EPUB E-Book" => "exportLoss.format.epub",
        "Markdown" | "Markdown Document" => "exportLoss.format.markdown",
        "All Files" => "dialogs.importNotices.filterAll",
        "Mail Merge Data Sources (CSV, TSV, JSON, Excel)" => "nativeDialog.mailMergeData",
        "Concordance Files" => "desktop.applyConcordance",
        "Embedded Attachments & Media" | "Inert Attachments" => "dialogs.mediaOle.title",
        _ => {
            return format!(
                "{} · {}",
                cat.translate("toolbar.file"),
                filter.extensions.join(", ").to_ascii_uppercase()
            );
        }
    };
    cat.translate(key).trim_end_matches('…').to_owned()
}

/// Builds an OS-parented [`rfd::AsyncFileDialog`] configured for `kind`.
pub fn build_async_file_dialog(
    locale: Locale,
    kind: FileDialogKind,
    title: &str,
    default_dir: Option<&Path>,
    default_name: Option<&str>,
    parent: Option<&Window>,
) -> rfd::AsyncFileDialog {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
    for filter in file_filters_for_kind(kind) {
        dialog = dialog.add_filter(localized_filter_label(filter, locale), filter.extensions);
    }
    if let Some(dir) = default_dir
        && dir.is_dir()
    {
        dialog = dialog.set_directory(dir);
    }
    if let Some(name) = default_name
        && !name.is_empty()
    {
        dialog = dialog.set_file_name(name);
    }
    if let Some(win) = parent {
        dialog = dialog.set_parent(win);
    }
    dialog
}

/// Executes `file.open` obeying `session.sandbox()` and updating recent files + template banner state.
pub fn execute_open_file(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    execute_open_file_with_retry(state, path, RetryTier::Standard, false)
}

/// Executes `file.open` using an explicit sandbox resource tier and embedded-media mode.
///
/// On a sandbox worker failure (`TimedOut`, `MemoryLimitExceeded`, `WorkerCrashed`,
/// `SandboxUnavailable`, `ProtocolViolation`), leaves the currently active document untouched,
/// records [`PendingSandboxRetry`] on `state`, and returns [`NativeIoError::SandboxLoadFailed`].
pub fn execute_open_file_with_retry(
    state: &mut DocumentWindowState,
    path: &Path,
    tier: RetryTier,
    skip_embedded_media: bool,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    execute_open_file_internal(state, path, tier, skip_embedded_media, false)
}

/// Executes `file.open` as an untitled, unbound copy obeying `session.sandbox()` without adding to `recent_files`.
pub fn execute_open_file_as_copy(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(NativeIoError::SandboxBlocked(format!(
            "symbolic links are not permitted: {}",
            path.display()
        )));
    }
    execute_open_file_internal(state, path, RetryTier::Standard, false, true)
}

pub(super) fn execute_open_file_internal(
    state: &mut DocumentWindowState,
    path: &Path,
    tier: RetryTier,
    skip_embedded_media: bool,
    open_as_copy: bool,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;

    let mut params = serde_json::Map::new();
    params.insert(
        "path".to_owned(),
        Value::String(resolved.to_string_lossy().into_owned()),
    );
    params.insert(
        "templateMode".to_owned(),
        Value::String("editTemplate".to_owned()),
    );
    if open_as_copy {
        params.insert("openAsCopy".to_owned(), Value::Bool(true));
    }
    params.insert(
        "sandboxTier".to_owned(),
        Value::String(match tier {
            RetryTier::Standard => "standard".to_owned(),
            RetryTier::Elevated => "elevated".to_owned(),
        }),
    );
    params.insert(
        "skipEmbeddedMedia".to_owned(),
        Value::Bool(skip_embedded_media),
    );
    if let Some(tpl_dir) = confined_templates_dir(&state.profile, state.session.sandbox()) {
        params.insert(
            "templatesDir".to_owned(),
            Value::String(tpl_dir.to_string_lossy().into_owned()),
        );
    }

    let cmd_id =
        CommandId::new("file.open").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = match state
        .session
        .execute_command(CommandRequest::new(cmd_id, Value::Object(params)))
    {
        Ok(outcome) => outcome,
        Err(rocx_commands::CommandError::SandboxLoadFailed(sb_err)) => {
            let retry = PendingSandboxRetry {
                path: resolved,
                kind: sb_err.kind,
                detail: sb_err.detail,
                last_tier: tier,
                skip_embedded_media,
            };
            state.pending_sandbox_retry = Some(retry.clone());
            state.dismissed_banners.sandbox_load_failed = false;
            return Err(NativeIoError::SandboxLoadFailed(retry));
        }
        Err(err) => return Err(NativeIoError::Command(err.to_string())),
    };

    state.pending_sandbox_retry = None;
    state.dismissed_banners.sandbox_load_failed = false;
    let _ = sync_profile_custom_dictionary(&state.profile, &mut state.session);
    sync_profile_proofing_settings(&state.settings, &mut state.session);
    state.template_update = parse_template_update_from_outcome(&outcome.data);
    state.dismissed_banners.template_consent = false;
    state.dismissed_banners.lossy_import = false;
    state.close_confirmed = false;
    state.pending_markdown_save = None;
    state.pending_odt_save = None;
    state.last_master_offer_evaluated_doc_id = None;
    state.chrome.active_dialog = crate::state::ActiveDialog::None;

    if !open_as_copy {
        record_recent_file_if_allowed(state, resolved);
    }
    Ok(state.template_update.clone())
}

/// Opens a new document from `Normal.dotx` for the active language (falling back cleanly when sandboxed).
pub fn execute_new_blank_document(state: &mut DocumentWindowState) -> Result<(), NativeIoError> {
    let lang_tag = state.effective_template_lang_tag();
    let tpl_dir_opt =
        confined_templates_dir_for_language(&state.profile, state.session.sandbox(), lang_tag);
    let mut params = Map::new();
    params.insert("lang".to_owned(), Value::String(lang_tag.to_owned()));
    if let Some(tpl_dir) = tpl_dir_opt {
        params.insert(
            "templatesDir".to_owned(),
            Value::String(tpl_dir.to_string_lossy().into_owned()),
        );
    }
    let cmd_id = CommandId::new("file.newFromTemplate")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    if state
        .session
        .execute_command(CommandRequest::new(cmd_id, Value::Object(params)))
        .is_ok()
    {
        finalize_new_document_state(state);
        return Ok(());
    }
    let cmd_id =
        CommandId::new("file.newBlank").map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(cmd_id, json!({})))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    finalize_new_document_state(state);
    Ok(())
}

/// Creates a new untitled document from a `.dotx` template obeying `session.sandbox()`.
pub fn execute_new_from_template(
    state: &mut DocumentWindowState,
    template_path: &Path,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(template_path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id = CommandId::new("file.newFromTemplate")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({ "path": resolved.to_string_lossy() }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    finalize_new_document_state(state);
    Ok(())
}

pub(super) fn finalize_new_document_state(state: &mut DocumentWindowState) {
    let _ = sync_profile_custom_dictionary(&state.profile, &mut state.session);
    sync_profile_proofing_settings(&state.settings, &mut state.session);
    state.template_update = TemplateUpdateOutcome::NoAttachedTemplate;
    state.dismissed_banners = crate::state::BannerDismissals::default();
    state.close_confirmed = false;
    state.pending_markdown_save = None;
    state.pending_odt_save = None;
    state.last_master_offer_evaluated_doc_id = None;
    state.chrome.active_dialog = crate::state::ActiveDialog::None;
}

pub(super) fn parse_save_outcome(data: &Value, fallback_path: PathBuf) -> SaveOutcome {
    let path = data["path"].as_str().map_or(fallback_path, PathBuf::from);
    let synced_from_markdown = data["syncedFromMarkdown"].as_bool().unwrap_or(false);
    let synced_from_odt = data["syncedFromOdt"].as_bool().unwrap_or(false);
    let stripped_categories = data["strippedCategories"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default();
    SaveOutcome {
        path,
        synced_from_markdown,
        synced_from_odt,
        stripped_categories,
    }
}

/// Executes direct `file.save` when bound to `.docx`/`.dotx`/`.md`/`.odt` under `session.sandbox()`,
/// returning detailed post-save metadata.
pub fn execute_save_direct_detailed(
    state: &mut DocumentWindowState,
) -> Result<SaveOutcome, NativeIoError> {
    let Some(source) = state.session.lifecycle().source_path.clone() else {
        return Err(NativeIoError::Command(
            "document requires Save As before saving".to_owned(),
        ));
    };
    let _ = state
        .session
        .sandbox()
        .resolve_write_path(&source)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id =
        CommandId::new("file.save").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = state
        .session
        .execute_command(CommandRequest::new(cmd_id, json!({})))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(parse_save_outcome(&outcome.data, source))
}

/// Executes direct `file.save` when bound to `.docx`/`.dotx`/`.md`/`.odt` under `session.sandbox()`.
pub fn execute_save_direct(state: &mut DocumentWindowState) -> Result<PathBuf, NativeIoError> {
    execute_save_direct_detailed(state).map(|outcome| outcome.path)
}

/// Executes `file.saveAs` obeying `session.sandbox()`, updating recent files, and returning
/// detailed post-save metadata.
pub fn execute_save_as_detailed(
    state: &mut DocumentWindowState,
    path: &Path,
    as_template: bool,
) -> Result<SaveOutcome, NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_write_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let is_dotx = as_template
        || resolved
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("dotx"));
    let format = if is_dotx {
        "dotx"
    } else if is_markdown_path(&resolved) {
        "markdown"
    } else if is_odt_path(&resolved) {
        "odt"
    } else if is_fodt_path(&resolved) {
        "fodt"
    } else if is_hwpx_path(&resolved) {
        "hwpx"
    } else {
        "docx"
    };
    let cmd_id =
        CommandId::new("file.saveAs").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "format": format,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state.dismissed_banners.lossy_import = false;
    let save_outcome = parse_save_outcome(&outcome.data, resolved);
    record_recent_file_if_allowed(state, save_outcome.path.clone());
    Ok(save_outcome)
}

/// Executes `file.saveAs` obeying `session.sandbox()` and updating recent files.
pub fn execute_save_as(
    state: &mut DocumentWindowState,
    path: &Path,
    as_template: bool,
) -> Result<PathBuf, NativeIoError> {
    execute_save_as_detailed(state, path, as_template).map(|outcome| outcome.path)
}

/// Executes non-destructive `file.export` (`.md`, `.odt`, or `.pdf`) obeying `session.sandbox()`.
pub fn execute_export(
    state: &mut DocumentWindowState,
    path: &Path,
    format: &str,
) -> Result<PathBuf, NativeIoError> {
    execute_export_with_replace(state, path, format, true)
}

fn execute_export_with_replace(
    state: &mut DocumentWindowState,
    path: &Path,
    format: &str,
    replace: bool,
) -> Result<PathBuf, NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_write_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id =
        CommandId::new("file.export").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "format": format,
            "replaceExisting": replace,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    let written = outcome.data["path"]
        .as_str()
        .map_or(resolved, PathBuf::from);
    record_desktop_export_telemetry(state, format, &outcome.data);
    Ok(written)
}

pub(super) fn record_desktop_export_telemetry(
    state: &DocumentWindowState,
    target_format: &str,
    data: &Value,
) {
    let diagnostics: rocx_contracts::FidelityDiagnostics = data
        .get("diagnostics")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if !target_format.eq_ignore_ascii_case("pdf") && diagnostics.is_empty() {
        return;
    }
    let page_count = data
        .get("pageCount")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    let source_format = state.session.lifecycle().opened_format.as_str();
    let Some(log_dir) = rocx_recovery::resolve_telemetry_log_dir(Some(state.profile.root())) else {
        return;
    };
    let record = rocx_contracts::TelemetryLogRecord::new(
        rocx_contracts::TelemetryOperation::PdfExport,
        source_format,
        target_format,
        page_count,
        &diagnostics,
    );
    let _ = rocx_recovery::append_telemetry_record(&log_dir, &record);
}

/// Derives the default directory to pre-populate for batch export.
#[must_use]
pub fn default_batch_export_dir(session: &EditorSession) -> Option<PathBuf> {
    session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(Path::parent)
        .filter(|p| p.is_dir())
        .map(Path::to_path_buf)
}

/// Exports the active document into `target_dir` for every selected format ID in [`BATCH_EXPORT_FORMATS`].
pub fn execute_batch_export(
    state: &mut DocumentWindowState,
    target_dir: &Path,
    formats: &[&str],
) -> Result<BatchExportReport, NativeIoError> {
    execute_batch_export_approved(state, target_dir, formats, &[])
}

pub(crate) fn batch_export_targets(
    state: &DocumentWindowState,
    target_dir: &Path,
    formats: &[&str],
) -> Vec<(&'static str, PathBuf)> {
    let lifecycle = state.session.lifecycle();
    let stem = current_doc_stem(
        lifecycle.source_path.as_deref(),
        lifecycle.display_name.as_deref(),
    );
    BATCH_EXPORT_FORMATS
        .iter()
        .filter(|spec| formats.iter().any(|id| id.eq_ignore_ascii_case(spec.id)))
        .map(|spec| (spec.id, target_dir.join(format!("{stem}.{}", spec.ext))))
        .collect()
}

pub(crate) fn execute_batch_export_approved(
    state: &mut DocumentWindowState,
    target_dir: &Path,
    formats: &[&str],
    approved: &[PathBuf],
) -> Result<BatchExportReport, NativeIoError> {
    if formats.is_empty() {
        return Err(NativeIoError::Command(
            "select at least one export format".to_owned(),
        ));
    }
    if !target_dir.is_dir() {
        return Err(NativeIoError::Command(format!(
            "target folder does not exist: {}",
            target_dir.display()
        )));
    }
    let mut report = BatchExportReport::default();
    for (id, dest) in batch_export_targets(state, target_dir, formats) {
        let replace = approved.contains(&dest);
        let result = if state
            .session
            .lifecycle()
            .source_path
            .as_ref()
            .is_some_and(|source| {
                source == &dest
                    || (dest.exists()
                        && source
                            .canonicalize()
                            .is_ok_and(|src| dest.canonicalize().as_ref().ok() == Some(&src)))
            }) {
            Err(NativeIoError::Command(
                rocx_i18n::catalog(state.session.locale())
                    .translate("dialogs.convertMaster.errorOriginalCollision"),
            ))
        } else {
            execute_export_with_replace(state, &dest, id, replace)
        };
        match result {
            Ok(path) => report.written.push(path),
            Err(err) => report
                .errors
                .push((id.to_owned(), format!("{} · {err}", dest.display()))),
        }
    }
    Ok(report)
}

/// Executes `image.insert` obeying `session.sandbox()` and supplying exact image MIME type.
pub fn execute_insert_image(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let content_type = image_mime_for_path(&resolved)?;
    let cmd_id =
        CommandId::new("image.insert").map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "contentType": content_type,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

/// Executes `image.replace` obeying `session.sandbox()` and supplying exact image MIME type.
pub fn execute_replace_image(
    state: &mut DocumentWindowState,
    path: &Path,
    preserve_size: bool,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let content_type = image_mime_for_path(&resolved)?;
    let cmd_id =
        CommandId::new("image.replace").map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "contentType": content_type,
                "preserveSize": preserve_size,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

/// Executes `style.importFromTemplate` obeying `session.sandbox()`.
pub fn execute_import_styles(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id = CommandId::new("style.importFromTemplate")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({ "path": resolved.to_string_lossy() }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

/// Executes `index.applyConcordance` obeying `session.sandbox()`.
pub fn execute_apply_concordance(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<(), NativeIoError> {
    state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id = CommandId::new("index.applyConcordance")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({ "path": path.to_string_lossy() }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

pub(super) fn image_mime_for_path(path: &Path) -> Result<&'static str, NativeIoError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => Ok("image/png"),
        Some("jpg" | "jpeg") => Ok("image/jpeg"),
        Some("gif") => Ok("image/gif"),
        Some("bmp") => Ok("image/bmp"),
        Some("tif" | "tiff") => Ok("image/tiff"),
        Some("webp") => Ok("image/webp"),
        Some("jxl") => Ok("image/jxl"),
        Some("svg") => Ok("image/svg+xml"),
        _ => Err(NativeIoError::InvalidImage(format!(
            "unsupported image extension for `{}`",
            path.display()
        ))),
    }
}

pub(crate) fn confined_templates_dir_for_language(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    lang_tag: &str,
) -> Option<PathBuf> {
    let locale_dir = profile.locale_templates_dir(lang_tag);
    if locale_dir.join("Normal.dotx").is_file()
        && (!sandbox.is_confined() || sandbox.resolve_read_dir(&locale_dir).is_ok())
    {
        return Some(locale_dir);
    }
    confined_templates_dir(profile, sandbox)
}

pub(crate) fn confined_templates_dir(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Option<PathBuf> {
    let dir = profile.templates_dir();
    if !sandbox.is_confined() || sandbox.resolve_read_dir(&dir).is_ok() {
        Some(dir)
    } else {
        None
    }
}

pub(super) fn record_recent_file_if_allowed(state: &mut DocumentWindowState, path: PathBuf) {
    state.settings.record_recent_file(path);
    let settings_path = state.profile.settings_path();
    if !state.session.sandbox().is_confined()
        || state
            .session
            .sandbox()
            .resolve_write_path(&settings_path)
            .is_ok()
    {
        let _ = state.settings.save(&settings_path);
    }
}

pub(super) fn parse_template_update_from_outcome(data: &Value) -> TemplateUpdateOutcome {
    match data["templateUpdate"]["status"].as_str() {
        Some("requiresConsent") => TemplateUpdateOutcome::RequiresUserConsent {
            raw_target: data["templateUpdate"]["target"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            local_path: PathBuf::from(
                data["templateUpdate"]["localPath"]
                    .as_str()
                    .unwrap_or_default(),
            ),
        },
        Some("blocked") => TemplateUpdateOutcome::Blocked {
            raw_target: data["templateUpdate"]["target"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            policy: rocx_contracts::TemplateTargetPolicy::Invalid,
            reason: data["templateUpdate"]["reason"]
                .as_str()
                .unwrap_or("attached template blocked")
                .to_owned(),
        },
        Some("disabled") => TemplateUpdateOutcome::UpdateDisabled,
        _ => TemplateUpdateOutcome::NoAttachedTemplate,
    }
}

/// Builds an [`SdiLaunchSpec`] inheriting the active window's profile, locale, chrome mode,
/// and sandbox confinement (never inheriting parent `--control` server flags).
#[must_use]
pub fn sdi_spec_from_state(state: &DocumentWindowState) -> SdiLaunchSpec {
    let sandbox = state.session.sandbox();
    SdiLaunchSpec {
        profile_dir: state.profile.root().to_path_buf(),
        workspace: state.active_workspace_path().map(Path::to_path_buf),
        open_path: None,
        open_as_copy: None,
        new_from_template: None,
        edit_template: false,
        locale: Some(state.session.locale()),
        chrome_mode: Some(state.chrome.chrome_mode),
        confined: sandbox.is_confined(),
        read_roots: sandbox.read_roots().to_vec(),
        write_roots: sandbox.write_roots().to_vec(),
    }
}

/// Builds safe direct OS process arguments (never shell-interpolated) for spawning an SDI child.
#[must_use]
pub fn build_sdi_args(spec: &SdiLaunchSpec) -> Vec<OsString> {
    let mut args = Vec::new();
    if !spec.profile_dir.as_os_str().is_empty() {
        args.push(OsString::from("--profile-dir"));
        args.push(spec.profile_dir.as_os_str().to_os_string());
    }
    if let Some(ws) = &spec.workspace
        && !ws.as_os_str().is_empty()
    {
        args.push(OsString::from("--workspace"));
        args.push(ws.as_os_str().to_os_string());
    }
    if let Some(locale) = spec.locale {
        args.push(OsString::from("--locale"));
        args.push(OsString::from(locale.bcp47_tag()));
    }
    if let Some(chrome) = spec.chrome_mode {
        args.push(OsString::from("--chrome-mode"));
        let tag = match chrome {
            ChromeMode::ModernRibbon => "modern",
            ChromeMode::ClassicMenus => "classic",
        };
        args.push(OsString::from(tag));
    }
    if spec.confined {
        args.push(OsString::from("--automation-confined"));
        for root in &spec.read_roots {
            if !root.as_os_str().is_empty() {
                args.push(OsString::from("--automation-read-root"));
                args.push(root.as_os_str().to_os_string());
            }
        }
        for root in &spec.write_roots {
            if !root.as_os_str().is_empty() {
                args.push(OsString::from("--automation-write-root"));
                args.push(root.as_os_str().to_os_string());
            }
        }
    }
    if let Some(tpl) = &spec.new_from_template {
        args.push(OsString::from("--new-from-template"));
        args.push(tpl.as_os_str().to_os_string());
    } else if let Some(copy_path) = &spec.open_as_copy {
        args.push(OsString::from("--open-as-copy"));
        args.push(copy_path.as_os_str().to_os_string());
    } else if let Some(path) = &spec.open_path {
        if spec.edit_template {
            args.push(OsString::from("--edit-template"));
        }
        args.push(OsString::from("--"));
        args.push(path.as_os_str().to_os_string());
    }
    args
}

/// Builds a [`std::process::Command`] targeting `exe` with explicit validated arguments.
#[must_use]
pub fn build_sdi_command(exe: &Path, spec: &SdiLaunchSpec) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(build_sdi_args(spec));
    cmd
}

/// Spawns a new independent SDI `rocx` window process via `std::env::current_exe()`.
pub fn spawn_sdi_window(spec: &SdiLaunchSpec) -> Result<u32, NativeIoError> {
    let exe = std::env::current_exe().map_err(|err| NativeIoError::SpawnFailed(err.to_string()))?;
    let mut cmd = build_sdi_command(&exe, spec);
    let child = cmd
        .spawn()
        .map_err(|err| NativeIoError::SpawnFailed(err.to_string()))?;
    Ok(child.id())
}

/// Builds the OS file manager command targeting `path`.
#[must_use]
pub(crate) fn build_open_folder_command(path: &Path) -> Command {
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("explorer");
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path);
    cmd
}

/// Opens an existing non-symlink directory in the platform's native file manager.
pub(crate) fn open_folder_in_file_manager(path: &Path) -> Result<(), NativeIoError> {
    if path.as_os_str().is_empty() {
        return Err(NativeIoError::Command("folder path is empty".to_owned()));
    }
    let meta = std::fs::symlink_metadata(path).map_err(|err| {
        NativeIoError::Command(format!("cannot access folder `{}`: {err}", path.display()))
    })?;
    if meta.file_type().is_symlink() {
        return Err(NativeIoError::SandboxBlocked(format!(
            "refusing to open symlinked folder `{}`",
            path.display()
        )));
    }
    if !meta.is_dir() {
        return Err(NativeIoError::Command(format!(
            "path `{}` is not a directory",
            path.display()
        )));
    }
    let mut cmd = build_open_folder_command(path);
    cmd.spawn().map_err(|err| {
        NativeIoError::Command(format!(
            "failed to launch file manager for `{}`: {err}",
            path.display()
        ))
    })?;
    Ok(())
}

pub(super) fn parse_master_subdoc_raw_path(raw_target: &str) -> Result<PathBuf, String> {
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return Err("Linked subdocument path is empty.".to_owned());
    }
    rocx_store::decode_subdoc_target_to_path(trimmed).map_err(|err| err.to_string())
}

pub(super) fn join_normalized_subdoc_path(base: &Path, relative: &Path) -> PathBuf {
    let mut out = base.to_path_buf();
    for comp in relative.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                let can_pop = matches!(
                    out.components().next_back(),
                    Some(std::path::Component::Normal(_))
                );
                if can_pop {
                    out.pop();
                } else {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolves a subdocument path for two-line menu display (without checking disk existence).
#[must_use]
pub(crate) fn display_path_for_master_subdoc(
    master_source: Option<&Path>,
    raw_target: &str,
) -> PathBuf {
    match parse_master_subdoc_raw_path(raw_target) {
        Ok(path) if path.is_absolute() => path,
        Ok(path) => match master_source
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
        {
            Some(parent) => join_normalized_subdoc_path(parent, &path),
            None => join_normalized_subdoc_path(Path::new(""), &path),
        },
        Err(_) => PathBuf::from(raw_target.trim()),
    }
}

/// Resolves a linked `<w:subDoc>` target path against `master_source`'s parent directory,
/// decodes `file://` URIs, normalizes path separators, and verifies the target file exists.
pub(crate) fn resolve_master_subdoc_target(
    master_source: Option<&Path>,
    raw_target: &str,
) -> Result<PathBuf, String> {
    let parsed = parse_master_subdoc_raw_path(raw_target)?;
    let candidate = if parsed.is_absolute() {
        parsed
    } else {
        let trimmed = raw_target.trim();
        let parent = master_source
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| {
                format!(
                    "Cannot resolve relative subdocument `{trimmed}` because the master document is not saved."
                )
            })?;
        join_normalized_subdoc_path(parent, &parsed)
    };

    if !candidate.exists() {
        return Err(format!(
            "Linked subdocument file not found: {}",
            candidate.display()
        ));
    }
    if !candidate.is_file() {
        return Err(format!(
            "Linked subdocument target is not a file: {}",
            candidate.display()
        ));
    }
    Ok(candidate)
}
