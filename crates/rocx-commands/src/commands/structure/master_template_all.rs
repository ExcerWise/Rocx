use super::{
    BTreeSet, CommandError, EditorSession, FormatId, ImportOptions, MAX_MASTER_SUBDOCS,
    MasterSplitSpec, MasterTemplateSource, OoxmlNode, OoxmlPackage, PackageKind, StoreRejection,
    SubdocApplyTarget, TemplateApplyOptions, TemplateOpenMode, TransactionOptions, Value,
    apply_template_package_with_options, build_master_document_from_splits, check_master_writable,
    enabled_state, json, list_master_subdocs, list_styles, localized_disabled, obj_or_empty,
    opt_bool, opt_str, package_has_subdocs, parse_master_folder_layout, read_bounded_file,
    reject_unknown_keys, req_str, resolve_read_str, resolve_subdoc_candidate_path,
};

pub(super) fn parse_split_start_blocks(
    map: &serde_json::Map<String, Value>,
    movable_len: usize,
) -> Result<Vec<usize>, CommandError> {
    let raw = map
        .get("splitStartBlocks")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            CommandError::BadRequest("missing required array `splitStartBlocks`".to_owned())
        })?;
    if raw.is_empty() {
        return Err(CommandError::BadRequest(
            "`splitStartBlocks` must contain at least one split block index".to_owned(),
        ));
    }
    if raw.len() > MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document chapter count cannot exceed {MAX_MASTER_SUBDOCS}"
        )));
    }
    let mut out = Vec::with_capacity(raw.len());
    for (i, item) in raw.iter().enumerate() {
        let n = item.as_u64().ok_or_else(|| {
            CommandError::BadRequest(
                "`splitStartBlocks` items must be non-negative integers".to_owned(),
            )
        })?;
        let idx = usize::try_from(n).map_err(|_| {
            CommandError::BadRequest("`splitStartBlocks` item exceeds usize".to_owned())
        })?;
        if idx >= movable_len {
            return Err(CommandError::BadRequest(format!(
                "splitStartBlocks[{i}] ({idx}) is out of range for {movable_len} body blocks"
            )));
        }
        if let Some(&prev) = out.last()
            && idx <= prev
        {
            return Err(CommandError::BadRequest(format!(
                "`splitStartBlocks` must be strictly increasing (index {i}: {idx} <= {prev})"
            )));
        }
        out.push(idx);
    }
    Ok(out)
}

pub(super) fn parse_opt_subdoc_filenames(
    map: &serde_json::Map<String, Value>,
    expected_len: usize,
) -> Result<Option<Vec<String>>, CommandError> {
    match map.get("subdocFilenames") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            if arr.len() != expected_len {
                return Err(CommandError::BadRequest(format!(
                    "`subdocFilenames` length ({}) must match `splitStartBlocks` length ({expected_len})",
                    arr.len()
                )));
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or_else(|| {
                    CommandError::BadRequest("`subdocFilenames` items must be strings".to_owned())
                })?;
                out.push(s.to_owned());
            }
            Ok(Some(out))
        }
        Some(_) => Err(CommandError::BadRequest(
            "`subdocFilenames` must be an array of strings or null".to_owned(),
        )),
    }
}

pub(super) fn ensure_dir_not_symlink(
    dir: &std::path::Path,
    label: &str,
) -> Result<(), CommandError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CommandError::SandboxViolation(format!(
                    "{label} `{}` cannot be a symlink",
                    dir.display()
                )));
            }
            if !meta.is_dir() {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    format!("{label} `{}` is not a directory", dir.display()),
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(CommandError::Io(rocx_io::IoError::InvalidInput(format!(
            "unable to inspect {label} `{}`: {err}",
            dir.display()
        )))),
    }
}

pub(super) fn normalized_existing_or_joined(path: &std::path::Path) -> std::path::PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if let Some(parent) = path.parent()
        && let Some(name) = path.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
}

pub(super) fn paths_refer_to_same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    let na = normalized_existing_or_joined(a);
    let nb = normalized_existing_or_joined(b);
    if na == nb {
        return true;
    }
    #[cfg(windows)]
    {
        na.to_string_lossy()
            .eq_ignore_ascii_case(&nb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(super) fn validate_output_file_target(
    session: &EditorSession,
    path: &std::path::Path,
    overwrite_existing: bool,
) -> Result<(), CommandError> {
    let _ = session.sandbox().resolve_write_path(path)?;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CommandError::SandboxViolation(format!(
                    "write target `{}` cannot be a symlink",
                    path.display()
                )));
            }
            if meta.is_dir() {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    format!("write target `{}` is a directory", path.display()),
                )));
            }
            if !overwrite_existing {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    format!("output file already exists: `{}`", path.display()),
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(CommandError::Io(rocx_io::IoError::InvalidInput(format!(
            "unable to inspect `{}`: {err}",
            path.display()
        )))),
    }
}

pub(super) fn exec_master_convert_to_master(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "targetDir",
            "folderLayout",
            "subfolderName",
            "masterFilename",
            "prefix",
            "splitStartBlocks",
            "keepPreambleInMaster",
            "overwriteExisting",
            "subdocFilenames",
        ],
    )?;

    if package_has_subdocs(session.package()) || session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "document is already a master document".to_owned(),
        )));
    }

    let raw_target_dir = req_str(map, "targetDir")?.trim();
    if raw_target_dir.is_empty() {
        return Err(CommandError::BadRequest(
            "`targetDir` must not be empty".to_owned(),
        ));
    }
    let raw_target_path = std::path::Path::new(raw_target_dir);
    ensure_dir_not_symlink(raw_target_path, "targetDir")?;
    let probe_path = raw_target_path.join(".__master_convert_probe__.docx");
    let resolved_probe = session.sandbox().resolve_write_path(&probe_path)?;
    let safe_target_dir = resolved_probe
        .parent()
        .ok_or_else(|| CommandError::BadRequest("invalid `targetDir`".to_owned()))?
        .to_path_buf();

    let folder_layout = parse_master_folder_layout(opt_str(map, "folderLayout")?)?;
    let subfolder_name = opt_str(map, "subfolderName")?.unwrap_or("");
    let master_filename = req_str(map, "masterFilename")?;
    let prefix = opt_str(map, "prefix")?.unwrap_or("");
    let keep_preamble = opt_bool(map, "keepPreambleInMaster")?.unwrap_or(true);
    let overwrite_existing = opt_bool(map, "overwriteExisting")?.unwrap_or(false);

    let movable_len = {
        let body =
            super::super::outline::find_body_element(session.package()).ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(
                    "document body missing".to_owned(),
                ))
            })?;
        let raw_len = super::super::outline::body_movable_len(body);
        body.children[..raw_len]
            .iter()
            .filter_map(OoxmlNode::as_element)
            .count()
    };
    if movable_len == 0 {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "document has no body blocks to split".to_owned(),
        )));
    }

    let split_starts = parse_split_start_blocks(map, movable_len)?;
    let subdoc_filenames = parse_opt_subdoc_filenames(map, split_starts.len())?;
    let segment_headings = super::super::master_convert::extract_segment_headings_for_blocks(
        session.package(),
        &split_starts,
    );
    let planned = super::super::master_convert::derive_master_conversion_paths_with_overrides(
        &safe_target_dir,
        folder_layout,
        subfolder_name,
        prefix,
        master_filename,
        &segment_headings,
        subdoc_filenames.as_deref(),
    )?;

    if let Some(source_path) = session.lifecycle().source_path.as_deref() {
        let collides = std::iter::once(planned.master_path.as_path())
            .chain(planned.subdocs.iter().map(|s| s.full_path.as_path()))
            .any(|candidate| paths_refer_to_same_file(source_path, candidate));
        if collides {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "conversion output path cannot overwrite the active source document".to_owned(),
            )));
        }
    }

    ensure_dir_not_symlink(&planned.master_dir, "masterDir")?;
    ensure_dir_not_symlink(&planned.subdoc_dir, "subdocDir")?;
    validate_output_file_target(session, &planned.master_path, overwrite_existing)?;
    for sub in &planned.subdocs {
        validate_output_file_target(session, &sub.full_path, overwrite_existing)?;
    }

    for dir in [&planned.master_dir, &planned.subdoc_dir] {
        std::fs::create_dir_all(dir).map_err(|err| {
            CommandError::Io(rocx_io::IoError::InvalidInput(format!(
                "unable to create directory `{}`: {err}",
                dir.display()
            )))
        })?;
        ensure_dir_not_symlink(dir, "output directory")?;
    }

    let specs: Vec<MasterSplitSpec> = split_starts
        .iter()
        .enumerate()
        .map(|(i, &start_block_idx)| MasterSplitSpec {
            start_block_idx,
            end_block_idx: split_starts.get(i + 1).copied().unwrap_or(movable_len),
            target_uri: planned.subdocs[i].relative_uri.clone(),
        })
        .collect();

    let bundle = build_master_document_from_splits(session.package(), &specs, keep_preamble)?;

    let mut written_subdoc_paths = Vec::with_capacity(bundle.subdocuments.len());
    for (sub_doc, planned_sub) in bundle.subdocuments.iter().zip(&planned.subdocs) {
        let sub_bytes = sub_doc.package.to_bytes()?;
        let written = crate::sandbox::write_atomic_bytes(
            session.sandbox(),
            &planned_sub.full_path,
            &sub_bytes,
        )?;
        written_subdoc_paths.push(written.to_string_lossy().into_owned());
    }
    let master_bytes = bundle.master_package.to_bytes()?;
    let written_master =
        crate::sandbox::write_atomic_bytes(session.sandbox(), &planned.master_path, &master_bytes)?;

    Ok((
        false,
        json!({
            "masterPath": written_master.to_string_lossy(),
            "subdocPaths": written_subdoc_paths,
            "subdocCount": bundle.subdocuments.len(),
            "preambleBlocks": bundle.preamble_block_count,
        }),
    ))
}

pub(super) fn can_master_apply_template_to_all(
    session: &EditorSession,
) -> super::super::CanExecuteState {
    if session.is_viewing_mode() {
        return localized_disabled(session, "disabledReason.viewing");
    }
    if let Err(err) = check_master_writable(session.package()) {
        let key = match err {
            CommandError::Rejected(StoreRejection::TrackedChangesUnsupported) => {
                "disabledReason.trackedOnly"
            }
            _ => "disabledReason.viewing",
        };
        return localized_disabled(session, key);
    }
    if !session.is_master_expanded() && list_master_subdocs(session.package()).is_empty() {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

pub(super) fn load_master_template_source(
    session: &EditorSession,
    raw_template_path: Option<&str>,
) -> Result<MasterTemplateSource, CommandError> {
    let Some(raw) = raw_template_path else {
        return Ok(MasterTemplateSource {
            pkg: session.package().clone(),
            resolved_path: None,
            is_dotx: false,
        });
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::BadRequest(
            "`templatePath` must not be empty".to_owned(),
        ));
    }
    let path = resolve_read_str(session, trimmed)?;
    let bytes = read_bounded_file(&path, session.resource_limits().max_package_bytes)?;
    let registry = session.format_registry_arc();
    let ext = path.extension().and_then(|s| s.to_str());
    let fmt = registry.detect_format(&bytes, ext, None).ok_or_else(|| {
        CommandError::BadRequest(format!(
            "unable to recognize template format for `{}`",
            path.display()
        ))
    })?;
    if !matches!(
        fmt,
        FormatId::Dotx | FormatId::Docx | FormatId::Dotm | FormatId::Docm
    ) {
        return Err(CommandError::BadRequest(format!(
            "template `{}` must be a .dotx, .dotm, .docx, or .docm OOXML package (got `{}`)",
            path.display(),
            fmt.as_str()
        )));
    }
    let import_opts = ImportOptions {
        limits: *session.resource_limits(),
        source_path: Some(path.clone()),
        template_open_mode: TemplateOpenMode::EditTemplate,
        ..ImportOptions::default()
    };
    let sandboxed = session.import_via_sandbox_or_custom(
        &fmt,
        &bytes,
        &import_opts,
        &rocx_sandbox::SandboxPolicy::standard(),
    )?;
    let is_dotx = matches!(fmt, FormatId::Dotx | FormatId::Dotm)
        && sandboxed.import.package.package_kind().is_template();
    Ok(MasterTemplateSource {
        pkg: sandboxed.import.package,
        resolved_path: Some(path),
        is_dotx,
    })
}

pub(super) fn collect_subdoc_apply_targets(session: &EditorSession) -> Vec<SubdocApplyTarget> {
    if session.is_master_expanded() {
        return session
            .master_expansion_state()
            .entries
            .iter()
            .map(|e| SubdocApplyTarget {
                rel_id: e.rel_id.clone(),
                target_path: e.target_path.clone(),
                locked: e.locked,
                dirty: e.dirty,
            })
            .collect();
    }
    list_master_subdocs(session.package())
        .into_iter()
        .map(|e| SubdocApplyTarget {
            rel_id: e.rel_id,
            target_path: e.target_path,
            locked: false,
            dirty: false,
        })
        .collect()
}

pub(super) fn style_id_set(pkg: &OoxmlPackage) -> BTreeSet<String> {
    list_styles(pkg).into_iter().map(|s| s.style_id).collect()
}

pub(super) fn accumulate_template_style_counts(
    before_ids: &BTreeSet<String>,
    report: &rocx_store::StyleImportReport,
    styles_imported: &mut usize,
    styles_updated: &mut usize,
) {
    for id in &report.imported_style_ids {
        if before_ids.contains(id) {
            *styles_updated += 1;
        } else {
            *styles_imported += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_template_to_one_subdoc(
    session: &EditorSession,
    entry: &SubdocApplyTarget,
    source: &MasterTemplateSource,
    opts: &TemplateApplyOptions,
    master_canon: Option<&std::path::Path>,
    updated_subdocs: &mut Vec<String>,
    skipped_locked: &mut Vec<String>,
    failed_subdocs: &mut Vec<Value>,
    styles_imported: &mut usize,
    styles_updated: &mut usize,
) -> Option<OoxmlPackage> {
    if entry.locked || session.subdoc_lock_state(&entry.rel_id) {
        skipped_locked.push(entry.target_path.clone());
        return None;
    }

    let push_fail = |failed: &mut Vec<Value>, err: String| {
        failed.push(json!({
            "target": entry.target_path,
            "error": err,
        }));
    };

    let sub_path = match resolve_subdoc_candidate_path(session, &entry.target_path) {
        Ok(p) => p,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };

    match std::fs::symlink_metadata(&sub_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                push_fail(
                    failed_subdocs,
                    format!(
                        "subdocument path `{}` cannot be a symlink",
                        sub_path.display()
                    ),
                );
                return None;
            }
            if meta.permissions().readonly() {
                skipped_locked.push(entry.target_path.clone());
                return None;
            }
        }
        Err(err) => {
            push_fail(
                failed_subdocs,
                format!("unable to inspect `{}`: {err}", sub_path.display()),
            );
            return None;
        }
    }

    if let Err(err) = session.sandbox().resolve_write_path(&sub_path) {
        push_fail(failed_subdocs, err.to_string());
        return None;
    }

    if master_canon.is_some_and(|mc| mc == sub_path.as_path()) {
        push_fail(
            failed_subdocs,
            format!(
                "cyclic subdocument reference detected: `{}`",
                entry.target_path
            ),
        );
        return None;
    }

    let bytes = match read_bounded_file(&sub_path, session.resource_limits().max_package_bytes) {
        Ok(b) => b,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    let (mut sub_pkg, _) = match OoxmlPackage::from_bytes(&bytes, session.resource_limits()) {
        Ok(parsed) => parsed,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    if sub_pkg.package_kind() != PackageKind::Document {
        push_fail(
            failed_subdocs,
            format!(
                "subdocument `{}` is not a Word document package",
                entry.target_path
            ),
        );
        return None;
    }
    if check_master_writable(&sub_pkg).is_err() {
        skipped_locked.push(entry.target_path.clone());
        return None;
    }

    let before_ids = style_id_set(&sub_pkg);
    let report = match apply_template_package_with_options(
        &mut sub_pkg,
        &source.pkg,
        source.resolved_path.as_deref(),
        opts,
    ) {
        Ok(r) => r,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    let out_bytes = match sub_pkg.to_bytes() {
        Ok(b) => b,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    if let Err(err) = crate::sandbox::write_atomic_bytes(session.sandbox(), &sub_path, &out_bytes) {
        push_fail(failed_subdocs, err.to_string());
        return None;
    }

    accumulate_template_style_counts(&before_ids, &report, styles_imported, styles_updated);
    updated_subdocs.push(entry.target_path.clone());
    Some(sub_pkg)
}

pub(super) fn exec_master_apply_template_to_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    check_master_writable(session.package())?;
    reject_unknown_keys(
        map,
        &[
            "templatePath",
            "overwriteExistingStyles",
            "copyTheme",
            "applyPageSetup",
            "attachTemplate",
            "updateStylesOnOpen",
            "applyToMaster",
        ],
    )?;

    let targets = collect_subdoc_apply_targets(session);
    if targets.is_empty() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "master document has no linked subdocuments".to_owned(),
        )));
    }

    let raw_template_path = opt_str(map, "templatePath")?;
    let overwrite_existing_styles = opt_bool(map, "overwriteExistingStyles")?.unwrap_or(true);
    let copy_theme = opt_bool(map, "copyTheme")?.unwrap_or(true);
    let apply_page_setup = opt_bool(map, "applyPageSetup")?.unwrap_or(false);
    let attach_template_opt = opt_bool(map, "attachTemplate")?;
    let update_styles_on_open = opt_bool(map, "updateStylesOnOpen")?;
    let apply_to_master = opt_bool(map, "applyToMaster")?.unwrap_or(raw_template_path.is_some());

    let source = load_master_template_source(session, raw_template_path)?;
    let attach_template_rel = if source.resolved_path.is_some() {
        attach_template_opt.unwrap_or(source.is_dotx)
    } else {
        false
    };
    let opts = TemplateApplyOptions {
        overwrite_existing_styles,
        import_doc_defaults: overwrite_existing_styles,
        copy_theme,
        apply_page_setup,
        attach_template_rel,
        update_styles_on_open,
    };

    let mut styles_imported = 0usize;
    let mut styles_updated = 0usize;

    let next_master = if apply_to_master {
        let mut cloned = session.package().clone();
        let before_ids = style_id_set(&cloned);
        let report = apply_template_package_with_options(
            &mut cloned,
            &source.pkg,
            source.resolved_path.as_deref(),
            &opts,
        )?;
        accumulate_template_style_counts(
            &before_ids,
            &report,
            &mut styles_imported,
            &mut styles_updated,
        );
        Some(cloned)
    } else {
        None
    };

    let master_canon = session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| std::fs::canonicalize(p).ok());

    let mut updated_subdocs = Vec::new();
    let mut skipped_locked = Vec::new();
    let mut failed_subdocs = Vec::new();
    let mut expanded_updates: Vec<(String, OoxmlPackage)> = Vec::new();

    for target in &targets {
        if let Some(updated_disk_pkg) = apply_template_to_one_subdoc(
            session,
            target,
            &source,
            &opts,
            master_canon.as_deref(),
            &mut updated_subdocs,
            &mut skipped_locked,
            &mut failed_subdocs,
            &mut styles_imported,
            &mut styles_updated,
        ) && session.is_master_expanded()
        {
            if target.dirty {
                if let Some(orig) = session
                    .master_expansion_state()
                    .entries
                    .iter()
                    .find(|e| e.rel_id == target.rel_id)
                    .map(|e| e.original_package.clone())
                {
                    let mut next_orig = orig;
                    apply_template_package_with_options(
                        &mut next_orig,
                        &source.pkg,
                        source.resolved_path.as_deref(),
                        &opts,
                    )?;
                    expanded_updates.push((target.rel_id.clone(), next_orig));
                }
            } else {
                expanded_updates.push((target.rel_id.clone(), updated_disk_pkg));
            }
        }
    }

    if let Some(master_pkg) = next_master {
        if session.is_master_expanded() {
            let mut next_state = session.master_expansion_state().clone();
            for (rel_id, updated_orig) in expanded_updates {
                if let Some(entry) = next_state.entries.iter_mut().find(|e| e.rel_id == rel_id) {
                    entry.original_package = updated_orig;
                }
            }
            session.replace_package_with_master_state(
                master_pkg,
                next_state,
                TransactionOptions::interactive(),
            )?;
        } else {
            session.replace_package_in_tx(master_pkg, TransactionOptions::interactive())?;
        }
        session.invalidate_layout();
    } else if session.is_master_expanded() && !expanded_updates.is_empty() {
        for (rel_id, updated_orig) in expanded_updates {
            session.update_expanded_subdoc_original_package(&rel_id, updated_orig);
        }
        session.invalidate_layout();
    }

    Ok((
        apply_to_master,
        json!({
            "masterUpdated": apply_to_master,
            "updatedSubdocs": updated_subdocs,
            "skippedLocked": skipped_locked,
            "failedSubdocs": failed_subdocs,
            "stylesImported": styles_imported,
            "stylesUpdated": styles_updated,
        }),
    ))
}
