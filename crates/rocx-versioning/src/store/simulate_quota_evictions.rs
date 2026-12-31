use super::{
    BLOBS_DIR_NAME, BTreeMap, BTreeSet, ErrorKind, EvictionCandidate, MANIFEST_FILE_NAME,
    MAX_MANIFEST_BYTES, MAX_ROOT_SCAN_ENTRIES, MAX_TOTAL_VERSIONS_BYTES, MAX_VERSION_BLOB_BYTES,
    MAX_VERSION_DOC_KEYS, MAX_VERSION_ID_RETRIES, MAX_VERSIONS_PER_DOC, OoxmlPackage,
    OtherDocState, Path, PreparedOtherEviction, QuotaEvictionPlan, ResourceLimits, Reverse,
    SnapshotInput, VERSION_ID_RAND_BYTES, VersionDocKey, VersionEntry, VersionLock,
    VersionManifest, VersionStoreConfig, VersioningError, atomic_write_verified, ensure_safe_dir,
    fs, is_valid_lower_sha256_hex, lock_file_path, read_manifest,
    reject_symlink_or_non_file_if_present, sync_dir_best_effort, validate_author,
    validate_existing_safe_dir, validate_package_invariants, validate_source_display_name,
    validate_version_id, validate_version_label, verify_regular_file_digest, write_manifest,
};

pub(super) fn validate_config(config: &VersionStoreConfig) -> Result<(), VersioningError> {
    let raw_bytes = config.versions_root.as_os_str().as_encoded_bytes();
    if raw_bytes.is_empty() || raw_bytes.contains(&0) {
        return Err(VersioningError::PathUnsafe(
            "versions_root path cannot be empty or contain NUL".to_owned(),
        ));
    }
    validate_existing_safe_dir(&config.versions_root)?;

    if config.max_blob_bytes == 0 || config.max_blob_bytes > MAX_VERSION_BLOB_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "max_blob_bytes {} must be in 1..={MAX_VERSION_BLOB_BYTES}",
            config.max_blob_bytes
        )));
    }
    if config.max_versions_per_doc == 0 || config.max_versions_per_doc > MAX_VERSIONS_PER_DOC {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "max_versions_per_doc {} must be in 1..={MAX_VERSIONS_PER_DOC}",
            config.max_versions_per_doc
        )));
    }
    if config.max_total_bytes == 0 || config.max_total_bytes > MAX_TOTAL_VERSIONS_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "max_total_bytes {} must be in 1..={MAX_TOTAL_VERSIONS_BYTES}",
            config.max_total_bytes
        )));
    }
    Ok(())
}

pub(super) fn validate_snapshot_input(
    input: &SnapshotInput<'_>,
    config: &VersionStoreConfig,
    require_label: bool,
) -> Result<(), VersioningError> {
    if input.docx_bytes.is_empty() {
        return Err(VersioningError::CorruptBlob(
            "version .docx payload cannot be empty".to_owned(),
        ));
    }
    if input.docx_bytes.len() as u64 > config.max_blob_bytes {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "version blob size {} exceeds max_blob_bytes {}",
            input.docx_bytes.len(),
            config.max_blob_bytes
        )));
    }
    if let Some(name) = input.source_display_name {
        validate_source_display_name(name)?;
    }
    validate_author(input.author)?;
    validate_snapshot_label(input.label, require_label)?;
    let _pkg = parse_and_validate_package(input.docx_bytes, &config.resource_limits)?;
    Ok(())
}

pub(super) fn validate_snapshot_label(
    label: Option<&str>,
    require_label: bool,
) -> Result<(), VersioningError> {
    match (label, require_label) {
        (Some(raw), _) => validate_version_label(raw),
        (None, true) => Err(VersioningError::InvalidLabel(
            "named version requires a non-empty label".to_owned(),
        )),
        (None, false) => Ok(()),
    }
}

pub(super) fn parse_and_validate_package(
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<OoxmlPackage, VersioningError> {
    let (pkg, _warnings) = OoxmlPackage::from_bytes(bytes, limits)?;
    validate_package_invariants(&pkg)?;
    Ok(pkg)
}

pub(super) fn check_lock_exists(
    versions_root: &Path,
    doc_key: &VersionDocKey,
) -> Result<bool, VersioningError> {
    let lock_path = lock_file_path(versions_root, doc_key);
    reject_symlink_or_non_file_if_present(&lock_path)?;
    match fs::symlink_metadata(&lock_path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(VersioningError::Io(err)),
    }
}

pub(super) fn release_lock_preserving_existence(lock: VersionLock, lock_existed: bool) {
    if !lock_existed {
        lock.unlock_and_remove();
    } else {
        drop(lock);
    }
}

pub(super) fn load_manifest_if_present(
    doc_dir: &Path,
    doc_key: &VersionDocKey,
) -> Result<Option<VersionManifest>, VersioningError> {
    match read_manifest(doc_dir, doc_key) {
        Ok(manifest) => Ok(Some(manifest)),
        Err(VersioningError::Io(err)) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub(super) fn update_entry_locked<F>(
    doc_dir: &Path,
    doc_key: &VersionDocKey,
    version_id: &str,
    mutate: F,
) -> Result<VersionEntry, VersioningError>
where
    F: FnOnce(&mut VersionEntry),
{
    let Some(mut manifest) = load_manifest_if_present(doc_dir, doc_key)? else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    let Some(entry) = manifest
        .entries
        .iter_mut()
        .find(|entry| entry.version_id() == version_id)
    else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    mutate(entry);
    let updated = entry.clone();
    write_manifest(doc_dir, &manifest)?;
    Ok(updated)
}

pub(super) fn delete_entry_locked(
    doc_dir: &Path,
    doc_key: &VersionDocKey,
    version_id: &str,
) -> Result<(), VersioningError> {
    let Some(mut manifest) = load_manifest_if_present(doc_dir, doc_key)? else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    let Some(pos) = manifest
        .entries
        .iter()
        .position(|entry| entry.version_id() == version_id)
    else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    manifest.entries.remove(pos);
    write_manifest(doc_dir, &manifest)?;
    gc_unreferenced_blobs(doc_dir, &manifest);
    Ok(())
}

pub(super) fn inspect_blob_file(
    blob_path: &Path,
    entry: &VersionEntry,
    max_blob_bytes: u64,
) -> Result<fs::Metadata, VersioningError> {
    let meta = match fs::symlink_metadata(blob_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(VersioningError::CorruptBlob(format!(
                "missing blob file `{}`",
                blob_path.display()
            )));
        }
        Err(err) => return Err(VersioningError::Io(err)),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: blob path must be a regular non-symlink file",
            blob_path.display()
        )));
    }
    if meta.len() > max_blob_bytes {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "blob `{}` size {} exceeds max_blob_bytes {max_blob_bytes}",
            blob_path.display(),
            meta.len()
        )));
    }
    if meta.len() != entry.byte_len {
        return Err(VersioningError::CorruptBlob(format!(
            "blob `{}` size {} does not match manifest byte_len {}",
            blob_path.display(),
            meta.len(),
            entry.byte_len
        )));
    }
    Ok(meta)
}

pub(super) fn find_newest_entry(manifest: &VersionManifest) -> Option<&VersionEntry> {
    manifest
        .entries
        .iter()
        .enumerate()
        .max_by_key(|(idx, entry)| (entry.created_epoch_secs, *idx))
        .map(|(_, entry)| entry)
}

pub(super) fn sort_entries_newest_first(entries: Vec<VersionEntry>) -> Vec<VersionEntry> {
    let mut indexed: Vec<(usize, VersionEntry)> = entries.into_iter().enumerate().collect();
    indexed.sort_by_key(|(idx, entry)| (Reverse(entry.created_epoch_secs), Reverse(*idx)));
    indexed.into_iter().map(|(_, entry)| entry).collect()
}

pub(super) fn generate_version_id(entries: &[VersionEntry]) -> Result<Box<str>, VersioningError> {
    let mut max_seq = entries.len() as u64;
    for entry in entries {
        if let Some(seq) = parse_seq_prefix(entry.version_id()) {
            max_seq = max_seq.max(seq);
        }
    }
    let next_seq = max_seq.saturating_add(1);

    for _ in 0..MAX_VERSION_ID_RETRIES {
        let mut rand_bytes = [0u8; VERSION_ID_RAND_BYTES];
        getrandom::fill(&mut rand_bytes)
            .map_err(|err| VersioningError::Io(std::io::Error::other(err.to_string())))?;
        let candidate = format!("ver_{next_seq:06}_{}", const_hex::encode(rand_bytes));
        if !entries.iter().any(|e| e.version_id() == candidate) {
            validate_version_id(&candidate)?;
            return Ok(candidate.into_boxed_str());
        }
    }

    Err(VersioningError::Io(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique version identifier",
    )))
}

pub(super) fn parse_seq_prefix(version_id: &str) -> Option<u64> {
    let rest = version_id.strip_prefix("ver_")?;
    let seq_str = rest.split('_').next()?;
    seq_str.parse::<u64>().ok()
}

pub(super) fn prune_per_doc_unpinned(
    manifest: &mut VersionManifest,
    max_unpinned: usize,
    protected_version_id: &str,
) -> usize {
    let mut unpinned_count = manifest.entries.iter().filter(|e| !e.pinned).count();
    let mut pruned = 0usize;
    while unpinned_count > max_unpinned {
        let Some(oldest_idx) = manifest
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.pinned && entry.version_id() != protected_version_id)
            .min_by_key(|(idx, entry)| (entry.created_epoch_secs, *idx))
            .map(|(idx, _)| idx)
        else {
            break;
        };
        manifest.entries.remove(oldest_idx);
        unpinned_count -= 1;
        pruned += 1;
    }
    pruned
}

pub(super) fn unique_blob_bytes(manifest: &VersionManifest) -> u64 {
    let mut seen: BTreeMap<&str, u64> = BTreeMap::new();
    for entry in &manifest.entries {
        seen.entry(entry.sha256_hex()).or_insert(entry.byte_len);
    }
    seen.values().copied().fold(0u64, u64::saturating_add)
}

pub(super) fn collect_other_doc_keys(
    versions_root: &Path,
    target_doc_key: &VersionDocKey,
) -> Result<BTreeSet<VersionDocKey>, VersioningError> {
    let mut others = BTreeSet::new();
    if !validate_existing_safe_dir(versions_root)? {
        return Ok(others);
    }
    let mut doc_dirs_seen = 0usize;
    let mut raw_entries_seen = 0usize;
    for raw_entry in fs::read_dir(versions_root)? {
        raw_entries_seen += 1;
        if raw_entries_seen > MAX_ROOT_SCAN_ENTRIES {
            return Err(VersioningError::ResourceLimitExceeded(format!(
                "versions_root entry count exceeds {MAX_ROOT_SCAN_ENTRIES}"
            )));
        }
        let Some(doc_key) = parse_doc_dir_entry(raw_entry)? else {
            continue;
        };
        doc_dirs_seen += 1;
        if doc_dirs_seen > MAX_VERSION_DOC_KEYS {
            return Err(VersioningError::ResourceLimitExceeded(format!(
                "versioned document count exceeds MAX_VERSION_DOC_KEYS {MAX_VERSION_DOC_KEYS}"
            )));
        }
        if &doc_key != target_doc_key {
            others.insert(doc_key);
        }
    }
    Ok(others)
}

pub(super) fn parse_doc_dir_entry(
    raw_entry: std::io::Result<fs::DirEntry>,
) -> Result<Option<VersionDocKey>, VersioningError> {
    let entry = match raw_entry {
        Ok(item) => item,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(VersioningError::Io(err)),
    };
    let file_name = entry.file_name();
    let Some(name) = file_name.to_str() else {
        return Ok(None);
    };
    let Ok(doc_key) = VersionDocKey::new(name) else {
        return Ok(None);
    };
    let path = entry.path();
    let ft = entry.file_type()?;
    if ft.is_symlink() || !ft.is_dir() || !validate_existing_safe_dir(&path)? {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: versioned document directory must be a real non-symlink directory",
            path.display()
        )));
    }
    Ok(Some(doc_key))
}

pub(super) fn sum_dir_blob_files(doc_dir: &Path) -> Result<u64, VersioningError> {
    let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
    if !validate_existing_safe_dir(&blobs_dir)? {
        return Ok(0);
    }
    let mut total = 0u64;
    for raw_entry in fs::read_dir(&blobs_dir)? {
        let entry = match raw_entry {
            Ok(item) => item,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(VersioningError::Io(err)),
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !name.ends_with(".docx") {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(entry.path())
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

pub(super) fn collect_eviction_candidates(
    candidate_manifest: &VersionManifest,
    protected_version_id: &str,
    other_states: &BTreeMap<VersionDocKey, OtherDocState>,
) -> Vec<EvictionCandidate> {
    let mut candidates = Vec::new();
    append_doc_eviction_candidates(
        &candidate_manifest.doc_key,
        candidate_manifest,
        Some(protected_version_id),
        &mut candidates,
    );
    for (doc_key, state) in other_states {
        if !state.locked
            && let Some(manifest) = &state.manifest
        {
            append_doc_eviction_candidates(doc_key, manifest, None, &mut candidates);
        }
    }
    candidates.sort_by(|a, b| {
        a.created_epoch_secs
            .cmp(&b.created_epoch_secs)
            .then_with(|| a.doc_key.cmp(&b.doc_key))
            .then_with(|| a.entry_index.cmp(&b.entry_index))
    });
    candidates
}

pub(super) fn append_doc_eviction_candidates(
    doc_key: &VersionDocKey,
    manifest: &VersionManifest,
    protected_version_id: Option<&str>,
    out: &mut Vec<EvictionCandidate>,
) {
    let mut protected_hashes: BTreeSet<&str> = BTreeSet::new();
    for entry in &manifest.entries {
        if entry.pinned || protected_version_id == Some(entry.version_id()) {
            protected_hashes.insert(entry.sha256_hex());
        }
    }
    for (entry_index, entry) in manifest.entries.iter().enumerate() {
        if entry.pinned
            || protected_version_id == Some(entry.version_id())
            || protected_hashes.contains(entry.sha256_hex())
        {
            continue;
        }
        out.push(EvictionCandidate {
            created_epoch_secs: entry.created_epoch_secs,
            doc_key: doc_key.clone(),
            entry_index,
            version_id: entry.version_id.clone(),
            // sha256_hex checked via manifest
        });
    }
}

pub(super) fn simulate_quota_evictions(
    candidate_manifest: &mut VersionManifest,
    candidates: &[EvictionCandidate],
    other_states: &mut BTreeMap<VersionDocKey, OtherDocState>,
    initial_total_bytes: u64,
    max_total_bytes: u64,
) -> Result<QuotaEvictionPlan, VersioningError> {
    let mut total_bytes = initial_total_bytes;
    let mut target_pruned = 0usize;
    let mut evicted_by_doc: BTreeMap<VersionDocKey, BTreeSet<Box<str>>> = BTreeMap::new();

    for candidate in candidates {
        if total_bytes <= max_total_bytes {
            break;
        }
        if candidate.doc_key == candidate_manifest.doc_key {
            if let Some(freed_bytes) = remove_entry_by_id(candidate_manifest, &candidate.version_id)
            {
                total_bytes = total_bytes.saturating_sub(freed_bytes);
                target_pruned += 1;
            }
        } else if let Some(state) = other_states.get_mut(&candidate.doc_key)
            && let Some(other_manifest) = state.manifest.as_mut()
            && let Some(freed_bytes) = remove_entry_by_id(other_manifest, &candidate.version_id)
        {
            evicted_by_doc
                .entry(candidate.doc_key.clone())
                .or_default()
                .insert(candidate.version_id.clone());
            total_bytes = total_bytes.saturating_sub(freed_bytes);
        }
    }

    if total_bytes > max_total_bytes {
        return Err(VersioningError::QuotaExceeded(format!(
            "profile version storage {total_bytes} bytes exceeds max_total_bytes {max_total_bytes} even after evicting unpinned versions"
        )));
    }
    Ok(QuotaEvictionPlan {
        target_pruned,
        evicted_by_doc,
    })
}

pub(super) fn prevalidate_target_doc_paths(
    doc_dir: &Path,
    blob_sha: &str,
) -> Result<(), VersioningError> {
    if validate_existing_safe_dir(doc_dir)? {
        reject_symlink_or_non_file_if_present(&doc_dir.join(MANIFEST_FILE_NAME))?;
        let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
        if validate_existing_safe_dir(&blobs_dir)? {
            reject_symlink_or_non_file_if_present(&blobs_dir.join(format!("{blob_sha}.docx")))?;
        }
    }
    Ok(())
}

pub(super) fn prevalidate_manifest_budget(
    manifest: &VersionManifest,
) -> Result<(), VersioningError> {
    manifest.validate(None)?;
    let encoded = serde_json::to_vec(manifest)
        .map_err(|err| VersioningError::CorruptManifest(err.to_string()))?;
    if encoded.len() > MAX_MANIFEST_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "manifest JSON length {} exceeds MAX_MANIFEST_BYTES {MAX_MANIFEST_BYTES}",
            encoded.len()
        )));
    }
    Ok(())
}

pub(super) fn sum_candidate_and_other_bytes(
    candidate_manifest: &VersionManifest,
    other_states: &BTreeMap<VersionDocKey, OtherDocState>,
) -> u64 {
    let mut total = unique_blob_bytes(candidate_manifest);
    for state in other_states.values() {
        total = total.saturating_add(state.fixed_bytes);
    }
    total
}

pub(super) fn prepare_eviction_manifest(
    other_dir: &Path,
    other_key: &VersionDocKey,
    removed_ids: &BTreeSet<Box<str>>,
) -> Result<(Option<VersionManifest>, VersionManifest, usize, bool), VersioningError> {
    if validate_existing_safe_dir(other_dir)? {
        reject_symlink_or_non_file_if_present(&other_dir.join(MANIFEST_FILE_NAME))?;
    }
    let Some(prior) = load_manifest_if_present(other_dir, other_key)? else {
        return Ok((
            None,
            VersionManifest::new(other_key.clone(), None),
            0,
            false,
        ));
    };
    let mut updated = prior.clone();
    updated
        .entries
        .retain(|entry| !(!entry.pinned && removed_ids.contains(entry.version_id())));
    let actually_pruned = prior.entries.len().saturating_sub(updated.entries.len());
    let changed = actually_pruned > 0;
    if changed {
        prevalidate_manifest_budget(&updated)?;
    }
    Ok((Some(prior), updated, actually_pruned, changed))
}

pub(super) fn verify_locked_quota_total(
    candidate_manifest: &VersionManifest,
    other_states: &BTreeMap<VersionDocKey, OtherDocState>,
    prepared_evictions: &[PreparedOtherEviction],
    max_total_bytes: u64,
) -> Result<(), VersioningError> {
    let mut evicted_keys = BTreeSet::new();
    let mut total = unique_blob_bytes(candidate_manifest);
    for item in prepared_evictions {
        evicted_keys.insert(&item.doc_key);
        total = total.saturating_add(unique_blob_bytes(&item.updated_manifest));
    }
    for (doc_key, state) in other_states {
        if !evicted_keys.contains(doc_key) {
            total = total.saturating_add(state.fixed_bytes);
        }
    }
    if total > max_total_bytes {
        return Err(VersioningError::QuotaExceeded(format!(
            "profile version storage {total} bytes exceeds max_total_bytes {max_total_bytes} after locking eviction targets"
        )));
    }
    Ok(())
}

pub(super) fn commit_eviction_manifests(
    prepared_evictions: &[PreparedOtherEviction],
) -> Result<Vec<usize>, (Vec<usize>, VersioningError)> {
    let mut committed = Vec::new();
    for (idx, item) in prepared_evictions.iter().enumerate() {
        if !item.changed {
            continue;
        }
        if let Err(err) = write_manifest(&item.doc_dir, &item.updated_manifest) {
            return Err((committed, err));
        }
        committed.push(idx);
    }
    Ok(committed)
}

pub(super) fn rollback_eviction_manifests(
    prepared_evictions: &[PreparedOtherEviction],
    indices: &[usize],
) {
    for &idx in indices.iter().rev() {
        if let Some(item) = prepared_evictions.get(idx)
            && let Some(prior) = &item.prior_manifest
        {
            let _ = write_manifest(&item.doc_dir, prior);
        }
    }
}

pub(super) fn release_prepared_evictions(prepared_evictions: Vec<PreparedOtherEviction>) {
    for item in prepared_evictions {
        release_lock_preserving_existence(item.lock, item.lock_existed);
    }
}

pub(super) fn remove_entry_by_id(manifest: &mut VersionManifest, version_id: &str) -> Option<u64> {
    let pos = manifest
        .entries
        .iter()
        .position(|e| e.version_id() == version_id)?;
    let removed = manifest.entries.remove(pos);
    let still_referenced = manifest
        .entries
        .iter()
        .any(|e| e.sha256_hex() == removed.sha256_hex());
    Some(if still_referenced {
        0
    } else {
        removed.byte_len
    })
}

pub(super) fn write_blob_if_needed(
    doc_dir: &Path,
    sha256: &str,
    bytes: &[u8],
) -> Result<(), VersioningError> {
    let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
    ensure_safe_dir(&blobs_dir)?;
    let blob_name = format!("{sha256}.docx");
    let blob_path = blobs_dir.join(&blob_name);
    reject_symlink_or_non_file_if_present(&blob_path)?;

    let mut expected_digest = [0u8; 32];
    if const_hex::decode_to_slice(sha256, &mut expected_digest).is_ok()
        && verify_regular_file_digest(&blob_path, bytes.len() as u64, &expected_digest, "blob")
            .is_ok()
    {
        return Ok(());
    }

    atomic_write_verified(&blobs_dir, &blob_name, bytes)
}

pub(super) fn gc_unreferenced_blobs(doc_dir: &Path, manifest: &VersionManifest) {
    let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
    let Ok(true) = validate_existing_safe_dir(&blobs_dir) else {
        return;
    };
    let referenced: BTreeSet<&str> = manifest
        .entries
        .iter()
        .map(VersionEntry::sha256_hex)
        .collect();
    let Ok(entries) = fs::read_dir(&blobs_dir) else {
        return;
    };
    for raw_entry in entries {
        let Ok(entry) = raw_entry else {
            continue;
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let should_remove = name.starts_with(".tmp.")
            || name
                .strip_suffix(".docx")
                .is_some_and(|stem| is_valid_lower_sha256_hex(stem) && !referenced.contains(stem));
        if should_remove {
            let _ = fs::remove_file(entry.path());
        }
    }
    sync_dir_best_effort(&blobs_dir);
}
