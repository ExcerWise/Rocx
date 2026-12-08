use std::fmt;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::VersioningError;

const PATH_KEY_DOMAIN: &[u8] = b"docx-versioning:path:v1\0";
const ID_KEY_DOMAIN: &[u8] = b"docx-versioning:id:v1\0";

/// Validated lowercase 64-character SHA-256 hex key identifying a versioned document.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct VersionDocKey(Arc<str>);

impl VersionDocKey {
    /// Validates and constructs a [`VersionDocKey`] from a 64-character lowercase hex digest.
    pub fn new(raw: impl Into<String>) -> Result<Self, VersioningError> {
        let value = raw.into();
        if !is_valid_lower_sha256_hex(&value) {
            return Err(VersioningError::InvalidDocKey(value));
        }
        Ok(Self(Arc::from(value)))
    }

    /// Deterministically derives a [`VersionDocKey`] from an already-canonicalized document path.
    ///
    /// Rejects empty paths, NUL bytes, `.` segments, and `..` traversal components.
    pub fn from_canonical_path(path: &Path) -> Result<Self, VersioningError> {
        let bytes = path.as_os_str().as_encoded_bytes();
        if bytes.is_empty() || bytes.contains(&0) {
            return Err(VersioningError::InvalidDocKey(path.display().to_string()));
        }
        if path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(VersioningError::InvalidDocKey(path.display().to_string()));
        }

        let mut hasher = Sha256::new();
        hasher.update(PATH_KEY_DOMAIN);
        hasher.update(bytes);
        let digest = hex::encode(hasher.finalize());
        Ok(Self(Arc::from(digest)))
    }

    /// Deterministically derives a [`VersionDocKey`] from an explicit stable document identifier.
    ///
    /// Rejects empty strings and control characters (including NUL bytes).
    pub fn from_stable_id(stable_id: &str) -> Result<Self, VersioningError> {
        if stable_id.is_empty() || stable_id.chars().any(char::is_control) {
            return Err(VersioningError::InvalidDocKey(stable_id.to_owned()));
        }

        let mut hasher = Sha256::new();
        hasher.update(ID_KEY_DOMAIN);
        hasher.update(stable_id.as_bytes());
        let digest = hex::encode(hasher.finalize());
        Ok(Self(Arc::from(digest)))
    }

    /// Returns the validated 64-character lowercase hexadecimal key string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VersionDocKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for VersionDocKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for VersionDocKey {
    type Error = VersioningError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// Exclusive OS advisory lock over `<versions_root>/<doc_key>.lock` held until [`Drop`].
///
/// The lock file lives as a sibling of `<versions_root>/<doc_key>/` (never inside it) so
/// `<doc_key>/` can be removed cleanly on Windows while the owner retains exclusivity.
#[derive(Debug)]
pub struct VersionLock {
    doc_key: VersionDocKey,
    lock_path: PathBuf,
    file: Option<File>,
    remove_on_drop: AtomicBool,
}

impl VersionLock {
    /// Ensures `versions_root` is a safe directory, opens `<versions_root>/<doc_key>.lock`,
    /// and attempts non-blocking exclusive OS advisory locking (`File::try_lock`).
    pub fn try_acquire(
        versions_root: &Path,
        doc_key: &VersionDocKey,
    ) -> Result<Self, VersioningError> {
        ensure_safe_dir(versions_root)?;

        let lock_path = lock_file_path(versions_root, doc_key);
        let file = acquire_platform_lock(&lock_path, doc_key)?;

        Ok(Self {
            doc_key: doc_key.clone(),
            lock_path,
            file: Some(file),
            remove_on_drop: AtomicBool::new(false),
        })
    }

    /// Returns the locked [`VersionDocKey`].
    #[must_use]
    pub const fn doc_key(&self) -> &VersionDocKey {
        &self.doc_key
    }

    /// Returns the filesystem path of the sibling `.lock` file.
    #[must_use]
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    /// Releases the OS advisory lock and removes `<doc_key>.lock` best-effort using the
    /// platform-safe unlink order.
    pub fn unlock_and_remove(mut self) {
        self.remove_on_drop.store(true, Ordering::Release);
        self.release();
    }

    fn release(&mut self) {
        let remove = self.remove_on_drop.load(Ordering::Acquire);
        let Some(file) = self.file.take() else {
            return;
        };

        #[cfg(unix)]
        {
            if remove {
                remove_unix_lock_if_same_inode(&file, &self.lock_path);
            }
            let _ = file.unlock();
            drop(file);
        }

        #[cfg(not(unix))]
        {
            let _ = file.unlock();
            drop(file);
            if remove {
                let _ = fs::remove_file(&self.lock_path);
            }
        }
    }
}

impl Drop for VersionLock {
    fn drop(&mut self) {
        self.release();
    }
}

pub(crate) fn is_valid_lower_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(crate) fn lock_file_path(versions_root: &Path, doc_key: &VersionDocKey) -> PathBuf {
    versions_root.join(format!("{}.lock", doc_key.as_str()))
}

fn acquire_platform_lock(
    lock_path: &Path,
    doc_key: &VersionDocKey,
) -> Result<File, VersioningError> {
    #[cfg(windows)]
    {
        acquire_windows_lock(lock_path, doc_key)
    }
    #[cfg(unix)]
    {
        acquire_unix_lock(lock_path, doc_key)
    }
    #[cfg(not(any(windows, unix)))]
    {
        acquire_fallback_lock(lock_path, doc_key)
    }
}

#[cfg(windows)]
fn acquire_windows_lock(
    lock_path: &Path,
    doc_key: &VersionDocKey,
) -> Result<File, VersioningError> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const MAX_OPEN_RETRIES: usize = 16;

    let mut opts = OpenOptions::new();
    opts.read(true)
        .write(true)
        .create(true)
        // Omit FILE_SHARE_DELETE so concurrent fs::remove_file cannot place an active holder's
        // lock handle into STATUS_DELETE_PENDING.
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);

    for attempt in 0..MAX_OPEN_RETRIES {
        let can_retry = attempt + 1 < MAX_OPEN_RETRIES;
        match reject_symlink_or_non_file_if_present(lock_path) {
            Ok(()) => {}
            Err(VersioningError::Io(err)) if can_retry && is_transient_windows_error(&err) => {
                backoff_retry(attempt);
                continue;
            }
            Err(err) => return Err(err),
        }

        let file = match opts.open(lock_path) {
            Ok(file) => file,
            Err(err) if can_retry && is_transient_windows_error(&err) => {
                backoff_retry(attempt);
                continue;
            }
            Err(err) => return Err(VersioningError::Io(err)),
        };

        return finish_windows_lock(file, lock_path, doc_key);
    }

    Err(VersioningError::LockHeld(doc_key.as_str().to_owned()))
}

#[cfg(windows)]
fn finish_windows_lock(
    file: File,
    lock_path: &Path,
    doc_key: &VersionDocKey,
) -> Result<File, VersioningError> {
    validate_open_regular_file(&file, lock_path)?;
    reject_symlink_or_non_file_if_present(lock_path)?;
    try_lock_file(file, doc_key)
}

#[cfg(unix)]
fn acquire_unix_lock(lock_path: &Path, doc_key: &VersionDocKey) -> Result<File, VersioningError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    const MAX_UNIX_RETRIES: usize = 8;

    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).mode(0o600);

    for _attempt in 0..=MAX_UNIX_RETRIES {
        reject_symlink_or_non_file_if_present(lock_path)?;
        let file = opts.open(lock_path)?;
        let handle_meta = validate_open_regular_file(&file, lock_path)?;
        let file = try_lock_file(file, doc_key)?;

        match fs::symlink_metadata(lock_path) {
            Ok(path_meta) => {
                if path_meta.file_type().is_symlink() || !path_meta.is_file() {
                    let _ = file.unlock();
                    return Err(VersioningError::PathUnsafe(format!(
                        "{}: lock path cannot be a symbolic link",
                        lock_path.display()
                    )));
                }
                if (handle_meta.dev(), handle_meta.ino()) == (path_meta.dev(), path_meta.ino()) {
                    return Ok(file);
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                let _ = file.unlock();
                return Err(VersioningError::Io(err));
            }
        }

        let _ = file.unlock();
        std::thread::yield_now();
    }

    Err(VersioningError::LockHeld(doc_key.as_str().to_owned()))
}

#[cfg(unix)]
fn remove_unix_lock_if_same_inode(file: &File, lock_path: &Path) {
    use std::os::unix::fs::MetadataExt;

    let Ok(handle_meta) = file.metadata() else {
        return;
    };
    let Ok(path_meta) = fs::symlink_metadata(lock_path) else {
        return;
    };
    if !path_meta.file_type().is_symlink()
        && path_meta.is_file()
        && (handle_meta.dev(), handle_meta.ino()) == (path_meta.dev(), path_meta.ino())
    {
        let _ = fs::remove_file(lock_path);
    }
}

#[cfg(not(any(windows, unix)))]
fn acquire_fallback_lock(
    lock_path: &Path,
    doc_key: &VersionDocKey,
) -> Result<File, VersioningError> {
    reject_symlink_or_non_file_if_present(lock_path)?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    let file = opts.open(lock_path)?;
    validate_open_regular_file(&file, lock_path)?;
    reject_symlink_or_non_file_if_present(lock_path)?;
    try_lock_file(file, doc_key)
}

fn validate_open_regular_file(file: &File, path: &Path) -> Result<Metadata, VersioningError> {
    let handle_meta = file.metadata()?;
    if !handle_meta.is_file() {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: target is not a regular file",
            path.display()
        )));
    }
    Ok(handle_meta)
}

fn try_lock_file(file: File, doc_key: &VersionDocKey) -> Result<File, VersioningError> {
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(VersioningError::LockHeld(doc_key.as_str().to_owned()))
        }
        Err(std::fs::TryLockError::Error(err)) if err.kind() == ErrorKind::WouldBlock => {
            Err(VersioningError::LockHeld(doc_key.as_str().to_owned()))
        }
        Err(std::fs::TryLockError::Error(err)) => Err(VersioningError::Io(err)),
    }
}

#[cfg(windows)]
pub(crate) fn is_transient_windows_error(err: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    matches!(
        err.raw_os_error(),
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
    )
}

#[cfg(not(windows))]
pub(crate) fn is_transient_windows_error(_err: &std::io::Error) -> bool {
    false
}

pub(crate) const fn retry_backoff_duration(attempt: usize) -> Option<std::time::Duration> {
    const YIELD_ATTEMPTS: usize = 4;

    if attempt < YIELD_ATTEMPTS {
        None
    } else {
        Some(std::time::Duration::from_millis(1))
    }
}

pub(crate) fn backoff_retry(attempt: usize) {
    match retry_backoff_duration(attempt) {
        None => std::thread::yield_now(),
        Some(delay) => std::thread::sleep(delay),
    }
}

pub(crate) fn ensure_safe_dir(dir: &Path) -> Result<(), VersioningError> {
    let raw_bytes = dir.as_os_str().as_encoded_bytes();
    if raw_bytes.is_empty() || raw_bytes.contains(&0) {
        return Err(VersioningError::PathUnsafe(
            "versioning directory path cannot be empty or contain NUL".to_owned(),
        ));
    }

    match fs::symlink_metadata(dir) {
        Ok(meta) => validate_real_dir(dir, &meta),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(dir)?;
            let meta = fs::symlink_metadata(dir)?;
            validate_real_dir(dir, &meta)
        }
        Err(err) => Err(VersioningError::Io(err)),
    }
}

pub(crate) fn validate_existing_safe_dir(dir: &Path) -> Result<bool, VersioningError> {
    let raw_bytes = dir.as_os_str().as_encoded_bytes();
    if raw_bytes.is_empty() || raw_bytes.contains(&0) {
        return Err(VersioningError::PathUnsafe(
            "versioning directory path cannot be empty or contain NUL".to_owned(),
        ));
    }

    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            validate_real_dir(dir, &meta)?;
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(VersioningError::Io(err)),
    }
}

pub(crate) fn validate_real_dir(dir: &Path, meta: &Metadata) -> Result<(), VersioningError> {
    if meta.file_type().is_symlink() {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: directory cannot be a symbolic link or junction",
            dir.display()
        )));
    }
    if !meta.is_dir() {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: path exists and is not a directory",
            dir.display()
        )));
    }
    Ok(())
}

pub(crate) fn verify_existing_regular_file(path: &Path) -> Result<Metadata, VersioningError> {
    let meta = fs::symlink_metadata(path)?;
    validate_regular_file_meta(path, &meta)?;
    Ok(meta)
}

pub(crate) fn reject_symlink_or_non_file_if_present(path: &Path) -> Result<(), VersioningError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => validate_regular_file_meta(path, &meta),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(VersioningError::Io(err)),
    }
}

fn validate_regular_file_meta(path: &Path, meta: &Metadata) -> Result<(), VersioningError> {
    if meta.file_type().is_symlink() {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: file path cannot be a symbolic link",
            path.display()
        )));
    }
    if !meta.is_file() {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: path exists and is not a regular file",
            path.display()
        )));
    }
    Ok(())
}

pub(crate) fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{VersionDocKey, VersionLock};
    use crate::error::VersioningError;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rust-docx-versioning-lock-{name}-{}-{seq}",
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

    #[test]
    fn doc_key_derivation_is_deterministic_and_rejects_traversal_on_deserialize() {
        let k1 = VersionDocKey::from_canonical_path(Path::new("/docs/report.docx"))
            .expect("canonical path key");
        let k2 = VersionDocKey::from_canonical_path(Path::new("/docs/report.docx"))
            .expect("deterministic canonical path key");
        assert_eq!(k1, k2);
        assert_eq!(k1.as_str().len(), 64);
        assert!(
            k1.as_str()
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        );

        let k_other = VersionDocKey::from_canonical_path(Path::new("/docs/other.docx"))
            .expect("distinct path key");
        assert_ne!(k1, k_other);

        let id1 = VersionDocKey::from_stable_id("uuid-1234").expect("stable id key");
        let id2 = VersionDocKey::from_stable_id("uuid-1234").expect("deterministic stable id");
        assert_eq!(id1, id2);
        assert_eq!(id1.as_str().len(), 64);
        assert_ne!(
            id1,
            VersionDocKey::from_canonical_path(Path::new("uuid-1234")).expect("path vs id")
        );

        let json_ok = serde_json::to_string(&k1).expect("serialize doc key");
        let decoded: VersionDocKey = serde_json::from_str(&json_ok).expect("round-trip doc key");
        assert_eq!(decoded, k1);

        let valid_hex = "0123456789abcdef".repeat(4);
        assert_eq!(
            VersionDocKey::new(valid_hex.clone())
                .expect("valid hex")
                .as_str(),
            valid_hex
        );

        let uppercase_64 = "A".repeat(64);
        let non_hex_64 = "g".repeat(64);
        let too_short = "a".repeat(63);
        let too_long = "a".repeat(65);
        let nul_64 = format!("{}\0", "a".repeat(63));
        let traversal_64 = format!("../{}", "a".repeat(61));
        for bad in [
            "",
            "../",
            "..",
            uppercase_64.as_str(),
            non_hex_64.as_str(),
            too_short.as_str(),
            too_long.as_str(),
            nul_64.as_str(),
            traversal_64.as_str(),
        ] {
            assert!(
                matches!(
                    VersionDocKey::new(bad),
                    Err(VersioningError::InvalidDocKey(_))
                ),
                "new() must reject {bad:?}"
            );
            let encoded = serde_json::to_string(bad).expect("serialize bad string");
            assert!(
                serde_json::from_str::<VersionDocKey>(&encoded).is_err(),
                "serde_json::from_str must reject {bad:?}"
            );
        }

        assert!(matches!(
            VersionDocKey::from_canonical_path(Path::new("")),
            Err(VersioningError::InvalidDocKey(_))
        ));
        assert!(matches!(
            VersionDocKey::from_canonical_path(Path::new("/docs/../secret.docx")),
            Err(VersioningError::InvalidDocKey(_))
        ));
        assert!(matches!(
            VersionDocKey::from_canonical_path(Path::new("./secret.docx")),
            Err(VersioningError::InvalidDocKey(_))
        ));
        assert!(matches!(
            VersionDocKey::from_stable_id(""),
            Err(VersioningError::InvalidDocKey(_))
        ));
        assert!(matches!(
            VersionDocKey::from_stable_id("bad\0id"),
            Err(VersioningError::InvalidDocKey(_))
        ));
    }

    #[test]
    fn version_lock_enforces_exclusivity_and_releases_on_drop() {
        let dir = TempDirGuard::new("exclusivity");
        let doc_key = VersionDocKey::from_stable_id("lock-test-doc").expect("doc key");

        let lock1 = VersionLock::try_acquire(dir.path(), &doc_key).expect("acquire first lock");
        assert_eq!(lock1.doc_key(), &doc_key);
        assert_eq!(
            lock1.lock_path(),
            dir.path().join(format!("{}.lock", doc_key.as_str()))
        );
        assert!(lock1.lock_path().exists());
        assert!(!dir.path().join(doc_key.as_str()).exists());

        let second = VersionLock::try_acquire(dir.path(), &doc_key);
        assert!(
            matches!(second, Err(VersioningError::LockHeld(_))),
            "second lock acquisition must fail with LockHeld, got {second:?}"
        );

        drop(lock1);

        let lock2 = VersionLock::try_acquire(dir.path(), &doc_key).expect("re-acquire after drop");
        let lock_path = lock2.lock_path().to_path_buf();
        lock2.unlock_and_remove();
        assert!(!lock_path.exists());
    }

    #[test]
    fn version_lock_rejects_non_dir_root_and_dir_shaped_lock_target() {
        let dir = TempDirGuard::new("hazards");
        let doc_key = VersionDocKey::from_stable_id("hazard-doc").expect("doc key");

        let file_root = dir.path().join("file-root");
        fs::write(&file_root, b"not-a-dir").expect("write file root");
        assert!(matches!(
            VersionLock::try_acquire(&file_root, &doc_key),
            Err(VersioningError::PathUnsafe(_))
        ));

        let hazard_root = dir.path().join("hazard-root");
        let lock_as_dir = hazard_root.join(format!("{}.lock", doc_key.as_str()));
        fs::create_dir_all(&lock_as_dir).expect("create directory at lock path");
        assert!(matches!(
            VersionLock::try_acquire(&hazard_root, &doc_key),
            Err(VersioningError::PathUnsafe(_))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn version_lock_rejects_windows_ntfs_junction_root_and_lock_target() {
        use std::process::Command;

        let dir = TempDirGuard::new("win-junction");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        let junc_root = dir.path().join("junc-root");

        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc_root)
            .arg(&outside)
            .status()
            .expect("run mklink /J");
        assert!(status.success(), "mklink /J must succeed");

        let doc_key = VersionDocKey::from_stable_id("junc-doc").expect("doc key");
        assert!(matches!(
            VersionLock::try_acquire(&junc_root, &doc_key),
            Err(VersioningError::PathUnsafe(_))
        ));

        let _ = fs::remove_dir(&junc_root);
    }

    #[cfg(unix)]
    #[test]
    fn version_lock_rejects_unix_symlinks() {
        let dir = TempDirGuard::new("unix-symlink");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        let sym_root = dir.path().join("sym-root");
        std::os::unix::fs::symlink(&outside, &sym_root).expect("create dir symlink");

        let doc_key = VersionDocKey::from_stable_id("sym-doc").expect("doc key");
        assert!(matches!(
            VersionLock::try_acquire(&sym_root, &doc_key),
            Err(VersioningError::PathUnsafe(_))
        ));

        let real_root = dir.path().join("real-root");
        fs::create_dir_all(&real_root).expect("real root");
        let outside_file = outside.join("target.lock");
        fs::write(&outside_file, b"").expect("write outside lock file");
        std::os::unix::fs::symlink(
            &outside_file,
            real_root.join(format!("{}.lock", doc_key.as_str())),
        )
        .expect("create lock symlink");
        assert!(matches!(
            VersionLock::try_acquire(&real_root, &doc_key),
            Err(VersioningError::PathUnsafe(_))
        ));
    }
}
