use super::{
    Arc, AuthorIdentity, CliArgs, DesktopSettings, DiscoveryMode, EditorSession, ErrorKind,
    FontRegistry, FormatId, FormatRegistry, ImportOptions, OpenAction, PackageKind, Path, PathBuf,
    PathSandbox, ProfileError, ProfilePaths, ProofError, ResourceLimits, SandboxedDocumentLoader,
    SessionConfig, StartupLoadResult, TemplateOpenMode, TemplateUpdateOutcome, TemplatesConfig,
    VersionStore, VersionStoreConfig, apply_attached_template_on_open,
    collect_document_font_families, load_custom_dictionary,
    load_or_default_normal_template_for_lang, new_document_from_template, read_bounded_required,
    reject_if_symlink, resolve_startup_template_lang_tag,
};

pub(super) fn resolve_sandboxed_read_path(
    sandbox: &PathSandbox,
    path: &Path,
) -> Result<PathBuf, ProfileError> {
    if sandbox.is_confined() {
        sandbox
            .resolve_read_path(path)
            .map_err(|err| ProfileError::UnsafePath {
                path: path.to_path_buf(),
                reason: err.to_string(),
            })
    } else {
        Ok(path.to_path_buf())
    }
}

pub(super) fn resolve_sandboxed_write_path(
    sandbox: &PathSandbox,
    path: &Path,
) -> Result<PathBuf, ProfileError> {
    if sandbox.is_confined() {
        sandbox
            .resolve_write_path(path)
            .map_err(|err| ProfileError::UnsafePath {
                path: path.to_path_buf(),
                reason: err.to_string(),
            })
    } else {
        Ok(path.to_path_buf())
    }
}

/// Opens a document or template at `path` honoring `OpenAction` `.dotx` rules and `<w:attachedTemplate>` inspection.
pub fn open_document_session(
    path: &Path,
    action: OpenAction,
    profile: &ProfilePaths,
    config: SessionConfig,
) -> Result<(EditorSession, TemplateUpdateOutcome), ProfileError> {
    let resolved =
        config
            .sandbox
            .resolve_read_path(path)
            .map_err(|e| ProfileError::UnsafePath {
                path: path.to_path_buf(),
                reason: e.to_string(),
            })?;
    let bytes = read_bounded_required(&resolved, config.resource_limits.max_package_bytes)?;
    let registry = config
        .format_registry
        .clone()
        .unwrap_or_else(|| Arc::new(FormatRegistry::with_builtin_codecs()));
    let ext = path.extension().and_then(|s| s.to_str());
    let template_open_mode = match action {
        OpenAction::EditTemplate | OpenAction::OpenAsCopy => TemplateOpenMode::EditTemplate,
        OpenAction::Blank | OpenAction::CliOpen | OpenAction::NewFromTemplate => {
            TemplateOpenMode::OpenAsNewDocument
        }
    };
    let opts = ImportOptions {
        limits: config.resource_limits,
        template_open_mode,
        source_path: Some(path.to_path_buf()),
        ..ImportOptions::default()
    };
    let mut result = registry
        .import_with_auto_detect(&bytes, ext, None, &opts)
        .map_err(|e| ProfileError::Engine(e.to_string()))?;

    let template_update = if result.package.package_kind().is_document() {
        let trusted_dir = resolve_confined_templates_dir(profile, &config.sandbox);
        apply_attached_template_on_open(
            &mut result.package,
            trusted_dir.as_deref().unwrap_or_else(|| Path::new("")),
            &config.resource_limits,
            false,
        )
        .map_err(|e| ProfileError::Engine(e.to_string()))?
    } else {
        TemplateUpdateOutcome::NoAttachedTemplate
    };

    if let Some(fonts) = config.font_registry.as_ref()
        && fonts.mode() == DiscoveryMode::BundledAndSystem
    {
        let doc_fonts = collect_document_font_families(&result.package);
        let _ = fonts.prewarm_families(&doc_fonts);
        let _ = fonts.spawn_background_system_registration(Vec::new());
    }

    let session_source_path = if matches!(action, OpenAction::OpenAsCopy)
        || (matches!(result.format, FormatId::Dotx | FormatId::Dotm)
            && result.package.package_kind() == PackageKind::Document)
    {
        None
    } else {
        Some(path.to_path_buf())
    };
    let mut session = EditorSession::from_import_result_with_bytes(
        result,
        session_source_path,
        Some(bytes),
        config,
    )
    .map_err(|e| ProfileError::Engine(e.to_string()))?;
    sync_profile_custom_dictionary(profile, &mut session)?;
    sync_profile_user_dictionaries(profile, &mut session)?;
    if session.markup_mode() == rocx_contracts::MarkupViewMode::NoMarkup
        && !rocx_store::list_comments(session.package()).is_empty()
    {
        session.set_markup_mode(rocx_contracts::MarkupViewMode::SimpleMarkup);
    }
    Ok((session, template_update))
}

/// Initializes the startup [`EditorSession`] from CLI arguments, profile templates, and automation sandbox roots.
pub fn load_startup_session(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
) -> Result<StartupLoadResult, ProfileError> {
    load_startup_session_with_recovery(cli, profile, settings, None)
}

/// Resolves the local profile [`VersionStore`] when `<profile>/versions` is permitted by `sandbox`
/// and passes symlink/directory safety validation.
#[must_use]
pub fn resolve_version_store(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Option<Arc<VersionStore>> {
    if reject_if_symlink(profile.root()).is_err() {
        return None;
    }
    let versions_dir = profile.versions_dir();
    let write_probe = versions_dir.join(".sandbox-probe");
    if sandbox.resolve_write_path(&write_probe).is_err() {
        return None;
    }
    VersionStore::new(VersionStoreConfig::with_versions_root(versions_dir))
        .ok()
        .map(Arc::new)
}

/// Resolves the active reviewer [`AuthorIdentity`] from `settings.reviewer_author`,
/// falling back to the OS username environment variable and finally `"Author"`.
#[must_use]
pub fn resolve_default_author(settings: &DesktopSettings) -> AuthorIdentity {
    resolve_default_author_with_env(settings, |key| std::env::var(key).ok())
}

pub(super) fn resolve_default_author_with_env<F>(
    settings: &DesktopSettings,
    mut read_env: F,
) -> AuthorIdentity
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(configured) = settings.reviewer_author.as_deref()
        && let Ok(author) = AuthorIdentity::new(configured, None)
    {
        return author;
    }
    #[cfg(target_os = "windows")]
    const ENV_KEYS: &[&str] = &["USERNAME", "USER", "LOGNAME"];
    #[cfg(not(target_os = "windows"))]
    const ENV_KEYS: &[&str] = &["USER", "LOGNAME", "USERNAME"];
    for key in ENV_KEYS {
        if let Some(candidate) = read_env(key)
            && let Ok(author) = AuthorIdentity::new(candidate, None)
        {
            return author;
        }
    }
    AuthorIdentity {
        name: "Author".to_owned(),
        initials: "A".to_owned(),
    }
}

/// Initializes the startup [`EditorSession`] with an optional [`rocx_recovery::RecoveryHandle`].
pub fn load_startup_session_with_recovery(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    recovery: Option<rocx_recovery::RecoveryHandle>,
) -> Result<StartupLoadResult, ProfileError> {
    load_startup_session_with_fonts(
        cli,
        profile,
        settings,
        recovery,
        Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)),
    )
}

/// Initializes the startup [`EditorSession`] using a caller-supplied shared [`FontRegistry`].
pub fn load_startup_session_with_fonts(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    recovery: Option<rocx_recovery::RecoveryHandle>,
    font_registry: Arc<FontRegistry>,
) -> Result<StartupLoadResult, ProfileError> {
    load_startup_session_with_registries(
        cli,
        profile,
        settings,
        recovery,
        font_registry,
        None,
        None,
    )
}

/// Initializes the startup [`EditorSession`] using caller-supplied shared [`FontRegistry`],
/// optional [`FormatRegistry`], and optional [`SandboxedDocumentLoader`].
pub fn load_startup_session_with_registries(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    recovery: Option<rocx_recovery::RecoveryHandle>,
    font_registry: Arc<FontRegistry>,
    format_registry: Option<Arc<FormatRegistry>>,
    sandbox_loader: Option<Arc<SandboxedDocumentLoader>>,
) -> Result<StartupLoadResult, ProfileError> {
    let (sandbox, sandbox_active) = build_startup_sandbox(cli)?;
    let version_store = resolve_version_store(profile, &sandbox);
    let author = resolve_default_author(settings);
    let discovery_mode = font_registry.mode();
    let config = SessionConfig {
        font_registry: Some(Arc::clone(&font_registry)),
        discovery_mode,
        format_registry,
        sandbox_loader,
        locale: cli.locale.unwrap_or(settings.locale),
        chrome_mode: cli.chrome_mode.unwrap_or(settings.chrome_mode),
        view_mode: settings.view_mode,
        page_spread_mode: settings.page_spread_mode,
        hide_whitespace: settings.hide_whitespace,
        ui_theme_preference: settings.ui_theme_preference,
        dark_canvas: settings.dark_canvas,
        show_gridlines: settings.show_gridlines,
        snap_to_grid: settings.snap_to_grid,
        show_baseline_grid: settings.show_baseline_grid,
        show_boundaries: settings.show_boundaries,
        grid_config: settings.grid_config.sanitized(),
        ui_scale: settings.ui_scale.sanitized(),
        show_style_spotlight: settings.show_style_spotlight,
        show_language_tags: settings.show_language_tags,
        ribbon_collapsed: settings.ribbon_collapsed,
        word_count_method: settings.word_count_method,
        resource_limits: ResourceLimits::DEFAULT,
        recovery,
        sandbox,
        author,
        version_store,
        ..SessionConfig::default()
    };

    if let Some(tpl_path) = &cli.new_from_template {
        let (mut session, template_update) =
            open_document_session(tpl_path, OpenAction::NewFromTemplate, profile, config)?;
        sync_profile_proofing_settings(settings, &mut session);
        return Ok(StartupLoadResult {
            session,
            template_update,
            sandbox_active,
        });
    }

    if let Some(copy_path) = &cli.open_as_copy {
        let (mut session, template_update) =
            open_document_session(copy_path, OpenAction::OpenAsCopy, profile, config)?;
        sync_profile_proofing_settings(settings, &mut session);
        return Ok(StartupLoadResult {
            session,
            template_update,
            sandbox_active,
        });
    }

    if let Some(open_path) = &cli.open_path {
        let action = if cli.edit_template {
            OpenAction::EditTemplate
        } else {
            OpenAction::CliOpen
        };
        let (mut session, template_update) =
            open_document_session(open_path, action, profile, config)?;
        sync_profile_proofing_settings(settings, &mut session);
        return Ok(StartupLoadResult {
            session,
            template_update,
            sandbox_active,
        });
    }

    let startup_lang =
        resolve_startup_template_lang_tag(cli.locale, settings.locale, settings.measurement_system);
    let templates_cfg =
        match resolve_confined_templates_dir_for_lang(profile, &config.sandbox, startup_lang) {
            Some(dir) => TemplatesConfig::with_dir(dir),
            None => TemplatesConfig {
                templates_dir: None,
                normal_template_filename: "Normal.dotx".to_owned(),
            },
        };
    let (tpl, _warnings) = load_or_default_normal_template_for_lang(
        &templates_cfg,
        startup_lang,
        &config.resource_limits,
    )
    .map_err(|e| ProfileError::Engine(e.to_string()))?;
    let pkg = new_document_from_template(&tpl, None, true)
        .map_err(|e| ProfileError::Engine(e.to_string()))?;
    if font_registry.mode() == DiscoveryMode::BundledAndSystem {
        let doc_fonts = collect_document_font_families(&pkg);
        let _ = font_registry.prewarm_families(&doc_fonts);
        let _ = font_registry.spawn_background_system_registration(Vec::new());
    }
    let mut session = EditorSession::from_package(pkg, None, config)
        .map_err(|e| ProfileError::Engine(e.to_string()))?;
    sync_profile_custom_dictionary(profile, &mut session)?;
    sync_profile_user_dictionaries(profile, &mut session)?;
    sync_profile_proofing_settings(settings, &mut session);
    if session.markup_mode() == rocx_contracts::MarkupViewMode::NoMarkup
        && !rocx_store::list_comments(session.package()).is_empty()
    {
        session.set_markup_mode(rocx_contracts::MarkupViewMode::SimpleMarkup);
    }
    Ok(StartupLoadResult {
        session,
        template_update: TemplateUpdateOutcome::NoAttachedTemplate,
        sandbox_active,
    })
}

pub(super) fn resolve_confined_templates_dir_for_lang(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    lang_tag: &str,
) -> Option<PathBuf> {
    let locale_dir = profile.locale_templates_dir(lang_tag);
    let locale_normal = locale_dir.join("Normal.dotx");
    if std::fs::symlink_metadata(&locale_normal).is_ok() {
        if !sandbox.is_confined() {
            return Some(locale_dir);
        }
        if let Ok(resolved) = sandbox.resolve_read_dir(&locale_dir) {
            return Some(strip_verbatim_disk_prefix(resolved));
        }
    }
    resolve_confined_templates_dir(profile, sandbox)
}

pub(super) fn resolve_confined_templates_dir(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Option<PathBuf> {
    let dir = profile.templates_dir();
    if !sandbox.is_confined() {
        return Some(dir);
    }
    sandbox
        .resolve_read_dir(&dir)
        .ok()
        .map(strip_verbatim_disk_prefix)
}

pub(super) fn strip_verbatim_disk_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            && let Some(s) = path.to_str()
            && s.len() < 248
            && let Some(rest) = s.strip_prefix(r"\\?\")
        {
            return PathBuf::from(rest);
        }
    }
    path
}

pub fn build_startup_sandbox(cli: &CliArgs) -> Result<(PathSandbox, bool), ProfileError> {
    if !cli.automation_confined
        && cli.automation_read_roots.is_empty()
        && cli.automation_write_roots.is_empty()
    {
        return Ok((PathSandbox::unrestricted(), false));
    }
    let sandbox = PathSandbox::confined(
        cli.automation_read_roots.clone(),
        cli.automation_write_roots.clone(),
    );
    Ok((sandbox, true))
}

pub fn sync_profile_custom_dictionary(
    profile: &ProfilePaths,
    session: &mut EditorSession,
) -> Result<(), ProfileError> {
    let dict_path = profile.custom_dictionary_path();
    let resolved = if session.sandbox().is_confined() {
        let Ok(path) = session.sandbox().resolve_read_path(&dict_path) else {
            return Ok(());
        };
        path
    } else {
        dict_path
    };
    let dict = load_custom_dictionary(&resolved)?;
    for word in dict.words() {
        let _ = session.proof_mut().custom_dictionary_mut().add(word);
    }
    Ok(())
}

pub(super) fn map_proof_pack_error(dir: &Path, err: ProofError) -> ProfileError {
    let msg = err.to_string();
    if msg.contains("symlink") || msg.contains("symbolic link") {
        ProfileError::UnsafePath {
            path: dir.to_path_buf(),
            reason: msg,
        }
    } else {
        ProfileError::InvalidData(msg)
    }
}

/// Auto-loads user `.aff`/`.dic`, `hyph_*.pat`/`.dic`, and `thesaurus_*.dat` packs from `<profile>/dictionaries/`.
pub fn sync_profile_user_dictionaries(
    profile: &ProfilePaths,
    session: &mut EditorSession,
) -> Result<(), ProfileError> {
    let dir = profile.dictionaries_dir();
    reject_if_symlink(&dir)?;
    match std::fs::symlink_metadata(&dir) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(ProfileError::Io(err)),
    }
    let resolved_dir = if session.sandbox().is_confined() {
        let Ok(resolved) = session.sandbox().resolve_read_dir(&dir) else {
            return Ok(());
        };
        strip_verbatim_disk_prefix(resolved)
    } else {
        dir.clone()
    };

    let _ = session
        .proof_mut()
        .load_user_dictionaries_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    let loaded_pats = session
        .proof_mut()
        .hyphenators_mut()
        .load_user_patterns_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    let loaded_thes = session
        .proof_mut()
        .thesaurus_mut()
        .load_user_thesauri_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    if !loaded_pats.is_empty() || !loaded_thes.is_empty() {
        session.proof_mut().clear_cache();
    }
    sync_profile_user_compliance_packs(profile, session)?;
    Ok(())
}

/// Auto-loads user `*.json` compliance rule packages from `<profile>/compliance/`.
pub fn sync_profile_user_compliance_packs(
    profile: &ProfilePaths,
    session: &mut EditorSession,
) -> Result<(), ProfileError> {
    let dir = profile.compliance_dir();
    reject_if_symlink(&dir)?;
    match std::fs::symlink_metadata(&dir) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(ProfileError::Io(err)),
    }
    let resolved_dir = if session.sandbox().is_confined() {
        let Ok(resolved) = session.sandbox().resolve_read_dir(&dir) else {
            return Ok(());
        };
        strip_verbatim_disk_prefix(resolved)
    } else {
        dir.clone()
    };
    let _ = session
        .proof_mut()
        .load_user_compliance_packs_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    Ok(())
}

/// Synchronizes persisted grammar/style, compliance, and LanguageTool settings into `session.proof_mut()`.
pub fn sync_profile_proofing_settings(settings: &DesktopSettings, session: &mut EditorSession) {
    let mut clean = settings.clone();
    clean.sanitize_proofing_settings();
    session.proof_mut().set_rule_config(clean.proofing_rules);
    session.proof_mut().set_compliance_config(clean.compliance);
    let _ = session
        .proof_mut()
        .set_languagetool_config(clean.languagetool);
}

/// Synchronizes non-secret Zotero config, owner-only Web API key, and profile dir into `session`.
pub fn sync_profile_zotero_settings(
    settings: &DesktopSettings,
    profile_dir: &Path,
    session: &mut EditorSession,
) {
    let mut clean = settings.clone();
    clean.sanitize_zotero_settings();
    session.set_zotero_config(clean.zotero);
    session.set_zotero_api_key(crate::zotero_secrets::load_zotero_api_key(profile_dir));
    session.set_zotero_profile_dir(Some(profile_dir.to_path_buf()));
}
