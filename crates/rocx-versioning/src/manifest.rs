use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::VersioningError;
use crate::limits::{
    MANIFEST_SCHEMA_VERSION, MAX_AUTHOR_NAME_BYTES, MAX_MANIFEST_BYTES,
    MAX_SOURCE_DISPLAY_NAME_BYTES, MAX_VERSION_BLOB_BYTES, MAX_VERSION_ID_BYTES,
    MAX_VERSION_LABEL_BYTES,
};
use crate::lock::{
    VersionDocKey, backoff_retry, ensure_safe_dir, is_transient_windows_error,
    is_valid_lower_sha256_hex, reject_symlink_or_non_file_if_present, sync_dir_best_effort,
    validate_existing_safe_dir, verify_existing_regular_file,
};

/// Filename used for the per-document version history manifest inside `<versions_root>/<doc_key>/`.
pub const MANIFEST_FILE_NAME: &str = "manifest.json";

const READ_PREALLOC_CAP_BYTES: usize = 64 * 1024;
const VERIFY_CHUNK_BYTES: usize = 64 * 1024;
const TEMP_RAND_BYTES: usize = 16;

/// Classification of how a version snapshot was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum VersionKind {
    /// Automatic milestone captured on save when document content changed.
    AutoSave = 0,
    /// Explicit user-named version milestone (pinned by default).
    Named = 1,
    /// Automatic safety snapshot captured before restoring an older version into the active document.
    PreRestore = 2,
}

/// Compact metadata record describing one version snapshot in [`VersionManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionEntry {
    /// Unique identifier for this version entry within the document manifest.
    pub version_id: Box<str>,
    /// Lowercase 64-character SHA-256 hex digest of the stored `.docx` blob.
    pub sha256_hex: Box<str>,
    /// Exact byte length of the stored `.docx` blob.
    pub byte_len: u64,
    /// Classification of how this version was recorded.
    pub kind: VersionKind,
    /// Whether this entry is protected from automatic FIFO eviction.
    pub pinned: bool,
    /// Optional human-readable label for this version.
    pub label: Option<Box<str>>,
    /// Author display name associated with this version.
    pub author: Box<str>,
    /// Unix epoch timestamp in seconds when this version was recorded.
    pub created_epoch_secs: i64,
}

impl VersionEntry {
    /// Returns the version identifier string slice.
    #[must_use]
    pub fn version_id(&self) -> &str {
        &self.version_id
    }

    /// Returns the lowercase 64-character SHA-256 hex digest string slice.
    #[must_use]
    pub fn sha256_hex(&self) -> &str {
        &self.sha256_hex
    }

    /// Returns the exact byte length of the stored `.docx` blob.
    #[must_use]
    pub const fn byte_len(&self) -> u64 {
        self.byte_len
    }

    /// Returns the [`VersionKind`] classification of this entry.
    #[must_use]
    pub const fn kind(&self) -> VersionKind {
        self.kind
    }

    /// Returns `true` when this version is pinned against automatic FIFO eviction.
    #[must_use]
    pub const fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// Returns the optional human-readable label as a string slice.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Returns the author display name string slice.
    #[must_use]
    pub fn author(&self) -> &str {
        &self.author
    }

    /// Returns the creation timestamp in Unix epoch seconds.
    #[must_use]
    pub const fn created_epoch_secs(&self) -> i64 {
        self.created_epoch_secs
    }

    /// Validates all fields of this [`VersionEntry`] against strict security and format rules.
    pub fn validate(&self) -> Result<(), VersioningError> {
        validate_version_id(&self.version_id)?;
        validate_sha256_hex(&self.sha256_hex)?;
        if self.byte_len > MAX_VERSION_BLOB_BYTES {
            return Err(VersioningError::ResourceLimitExceeded(format!(
                "version blob length {} exceeds MAX_VERSION_BLOB_BYTES {MAX_VERSION_BLOB_BYTES}",
                self.byte_len
            )));
        }
        if let Some(label) = self.label.as_deref() {
            validate_version_label(label)?;
        }
        validate_author(&self.author)?;
        Ok(())
    }
}

/// Persistent schema-v1 manifest tracking all version entries for a single [`VersionDocKey`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionManifest {
    /// On-disk manifest schema version (`MANIFEST_SCHEMA_VERSION == 1`).
    pub schema_version: u32,
    /// Validated document key owning this manifest.
    pub doc_key: VersionDocKey,
    /// Optional display name of the bound `.docx` document.
    pub source_display_name: Option<String>,
    /// Recorded version entries for this document.
    pub entries: Vec<VersionEntry>,
}

impl VersionManifest {
    /// Constructs an empty schema-v1 [`VersionManifest`] for `doc_key`.
    #[must_use]
    pub const fn new(doc_key: VersionDocKey, source_display_name: Option<String>) -> Self {
        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            doc_key,
            source_display_name,
            entries: Vec::new(),
        }
    }

    /// Validates schema version, optional expected `doc_key`, display name, and every entry.
    pub fn validate(
        &self,
        expected_doc_key: Option<&VersionDocKey>,
    ) -> Result<(), VersioningError> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(VersioningError::CorruptManifest(format!(
                "unsupported schema_version {} (expected {MANIFEST_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if let Some(expected) = expected_doc_key
            && &self.doc_key != expected
        {
            return Err(VersioningError::CorruptManifest(format!(
                "manifest doc_key `{}` does not match expected `{expected}`",
                self.doc_key
            )));
        }
        if let Some(name) = self.source_display_name.as_deref() {
            validate_source_display_name(name)?;
        }

        let mut seen_ids = BTreeSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if !seen_ids.insert(entry.version_id()) {
                return Err(VersioningError::CorruptManifest(format!(
                    "duplicate version_id `{}` in manifest",
                    entry.version_id()
                )));
            }
        }
        Ok(())
    }
}

/// Validates a `version_id` against strict `[A-Za-z0-9_-]{1,64}` bounds.
pub fn validate_version_id(version_id: &str) -> Result<(), VersioningError> {
    if version_id.is_empty() || version_id.len() > MAX_VERSION_ID_BYTES {
        return Err(VersioningError::InvalidVersionId(version_id.to_owned()));
    }
    if !version_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(VersioningError::InvalidVersionId(version_id.to_owned()));
    }
    Ok(())
}

/// Validates a lowercase 64-character SHA-256 hex digest.
pub fn validate_sha256_hex(sha256_hex: &str) -> Result<(), VersioningError> {
    if !is_valid_lower_sha256_hex(sha256_hex) {
        return Err(VersioningError::CorruptManifest(format!(
            "invalid lowercase 64-char sha256_hex `{sha256_hex}`"
        )));
    }
    Ok(())
}

/// Validates a version label (non-empty after trim, no control chars, `<= MAX_VERSION_LABEL_BYTES`).
pub fn validate_version_label(label: &str) -> Result<(), VersioningError> {
    if label.trim().is_empty() {
        return Err(VersioningError::InvalidLabel(
            "label cannot be empty or whitespace".to_owned(),
        ));
    }
    if label.len() > MAX_VERSION_LABEL_BYTES {
        return Err(VersioningError::InvalidLabel(format!(
            "label length {} exceeds MAX_VERSION_LABEL_BYTES {MAX_VERSION_LABEL_BYTES}",
            label.len()
        )));
    }
    if label.chars().any(char::is_control) {
        return Err(VersioningError::InvalidLabel(
            "label cannot contain control characters".to_owned(),
        ));
    }
    Ok(())
}

/// Validates a version author string (`<= MAX_AUTHOR_NAME_BYTES`, no control characters).
pub fn validate_author(author: &str) -> Result<(), VersioningError> {
    if author.len() > MAX_AUTHOR_NAME_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "author length {} exceeds MAX_AUTHOR_NAME_BYTES {MAX_AUTHOR_NAME_BYTES}",
            author.len()
        )));
    }
    if author.chars().any(char::is_control) {
        return Err(VersioningError::CorruptManifest(
            "author cannot contain control characters".to_owned(),
        ));
    }
    Ok(())
}

/// Validates `source_display_name` (`<= MAX_SOURCE_DISPLAY_NAME_BYTES`, no control characters).
pub fn validate_source_display_name(name: &str) -> Result<(), VersioningError> {
    if name.len() > MAX_SOURCE_DISPLAY_NAME_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "source_display_name length {} exceeds MAX_SOURCE_DISPLAY_NAME_BYTES {MAX_SOURCE_DISPLAY_NAME_BYTES}",
            name.len()
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(VersioningError::CorruptManifest(
            "source_display_name cannot contain control characters".to_owned(),
        ));
    }
    Ok(())
}

/// Atomically writes `bytes` to `dir/final_name` via a verified `.tmp.<pid>.<rand>` staging file.
///
/// Ensures `dir` is a non-symlink directory, rejects unsafe `final_name` values (traversal,
/// slashes, NUL, control characters, `.tmp.*`, or reserved DOS device names), stages into a
/// fresh `.tmp.<pid>.<rand>` file (`create_new(true)`), calls `flush()` and `sync_all()`,
/// re-reads and verifies exact byte length and SHA-256 digest, and atomically replaces
/// `final_name` on Windows and Unix while cleaning up the temporary file on any error.
pub fn atomic_write_verified(
    dir: &Path,
    final_name: &str,
    bytes: &[u8],
) -> Result<(), VersioningError> {
    validate_safe_file_name(final_name)?;
    ensure_safe_dir(dir)?;

    let final_path = dir.join(final_name);
    reject_symlink_or_non_file_if_present(&final_path)?;

    let expected_sha = Sha256::digest(bytes);
    let staged = StageTempFile::create_and_write(dir, bytes)?;
    verify_staged_file(staged.path(), bytes.len() as u64, &expected_sha)?;

    reject_symlink_or_non_file_if_present(&final_path)?;
    staged.persist(&final_path)?;
    sync_dir_best_effort(dir);
    Ok(())
}

/// Reads and validates `doc_dir/manifest.json` against [`MAX_MANIFEST_BYTES`],
/// [`MANIFEST_SCHEMA_VERSION`], `expected_doc_key`, and strict [`VersionEntry`] invariants.
pub fn read_manifest(
    doc_dir: &Path,
    expected_doc_key: &VersionDocKey,
) -> Result<VersionManifest, VersioningError> {
    if !validate_existing_safe_dir(doc_dir)? {
        return Err(VersioningError::Io(std::io::Error::new(
            ErrorKind::NotFound,
            format!(
                "document version directory `{}` not found",
                doc_dir.display()
            ),
        )));
    }

    let manifest_path = doc_dir.join(MANIFEST_FILE_NAME);
    let meta = verify_existing_regular_file(&manifest_path)?;
    if meta.len() > MAX_MANIFEST_BYTES as u64 {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "manifest file size {} exceeds MAX_MANIFEST_BYTES {MAX_MANIFEST_BYTES}",
            meta.len()
        )));
    }

    let bytes = read_file_bounded(&manifest_path, MAX_MANIFEST_BYTES)?;
    let manifest: VersionManifest = serde_json::from_slice(&bytes)
        .map_err(|err| VersioningError::CorruptManifest(err.to_string()))?;

    manifest
        .validate(Some(expected_doc_key))
        .map_err(map_loaded_manifest_err)?;
    Ok(manifest)
}

/// Validates and atomically persists `manifest` to `doc_dir/manifest.json`.
pub fn write_manifest(doc_dir: &Path, manifest: &VersionManifest) -> Result<(), VersioningError> {
    manifest.validate(None)?;
    let encoded = serde_json::to_vec(manifest)
        .map_err(|err| VersioningError::CorruptManifest(err.to_string()))?;
    if encoded.len() > MAX_MANIFEST_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "manifest JSON length {} exceeds MAX_MANIFEST_BYTES {MAX_MANIFEST_BYTES}",
            encoded.len()
        )));
    }
    atomic_write_verified(doc_dir, MANIFEST_FILE_NAME, &encoded)
}

/// Computes the lowercase 64-character SHA-256 hexadecimal digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn read_file_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, VersioningError> {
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
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "file {} exceeds bounded read cap {max_bytes}",
            path.display()
        )));
    }
    Ok(buf)
}

fn map_loaded_manifest_err(err: VersioningError) -> VersioningError {
    match err {
        VersioningError::InvalidDocKey(msg) => {
            VersioningError::CorruptManifest(format!("invalid doc_key in manifest: {msg}"))
        }
        VersioningError::InvalidVersionId(msg) => {
            VersioningError::CorruptManifest(format!("invalid version_id in manifest: {msg}"))
        }
        VersioningError::InvalidLabel(msg) => {
            VersioningError::CorruptManifest(format!("invalid label in manifest: {msg}"))
        }
        other => other,
    }
}

struct StageTempFile {
    path: PathBuf,
    armed: bool,
}

impl StageTempFile {
    fn create_and_write(dir: &Path, bytes: &[u8]) -> Result<Self, VersioningError> {
        let (mut file, staged) = open_unique_temp_file(dir)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        Ok(staged)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn persist(mut self, dest: &Path) -> Result<(), VersioningError> {
        rename_with_windows_retry(&self.path, dest)?;
        self.armed = false;
        Ok(())
    }
}

impl Drop for StageTempFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn open_unique_temp_file(dir: &Path) -> Result<(File, StageTempFile), VersioningError> {
    const MAX_COLLISION_RETRIES: usize = 8;

    let pid = std::process::id();
    for _ in 0..MAX_COLLISION_RETRIES {
        let mut rand_bytes = [0u8; TEMP_RAND_BYTES];
        getrandom::fill(&mut rand_bytes)
            .map_err(|err| VersioningError::Io(std::io::Error::other(err.to_string())))?;
        let name = format!(".tmp.{pid}.{}", hex::encode(rand_bytes));
        let path = dir.join(name);

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(file) => {
                let guard = StageTempFile { path, armed: true };
                return Ok((file, guard));
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(VersioningError::Io(err)),
        }
    }

    Err(VersioningError::Io(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique staging temp file",
    )))
}

fn verify_staged_file(
    staged_path: &Path,
    expected_len: u64,
    expected_sha256: &[u8],
) -> Result<(), VersioningError> {
    verify_regular_file_digest(staged_path, expected_len, expected_sha256, "staged")
}

pub(crate) fn verify_regular_file_digest(
    path: &Path,
    expected_len: u64,
    expected_sha256: &[u8],
    kind_label: &str,
) -> Result<(), VersioningError> {
    let meta = verify_existing_regular_file(path)?;
    if meta.len() != expected_len {
        return Err(VersioningError::Io(std::io::Error::new(
            ErrorKind::InvalidData,
            format!(
                "{kind_label} file length {} does not match expected {expected_len}",
                meta.len()
            ),
        )));
    }

    let file = File::open(path)?;
    let mut limited = file.take(expected_len.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buf = [0u8; VERIFY_CHUNK_BYTES];
    let mut total_read = 0u64;
    loop {
        let n = limited.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total_read = total_read.saturating_add(n as u64);
        if total_read > expected_len {
            return Err(VersioningError::Io(std::io::Error::new(
                ErrorKind::InvalidData,
                format!("{kind_label} file exceeded expected length during verification"),
            )));
        }
        hasher.update(&buf[..n]);
    }

    if total_read != expected_len {
        return Err(VersioningError::Io(std::io::Error::new(
            ErrorKind::InvalidData,
            format!("{kind_label} read length {total_read} does not match expected {expected_len}"),
        )));
    }

    let actual_sha = hasher.finalize();
    if actual_sha.as_slice() != expected_sha256 {
        return Err(VersioningError::Io(std::io::Error::new(
            ErrorKind::InvalidData,
            format!("{kind_label} file SHA-256 digest mismatch after fsync"),
        )));
    }
    Ok(())
}

const MAX_RENAME_RETRIES: usize = 8;

fn rename_with_windows_retry(from: &Path, to: &Path) -> Result<(), VersioningError> {
    for attempt in 0..MAX_RENAME_RETRIES {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < MAX_RENAME_RETRIES && is_transient_windows_error(&err) => {
                backoff_retry(attempt);
            }
            Err(err) => return Err(VersioningError::Io(err)),
        }
    }
    unreachable!("loop always returns on final attempt")
}

fn validate_safe_file_name(file_name: &str) -> Result<(), VersioningError> {
    if file_name.is_empty()
        || file_name == "."
        || file_name == ".."
        || file_name.contains("..")
        || file_name.starts_with(".tmp.")
        || file_name.bytes().any(|b| b == b'/' || b == b'\\' || b == 0)
        || file_name.chars().any(char::is_control)
    {
        return Err(VersioningError::PathUnsafe(format!(
            "unsafe target filename `{file_name}`"
        )));
    }

    let mut comps = Path::new(file_name).components();
    let is_single_normal =
        matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none();
    if !is_single_normal || is_reserved_dos_device_name(file_name) {
        return Err(VersioningError::PathUnsafe(format!(
            "unsafe target filename `{file_name}`"
        )));
    }
    Ok(())
}

fn is_reserved_dos_device_name(file_name: &str) -> bool {
    let stem = file_name
        .trim_end_matches([' ', '.'])
        .split('.')
        .next()
        .unwrap_or("");
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let bytes = stem.as_bytes();
    if bytes.len() == 4 && matches!(bytes[3], b'1'..=b'9') {
        let prefix = &stem[..3];
        return prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT");
    }
    false
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        MANIFEST_FILE_NAME, VersionEntry, VersionKind, VersionManifest, atomic_write_verified,
        read_manifest, sha256_hex, validate_version_id, validate_version_label, write_manifest,
    };
    use crate::error::VersioningError;
    use crate::limits::{
        MANIFEST_SCHEMA_VERSION, MAX_MANIFEST_BYTES, MAX_VERSION_ID_BYTES, MAX_VERSION_LABEL_BYTES,
    };
    use crate::lock::VersionDocKey;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rust-docx-versioning-manifest-{name}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn count_tmp_files(dir: &Path) -> usize {
        fs::read_dir(dir)
            .expect("read dir")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp."))
            .count()
    }

    #[test]
    fn manifest_atomic_round_trip_and_corruption_detection() {
        let root = TempDirGuard::new("roundtrip");
        let doc_key = VersionDocKey::from_stable_id("manifest-doc-1").expect("doc key");
        let other_key = VersionDocKey::from_stable_id("manifest-doc-2").expect("other key");
        let doc_dir = root.path().join(doc_key.as_str());

        let sha_a = sha256_hex(b"blob-a").into_boxed_str();
        let sha_b = sha256_hex(b"blob-b").into_boxed_str();

        let manifest = VersionManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            doc_key: doc_key.clone(),
            source_display_name: Some("Proposal.docx".to_owned()),
            entries: vec![
                VersionEntry {
                    version_id: "ver_0001".into(),
                    sha256_hex: sha_a,
                    byte_len: 6,
                    kind: VersionKind::AutoSave,
                    pinned: false,
                    label: None,
                    author: "Alice".into(),
                    created_epoch_secs: 1_700_000_000,
                },
                VersionEntry {
                    version_id: "ver_0002".into(),
                    sha256_hex: sha_b,
                    byte_len: 6,
                    kind: VersionKind::Named,
                    pinned: true,
                    label: Some("Baseline".into()),
                    author: "Bob".into(),
                    created_epoch_secs: 1_700_000_120,
                },
            ],
        };

        assert_eq!(manifest.entries[0].version_id(), "ver_0001");
        assert_eq!(manifest.entries[0].byte_len(), 6);
        assert_eq!(manifest.entries[0].kind(), VersionKind::AutoSave);
        assert!(!manifest.entries[0].is_pinned());
        assert_eq!(manifest.entries[0].label(), None);
        assert_eq!(manifest.entries[1].label(), Some("Baseline"));
        assert_eq!(manifest.entries[1].author(), "Bob");
        assert_eq!(manifest.entries[1].created_epoch_secs(), 1_700_000_120);

        let encoded = serde_json::to_vec(&manifest).expect("serialize manifest");
        atomic_write_verified(&doc_dir, MANIFEST_FILE_NAME, &encoded)
            .expect("atomic_write_verified manifest");
        assert_eq!(count_tmp_files(&doc_dir), 0);

        let reloaded = read_manifest(&doc_dir, &doc_key).expect("read manifest");
        assert_eq!(reloaded, manifest);

        // Overwrite via write_manifest and reload again.
        let mut updated = manifest.clone();
        updated.entries[0].pinned = true;
        write_manifest(&doc_dir, &updated).expect("write_manifest");
        assert_eq!(count_tmp_files(&doc_dir), 0);
        assert_eq!(
            read_manifest(&doc_dir, &doc_key).expect("reload updated"),
            updated
        );

        // Truncated/invalid JSON fails with CorruptManifest.
        let manifest_path = doc_dir.join(MANIFEST_FILE_NAME);
        fs::write(&manifest_path, b"{\"schema_version\":1,").expect("corrupt json");
        assert!(matches!(
            read_manifest(&doc_dir, &doc_key),
            Err(VersioningError::CorruptManifest(_))
        ));

        // Wrong schema_version fails with CorruptManifest.
        let wrong_schema = VersionManifest {
            schema_version: MANIFEST_SCHEMA_VERSION + 1,
            ..manifest.clone()
        };
        fs::write(
            &manifest_path,
            serde_json::to_vec(&wrong_schema).expect("serialize wrong schema"),
        )
        .expect("write wrong schema");
        assert!(matches!(
            read_manifest(&doc_dir, &doc_key),
            Err(VersioningError::CorruptManifest(_))
        ));

        // Mismatched doc_key fails with CorruptManifest.
        let mismatched = VersionManifest {
            doc_key: other_key,
            ..manifest.clone()
        };
        fs::write(
            &manifest_path,
            serde_json::to_vec(&mismatched).expect("serialize mismatched"),
        )
        .expect("write mismatched");
        assert!(matches!(
            read_manifest(&doc_dir, &doc_key),
            Err(VersioningError::CorruptManifest(_))
        ));

        // Invalid entry version_id / sha256_hex / oversized label inside manifest JSON fail with CorruptManifest.
        let mut bad_id_manifest = manifest.clone();
        bad_id_manifest.entries[0].version_id = "../escape".into();
        fs::write(
            &manifest_path,
            serde_json::to_vec(&bad_id_manifest).expect("serialize bad id"),
        )
        .expect("write bad id manifest");
        assert!(matches!(
            read_manifest(&doc_dir, &doc_key),
            Err(VersioningError::CorruptManifest(_))
        ));

        let mut bad_sha_manifest = manifest;
        bad_sha_manifest.entries[0].sha256_hex = "A".repeat(64).into_boxed_str();
        fs::write(
            &manifest_path,
            serde_json::to_vec(&bad_sha_manifest).expect("serialize bad sha"),
        )
        .expect("write bad sha manifest");
        assert!(matches!(
            read_manifest(&doc_dir, &doc_key),
            Err(VersioningError::CorruptManifest(_))
        ));

        // Oversized manifest (> MAX_MANIFEST_BYTES) fails with ResourceLimitExceeded.
        fs::write(&manifest_path, vec![b' '; MAX_MANIFEST_BYTES + 1]).expect("write oversized");
        assert!(matches!(
            read_manifest(&doc_dir, &doc_key),
            Err(VersioningError::ResourceLimitExceeded(_))
        ));
    }

    #[test]
    fn atomic_write_and_validators_reject_unsafe_targets_and_invalid_fields() {
        let root = TempDirGuard::new("safety");
        let doc_dir = root.path().join("doc");

        for unsafe_name in [
            "",
            ".",
            "..",
            "../escape.json",
            "sub/file.json",
            r"sub\file.json",
            "bad\0name.json",
            "line\nbreak.json",
            ".tmp.1.2",
            "NUL",
            "CON.json",
            "C:manifest.json",
        ] {
            assert!(
                matches!(
                    atomic_write_verified(&doc_dir, unsafe_name, b"hello"),
                    Err(VersioningError::PathUnsafe(_))
                ),
                "expected PathUnsafe for {unsafe_name:?}"
            );
        }

        // If target path is an existing directory, atomic_write_verified fails closed and leaves zero .tmp.*.
        fs::create_dir_all(doc_dir.join("dir_target")).expect("create dir target");
        assert!(matches!(
            atomic_write_verified(&doc_dir, "dir_target", b"hello"),
            Err(VersioningError::PathUnsafe(_))
        ));
        assert_eq!(count_tmp_files(&doc_dir), 0);

        // Version id & label bounds.
        assert!(validate_version_id("v_1-abc").is_ok());
        assert!(matches!(
            validate_version_id(""),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            validate_version_id("../x"),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            validate_version_id(&"x".repeat(MAX_VERSION_ID_BYTES + 1)),
            Err(VersioningError::InvalidVersionId(_))
        ));

        assert!(validate_version_label("Before Q4 edits").is_ok());
        assert!(matches!(
            validate_version_label("   "),
            Err(VersioningError::InvalidLabel(_))
        ));
        assert!(matches!(
            validate_version_label("bad\0label"),
            Err(VersioningError::InvalidLabel(_))
        ));
        assert!(matches!(
            validate_version_label(&"z".repeat(MAX_VERSION_LABEL_BYTES + 1)),
            Err(VersioningError::InvalidLabel(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn read_manifest_and_atomic_write_reject_unix_symlinks() {
        let root = TempDirGuard::new("unix-sym");
        let outside = root.path().join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        let outside_file = outside.join("manifest.json");
        fs::write(&outside_file, b"{}").expect("outside file");

        let doc_key = VersionDocKey::from_stable_id("sym-manifest").expect("doc key");
        let doc_dir = root.path().join(doc_key.as_str());
        fs::create_dir_all(&doc_dir).expect("doc dir");
        std::os::unix::fs::symlink(&outside_file, doc_dir.join(MANIFEST_FILE_NAME))
            .expect("symlink manifest");

        assert!(matches!(
            read_manifest(&doc_dir, &doc_key),
            Err(VersioningError::PathUnsafe(_))
        ));
        assert!(matches!(
            atomic_write_verified(&doc_dir, MANIFEST_FILE_NAME, b"{}"),
            Err(VersioningError::PathUnsafe(_))
        ));
    }

    #[test]
    fn rename_retry_backoff_sleeps_after_initial_yields() {
        use std::time::Duration;

        use crate::lock::retry_backoff_duration;

        let mut slept = 0usize;
        for attempt in 0..super::MAX_RENAME_RETRIES {
            let expected = if attempt < 4 {
                None
            } else {
                if attempt + 1 < super::MAX_RENAME_RETRIES {
                    slept += 1;
                }
                Some(Duration::from_millis(1))
            };
            assert_eq!(
                retry_backoff_duration(attempt),
                expected,
                "unexpected backoff duration at attempt {attempt}"
            );
        }
        assert!(
            slept >= 3,
            "rename retry budget must execute sleeping backoff retries, observed {slept}"
        );
    }
}
