use super::{
    BTreeMap, BTreeSet, Digest, DocDirInventory, DocumentId, Duration, ErrorKind, File,
    GenFileKind, GenerationSlot, MAX_FORMAT_ID_LEN, MAX_GENERATION_FILES_PER_DOC,
    MAX_META_JSON_BYTES, MAX_SCAN_DIR_ENTRIES, MAX_SOURCE_NAME_BYTES, ORIGINAL_BACKUP_FILE,
    ORIGINAL_META_FILE, OoxmlPackage, OriginalBackupMeta, Path, PathBuf, PendingWrite,
    READ_PREALLOC_CAP_BYTES, Read, RecoveryError, ResourceLimits, RevisionId, Sha256, SnapshotMeta,
    SystemTime, UNIX_EPOCH, fs, is_transient_delete_error, validate_existing_safe_dir,
    verify_existing_regular_file,
};

pub(super) fn verify_staged_raw_file(
    staged_path: &Path,
    expected_bytes: &[u8],
    expected_sha256: &str,
    snap_cap: usize,
) -> Result<Vec<u8>, RecoveryError> {
    let meta = verify_existing_regular_file(staged_path)?;
    if meta.len() > snap_cap as u64 {
        return Err(RecoveryError::LimitExceeded(format!(
            "staged snapshot size {} exceeds limit {snap_cap}",
            meta.len()
        )));
    }
    let read_back = read_file_bounded(staged_path, snap_cap)?;
    if read_back.len() != expected_bytes.len() {
        return Err(RecoveryError::VerificationFailed(
            staged_path.display().to_string(),
            "staged file length mismatch after fsync".to_owned(),
        ));
    }
    let actual_sha = sha256_hex_str(&read_back);
    if actual_sha != expected_sha256 {
        return Err(RecoveryError::VerificationFailed(
            staged_path.display().to_string(),
            "staged file SHA-256 mismatch after fsync".to_owned(),
        ));
    }
    Ok(read_back)
}

pub(super) fn verify_staged_docx_file(
    staged_path: &Path,
    expected_bytes: &[u8],
    expected_sha256: &str,
    snap_cap: usize,
) -> Result<(), RecoveryError> {
    let read_back = verify_staged_raw_file(staged_path, expected_bytes, expected_sha256, snap_cap)?;
    let _ = OoxmlPackage::from_bytes(&read_back, &ResourceLimits::DEFAULT)?;
    Ok(())
}

pub(super) fn validate_format_id(format_id: &str) -> Result<(), RecoveryError> {
    if format_id.is_empty()
        || format_id.len() > MAX_FORMAT_ID_LEN
        || format_id.chars().any(char::is_control)
    {
        return Err(RecoveryError::InvalidConfig(
            "original backup format_id must be 1..=64 non-control chars".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn encode_original_meta_checked(
    meta: &OriginalBackupMeta,
) -> Result<Vec<u8>, RecoveryError> {
    let bytes = serde_json::to_vec(meta)?;
    if bytes.len() > MAX_META_JSON_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "original metadata JSON length {} exceeds MAX_META_JSON_BYTES {MAX_META_JSON_BYTES}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

pub(super) fn validate_original_meta(
    meta: &OriginalBackupMeta,
    snap_cap: usize,
) -> Result<(), RecoveryError> {
    validate_format_id(&meta.format_id)?;
    if meta.byte_len > snap_cap as u64 {
        return Err(RecoveryError::LimitExceeded(format!(
            "original backup byte_len {} exceeds {snap_cap}",
            meta.byte_len
        )));
    }
    if meta.sha256_hex.len() != 64 || !meta.sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(RecoveryError::VerificationFailed(
            ORIGINAL_META_FILE.to_owned(),
            "original backup sha256_hex is malformed".to_owned(),
        ));
    }
    validate_source_name(meta.source_name.as_deref())
}

pub(super) fn verify_committed_generation(
    expected_gen: u64,
    docx_path: &Path,
    meta_path: &Path,
    snap_cap: usize,
    decode_package: bool,
) -> Result<(SnapshotMeta, Option<OoxmlPackage>), String> {
    let meta_fs = verify_existing_regular_file(meta_path).map_err(|e| e.to_string())?;
    if meta_fs.len() > MAX_META_JSON_BYTES as u64 {
        return Err(format!(
            "metadata file size {} exceeds MAX_META_JSON_BYTES {MAX_META_JSON_BYTES}",
            meta_fs.len()
        ));
    }
    let meta_bytes =
        read_file_bounded(meta_path, MAX_META_JSON_BYTES).map_err(|e| e.to_string())?;
    let meta: SnapshotMeta = serde_json::from_slice(&meta_bytes).map_err(|e| e.to_string())?;
    validate_loaded_meta(&meta, expected_gen, snap_cap)?;

    let docx_fs = verify_existing_regular_file(docx_path).map_err(|e| e.to_string())?;
    if docx_fs.len() > snap_cap as u64 {
        return Err(format!(
            "snapshot file size {} exceeds limit {snap_cap}",
            docx_fs.len()
        ));
    }
    if docx_fs.len() != meta.byte_len {
        return Err(format!(
            "snapshot byte length {} does not match metadata byte_len {}",
            docx_fs.len(),
            meta.byte_len
        ));
    }

    let docx_bytes = read_file_bounded(docx_path, snap_cap).map_err(|e| e.to_string())?;
    if docx_bytes.len() as u64 != meta.byte_len {
        return Err("snapshot read length mismatch".to_owned());
    }

    let actual_sha = sha256_hex_str(&docx_bytes);
    if !actual_sha.eq_ignore_ascii_case(&meta.sha256_hex) {
        return Err("snapshot SHA-256 checksum mismatch".to_owned());
    }

    let (pkg, _warnings) = OoxmlPackage::from_bytes(&docx_bytes, &ResourceLimits::DEFAULT)
        .map_err(|e| format!("corrupt OOXML package: {e}"))?;
    let returned_pkg = if decode_package { Some(pkg) } else { None };
    Ok((meta, returned_pkg))
}

pub(super) fn validate_loaded_meta(
    meta: &SnapshotMeta,
    expected_gen: u64,
    snap_cap: usize,
) -> Result<(), String> {
    if meta.generation != expected_gen {
        return Err(format!(
            "metadata generation {} does not match filename generation {expected_gen}",
            meta.generation
        ));
    }
    if meta.byte_len == 0 || meta.byte_len > snap_cap as u64 {
        return Err(format!(
            "metadata byte_len {} outside 1..={snap_cap}",
            meta.byte_len
        ));
    }
    if meta.sha256_hex.len() != 64 || !meta.sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("metadata sha256_hex is malformed".to_owned());
    }
    if let Some(name) = meta.source_name.as_deref()
        && let Err(err) = validate_source_name(Some(name))
    {
        return Err(err.to_string());
    }
    Ok(())
}

pub(super) fn validate_source_name(source_name: Option<&str>) -> Result<(), RecoveryError> {
    let Some(name) = source_name else {
        return Ok(());
    };
    if name.len() > MAX_SOURCE_NAME_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "source_name length {} exceeds {MAX_SOURCE_NAME_BYTES}",
            name.len()
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(RecoveryError::InvalidConfig(
            "source_name cannot contain control characters".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn read_file_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, RecoveryError> {
    let file = File::open(path)?;
    let hint = file
        .metadata()
        .map(|m| usize::try_from(m.len()).unwrap_or(max_bytes))
        .unwrap_or(0)
        .min(max_bytes)
        .min(READ_PREALLOC_CAP_BYTES);
    let mut buf = Vec::with_capacity(hint);
    let mut limited = file.take((max_bytes as u64).saturating_add(1));
    limited.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(RecoveryError::LimitExceeded(format!(
            "file {} exceeds bounded read cap {max_bytes}",
            path.display()
        )));
    }
    Ok(buf)
}

pub(super) fn encode_snapshot_meta_checked(
    generation: u64,
    revision: RevisionId,
    sha256_hex: Box<str>,
    source_name: Option<&str>,
    byte_len: u64,
) -> Result<Vec<u8>, RecoveryError> {
    let meta = SnapshotMeta {
        generation,
        revision: revision.0,
        sha256_hex,
        source_name: source_name.map(Box::<str>::from),
        timestamp_epoch_secs: current_epoch_secs(),
        byte_len,
    };
    encode_snapshot_meta_checked_from_meta(&meta)
}

pub(super) fn encode_snapshot_meta_checked_from_meta(
    meta: &SnapshotMeta,
) -> Result<Vec<u8>, RecoveryError> {
    let meta_bytes = serde_json::to_vec(meta)?;
    if meta_bytes.len() > MAX_META_JSON_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "metadata JSON length {} exceeds MAX_META_JSON_BYTES {MAX_META_JSON_BYTES}",
            meta_bytes.len()
        )));
    }
    Ok(meta_bytes)
}

pub(super) fn retry_on_transient_delete<T, F>(mut op: F) -> Result<Option<T>, RecoveryError>
where
    F: FnMut() -> std::io::Result<T>,
{
    const MAX_RETRIES: usize = 8;
    for attempt in 0..MAX_RETRIES {
        match op() {
            Ok(val) => return Ok(Some(val)),
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) if attempt + 1 < MAX_RETRIES && is_transient_delete_error(&err) => {
                if attempt < 4 {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            Err(err) => return Err(RecoveryError::Io(err)),
        }
    }
    Ok(None)
}

pub(super) fn read_dir_or_none(dir: &Path) -> Result<Option<fs::ReadDir>, RecoveryError> {
    retry_on_transient_delete(|| fs::read_dir(dir))
}

pub(super) fn next_dir_entry(
    entry: std::io::Result<fs::DirEntry>,
) -> Result<Option<fs::DirEntry>, RecoveryError> {
    match entry {
        Ok(item) => Ok(Some(item)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(RecoveryError::Io(err)),
    }
}

pub(super) fn dir_entry_file_type(
    entry: &fs::DirEntry,
) -> Result<Option<fs::FileType>, RecoveryError> {
    retry_on_transient_delete(|| entry.file_type())
}

pub(super) fn dir_entry_len_or_zero(entry: &fs::DirEntry) -> Result<u64, RecoveryError> {
    Ok(retry_on_transient_delete(|| entry.metadata())?.map_or(0, |meta| meta.len()))
}

pub(super) fn is_symlink_by_lstat(path: &Path) -> Result<Option<bool>, RecoveryError> {
    Ok(retry_on_transient_delete(|| fs::symlink_metadata(path))?
        .map(|meta| meta.file_type().is_symlink()))
}

pub(super) fn collect_doc_subdirs(
    recovery_dir: &Path,
) -> Result<BTreeSet<DocumentId>, RecoveryError> {
    let mut ids = BTreeSet::new();
    let Some(entries) = read_dir_or_none(recovery_dir)? else {
        return Ok(ids);
    };
    let mut count = 0usize;
    for raw_entry in entries {
        count += 1;
        if count > MAX_SCAN_DIR_ENTRIES {
            return Err(RecoveryError::LimitExceeded(format!(
                "recovery directory entry count exceeds {MAX_SCAN_DIR_ENTRIES}"
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(file_type) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        if is_symlink_by_lstat(&entry.path())? != Some(false) {
            continue;
        }
        if let Some(name) = entry.file_name().to_str()
            && let Ok(doc_id) = DocumentId::new(name)
        {
            ids.insert(doc_id);
        }
    }
    Ok(ids)
}

pub(super) fn scan_doc_dir(doc_dir: &Path) -> Result<DocDirInventory, RecoveryError> {
    let mut generations: BTreeMap<u64, GenerationSlot> = BTreeMap::new();
    let mut max_generation = 0u64;
    let mut temp_files = Vec::new();
    let Some(entries) = read_dir_or_none(doc_dir)? else {
        return Ok(DocDirInventory {
            generations,
            max_generation,
            temp_files,
        });
    };
    let mut count = 0usize;

    for raw_entry in entries {
        count += 1;
        if count > MAX_GENERATION_FILES_PER_DOC {
            return Err(RecoveryError::LimitExceeded(format!(
                "document recovery folder {} exceeds {MAX_GENERATION_FILES_PER_DOC} entries",
                doc_dir.display()
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(file_type) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if is_symlink_by_lstat(&path)? != Some(false) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with("tmp-") && name.ends_with(".part") {
            temp_files.push(path);
            continue;
        }
        if name == ORIGINAL_BACKUP_FILE || name == ORIGINAL_META_FILE {
            // Original backup pair is preserved independently of generation pruning.
            continue;
        }
        if let Some((gen_num, kind)) = parse_generation_file(&name) {
            max_generation = max_generation.max(gen_num);
            let slot = generations.entry(gen_num).or_default();
            match kind {
                GenFileKind::Docx => slot.docx_path = Some(path),
                GenFileKind::Meta => slot.meta_path = Some(path),
            }
        }
    }

    Ok(DocDirInventory {
        generations,
        max_generation,
        temp_files,
    })
}

pub(super) fn compute_recovery_dir_bytes(
    recovery_dir: &Path,
    pending: Option<(&DocumentId, PendingWrite)>,
) -> Result<u64, RecoveryError> {
    if !validate_existing_safe_dir(recovery_dir)? {
        return Ok(0);
    }
    let Some(entries) = read_dir_or_none(recovery_dir)? else {
        return Ok(0);
    };
    let mut total = 0u64;
    let mut entries_seen = 0usize;
    for raw_entry in entries {
        entries_seen += 1;
        if entries_seen > MAX_SCAN_DIR_ENTRIES {
            return Err(RecoveryError::LimitExceeded(format!(
                "recovery directory entry count exceeds {MAX_SCAN_DIR_ENTRIES}"
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(ft) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let entry_path = entry.path();
        if is_symlink_by_lstat(&entry_path)? != Some(false) {
            continue;
        }
        if ft.is_file() {
            total = total.saturating_add(dir_entry_len_or_zero(&entry)?);
        } else if ft.is_dir() {
            let write = pending
                .filter(|(doc, _)| entry.file_name().to_str() == Some(doc.as_str()))
                .map(|(_, write)| write);
            total = total.saturating_add(sum_subdir_file_bytes(&entry_path, write)?);
        }
    }
    Ok(total)
}

pub(super) fn sum_subdir_file_bytes(
    dir: &Path,
    pending: Option<PendingWrite>,
) -> Result<u64, RecoveryError> {
    let mut total = 0u64;
    let mut count = 0usize;
    let Some(entries) = read_dir_or_none(dir)? else {
        return Ok(0);
    };
    for raw_entry in entries {
        count += 1;
        if count > MAX_GENERATION_FILES_PER_DOC {
            return Err(RecoveryError::LimitExceeded(format!(
                "document recovery folder {} exceeds {MAX_GENERATION_FILES_PER_DOC} entries",
                dir.display()
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(ft) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        if is_symlink_by_lstat(&entry.path())? != Some(false) {
            continue;
        }
        if pending.is_some_and(|write| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| write.replaces(name))
        }) {
            continue;
        }
        total = total.saturating_add(dir_entry_len_or_zero(&entry)?);
    }
    Ok(total)
}

pub(super) fn generation_pair_size(
    generations: &BTreeMap<u64, GenerationSlot>,
    gen_num: u64,
) -> u64 {
    let Some(slot) = generations.get(&gen_num) else {
        return 0;
    };
    let docx_len = slot
        .docx_path
        .as_ref()
        .and_then(|p| fs::metadata(p).ok())
        .map_or(0, |m| m.len());
    let meta_len = slot
        .meta_path
        .as_ref()
        .and_then(|p| fs::metadata(p).ok())
        .map_or(0, |m| m.len());
    docx_len.saturating_add(meta_len)
}

pub(super) fn remove_generation_pair(slot: &GenerationSlot) -> Result<(), RecoveryError> {
    for path in [&slot.docx_path, &slot.meta_path].into_iter().flatten() {
        if let Err(err) = fs::remove_file(path)
            && err.kind() != ErrorKind::NotFound
        {
            return Err(err.into());
        }
    }
    Ok(())
}

pub(super) fn remove_paths(paths: &[PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

pub(super) fn parse_generation_file(file_name: &str) -> Option<(u64, GenFileKind)> {
    let rest = file_name.strip_prefix("gen-")?;
    if let Some(digits) = rest.strip_suffix(".docx") {
        if digits.len() >= 6 && digits.bytes().all(|b| b.is_ascii_digit()) {
            return digits
                .parse::<u64>()
                .ok()
                .filter(|&g| g >= 1)
                .map(|g| (g, GenFileKind::Docx));
        }
    } else if let Some(digits) = rest.strip_suffix(".meta.json")
        && digits.len() >= 6
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return digits
            .parse::<u64>()
            .ok()
            .filter(|&g| g >= 1)
            .map(|g| (g, GenFileKind::Meta));
    }
    None
}

pub(super) fn generation_docx_name(gen_num: u64) -> String {
    format!("gen-{gen_num:06}.docx")
}

pub(super) fn generation_meta_name(gen_num: u64) -> String {
    format!("gen-{gen_num:06}.meta.json")
}

pub(super) fn sha256_hex_str(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

pub(crate) fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(super) fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}
