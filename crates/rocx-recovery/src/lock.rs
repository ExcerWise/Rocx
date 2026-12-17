use std::fmt;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::RecoveryError;
use crate::limits::MAX_DOCUMENT_ID_LEN;

/// Validated crash-recovery document identifier restricted to `[A-Za-z0-9_-]{1,64}`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct DocumentId(Arc<str>);

impl DocumentId {
    /// Validates and constructs a [`DocumentId`], rejecting empty strings, traversal
    /// characters, whitespace, control characters, non-ASCII characters, and lengths above `64`.
    pub fn new(raw: impl Into<String>) -> Result<Self, RecoveryError> {
        let value = raw.into();
        if value.is_empty() || value.len() > MAX_DOCUMENT_ID_LEN {
            return Err(RecoveryError::InvalidDocumentId(value));
        }
        if !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(RecoveryError::InvalidDocumentId(value));
        }
        Ok(Self(Arc::from(value)))
    }

    /// Returns the validated identifier string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DocumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for DocumentId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DocumentId {
    type Error = RecoveryError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// Exclusive OS advisory lock over `<recovery_dir>/<doc_id>.lock` held until [`Drop`].
///
/// The lock file lives as a sibling of `<recovery_dir>/<doc_id>/` (never inside it) so the
/// snapshot directory can be deleted cleanly on Windows while the owner retains this lock.
#[derive(Debug)]
pub struct DocumentLock {
    doc_id: DocumentId,
    lock_path: PathBuf,
    file: Option<File>,
    remove_on_drop: AtomicBool,
}

impl DocumentLock {
    /// Ensures `recovery_dir` is a safe directory, opens `<recovery_dir>/<doc_id>.lock` without
    /// truncating it, and attempts non-blocking exclusive advisory locking (`File::try_lock`).
    pub fn try_acquire(recovery_dir: &Path, doc_id: &DocumentId) -> Result<Self, RecoveryError> {
        ensure_safe_dir(recovery_dir)?;

        let lock_path = lock_file_path(recovery_dir, doc_id);
        let file = acquire_platform_lock(&lock_path, doc_id)?;

        Ok(Self {
            doc_id: doc_id.clone(),
            lock_path,
            file: Some(file),
            remove_on_drop: AtomicBool::new(false),
        })
    }

    /// Returns the locked [`DocumentId`].
    #[must_use]
    pub const fn doc_id(&self) -> &DocumentId {
        &self.doc_id
    }

    /// Returns the filesystem path of the sibling `.lock` file.
    #[must_use]
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    /// Marks `<doc_id>.lock` for best-effort deletion when the final lock reference drops.
    pub(crate) fn mark_remove_on_drop(&self) {
        self.remove_on_drop.store(true, Ordering::Release);
    }

    /// Releases the OS advisory lock and removes `<doc_id>.lock` best-effort using the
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

impl Drop for DocumentLock {
    fn drop(&mut self) {
        self.release();
    }
}

// All writers take their document lock first. Keep a stable, zero-byte
// lock file outside the document ID namespace for cross-process accounting.
pub(crate) fn lock_profile_budget(recovery_dir: &Path) -> Result<File, RecoveryError> {
    let path = recovery_dir.join(".profile.lock");
    reject_symlink_or_non_file_if_present(&path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    validate_open_regular_file(&file, &path)?;
    file.lock()?;
    Ok(file)
}

fn acquire_platform_lock(lock_path: &Path, doc_id: &DocumentId) -> Result<File, RecoveryError> {
    #[cfg(windows)]
    {
        acquire_windows_lock(lock_path, doc_id)
    }
    #[cfg(unix)]
    {
        acquire_unix_lock(lock_path, doc_id)
    }
    #[cfg(not(any(windows, unix)))]
    {
        acquire_fallback_lock(lock_path, doc_id)
    }
}

#[cfg(windows)]
fn acquire_windows_lock(lock_path: &Path, doc_id: &DocumentId) -> Result<File, RecoveryError> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const MAX_OPEN_RETRIES: usize = 16;

    let mut opts = OpenOptions::new();
    opts.read(true)
        .write(true)
        .create(true)
        // Omit FILE_SHARE_DELETE so concurrent fs::remove_file fails cleanly instead of placing
        // an active holder's lock handle into STATUS_DELETE_PENDING.
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);

    for attempt in 0..MAX_OPEN_RETRIES {
        let can_retry = attempt + 1 < MAX_OPEN_RETRIES;
        match reject_symlink_or_non_file_if_present(lock_path) {
            Ok(()) => {}
            Err(RecoveryError::Io(err)) if can_retry && is_windows_delete_race(&err) => {
                backoff_lock_retry(attempt);
                continue;
            }
            Err(err) => return Err(err),
        }

        let file = match opts.open(lock_path) {
            Ok(file) => file,
            Err(err) if can_retry && is_windows_delete_race(&err) => {
                backoff_lock_retry(attempt);
                continue;
            }
            Err(err) => return Err(RecoveryError::Io(err)),
        };

        return finish_windows_lock(file, lock_path, doc_id);
    }

    Err(RecoveryError::DocumentLocked(doc_id.as_str().to_owned()))
}

#[cfg(windows)]
fn finish_windows_lock(
    file: File,
    lock_path: &Path,
    doc_id: &DocumentId,
) -> Result<File, RecoveryError> {
    validate_open_regular_file(&file, lock_path)?;
    reject_symlink_or_non_file_if_present(lock_path)?;
    try_lock_file(file, doc_id)
}

#[cfg(windows)]
fn is_windows_delete_race(err: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    matches!(
        err.raw_os_error(),
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
    )
}

#[cfg(windows)]
fn backoff_lock_retry(attempt: usize) {
    if attempt < 8 {
        std::thread::yield_now();
    } else {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(unix)]
fn acquire_unix_lock(lock_path: &Path, doc_id: &DocumentId) -> Result<File, RecoveryError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    const MAX_UNIX_RETRIES: usize = 8;

    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).mode(0o600);

    for _attempt in 0..=MAX_UNIX_RETRIES {
        reject_symlink_or_non_file_if_present(lock_path)?;
        let file = opts.open(lock_path)?;
        let handle_meta = validate_open_regular_file(&file, lock_path)?;
        let file = try_lock_file(file, doc_id)?;

        match fs::symlink_metadata(lock_path) {
            Ok(path_meta) => {
                if path_meta.file_type().is_symlink() || !path_meta.is_file() {
                    let _ = file.unlock();
                    return Err(RecoveryError::UnsafePath(
                        lock_path.display().to_string(),
                        "lock path cannot be a symbolic link".to_owned(),
                    ));
                }
                if (handle_meta.dev(), handle_meta.ino()) == (path_meta.dev(), path_meta.ino()) {
                    return Ok(file);
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                let _ = file.unlock();
                return Err(RecoveryError::Io(err));
            }
        }

        let _ = file.unlock();
        std::thread::yield_now();
    }

    Err(RecoveryError::DocumentLocked(doc_id.as_str().to_owned()))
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
fn acquire_fallback_lock(lock_path: &Path, doc_id: &DocumentId) -> Result<File, RecoveryError> {
    reject_symlink_or_non_file_if_present(lock_path)?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    let file = opts.open(lock_path)?;
    validate_open_regular_file(&file, lock_path)?;
    reject_symlink_or_non_file_if_present(lock_path)?;
    try_lock_file(file, doc_id)
}

fn validate_open_regular_file(file: &File, lock_path: &Path) -> Result<Metadata, RecoveryError> {
    let handle_meta = file.metadata()?;
    if !handle_meta.is_file() {
        return Err(RecoveryError::UnsafePath(
            lock_path.display().to_string(),
            "lock target is not a regular file".to_owned(),
        ));
    }
    Ok(handle_meta)
}

fn try_lock_file(file: File, doc_id: &DocumentId) -> Result<File, RecoveryError> {
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(RecoveryError::DocumentLocked(doc_id.as_str().to_owned()))
        }
        Err(std::fs::TryLockError::Error(err)) if err.kind() == ErrorKind::WouldBlock => {
            Err(RecoveryError::DocumentLocked(doc_id.as_str().to_owned()))
        }
        Err(std::fs::TryLockError::Error(err)) => Err(RecoveryError::Io(err)),
    }
}

pub(crate) fn check_existing_lock_path(path: &Path) -> Result<bool, RecoveryError> {
    #[cfg(windows)]
    {
        for attempt in 0..8 {
            match fs::symlink_metadata(path) {
                Ok(meta) => {
                    validate_lock_path_meta(path, &meta)?;
                    return Ok(true);
                }
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
                Err(err) if attempt < 7 && is_windows_delete_race(&err) => {
                    backoff_lock_retry(attempt);
                }
                Err(err) => return Err(RecoveryError::Io(err)),
            }
        }
        unreachable!()
    }
    #[cfg(not(windows))]
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            validate_lock_path_meta(path, &meta)?;
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(RecoveryError::Io(err)),
    }
}

pub(crate) fn lock_file_path(recovery_dir: &Path, doc_id: &DocumentId) -> PathBuf {
    recovery_dir.join(format!("{}.lock", doc_id.as_str()))
}

pub(crate) fn ensure_safe_dir(dir: &Path) -> Result<(), RecoveryError> {
    if dir.as_os_str().is_empty() {
        return Err(RecoveryError::UnsafePath(
            String::new(),
            "recovery directory path cannot be empty".to_owned(),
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
        Err(err) => Err(RecoveryError::Io(err)),
    }
}

pub(crate) fn validate_existing_safe_dir(dir: &Path) -> Result<bool, RecoveryError> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            validate_real_dir(dir, &meta)?;
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(RecoveryError::Io(err)),
    }
}

pub(crate) fn validate_real_dir(dir: &Path, meta: &Metadata) -> Result<(), RecoveryError> {
    if meta.file_type().is_symlink() {
        return Err(RecoveryError::UnsafePath(
            dir.display().to_string(),
            "directory cannot be a symbolic link".to_owned(),
        ));
    }
    if !meta.is_dir() {
        return Err(RecoveryError::UnsafePath(
            dir.display().to_string(),
            "path exists and is not a directory".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn verify_existing_regular_file(path: &Path) -> Result<Metadata, RecoveryError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(RecoveryError::UnsafePath(
            path.display().to_string(),
            "recovery file cannot be a symbolic link".to_owned(),
        ));
    }
    if !meta.is_file() {
        return Err(RecoveryError::UnsafePath(
            path.display().to_string(),
            "recovery path is not a regular file".to_owned(),
        ));
    }
    Ok(meta)
}

fn validate_lock_path_meta(path: &Path, meta: &Metadata) -> Result<(), RecoveryError> {
    if meta.file_type().is_symlink() {
        return Err(RecoveryError::UnsafePath(
            path.display().to_string(),
            "lock path cannot be a symbolic link".to_owned(),
        ));
    }
    if !meta.is_file() {
        return Err(RecoveryError::UnsafePath(
            path.display().to_string(),
            "lock path exists and is not a regular file".to_owned(),
        ));
    }
    Ok(())
}

fn reject_symlink_or_non_file_if_present(path: &Path) -> Result<(), RecoveryError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => validate_lock_path_meta(path, &meta),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(RecoveryError::Io(err)),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        DocumentId, DocumentLock, ensure_safe_dir, validate_existing_safe_dir,
        verify_existing_regular_file,
    };
    use crate::error::RecoveryError;
    use crate::limits::MAX_DOCUMENT_ID_LEN;

    static LOCK_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct LockTempDir(PathBuf);

    impl LockTempDir {
        fn new(tag: &str) -> Self {
            let seq = LOCK_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "rust-docx-lock-unit-{tag}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
    }

    impl Drop for LockTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn document_id_validation_and_lock_contention_edge_cases() {
        for bad in [
            "",
            "../escape",
            "has space",
            &"x".repeat(MAX_DOCUMENT_ID_LEN + 1),
        ] {
            assert!(matches!(
                DocumentId::new(bad),
                Err(RecoveryError::InvalidDocumentId(_))
            ));
        }
        let id = DocumentId::try_from("Doc_1-ok".to_owned()).expect("valid id");
        assert_eq!(id.as_str(), "Doc_1-ok");
        assert_eq!(id.as_ref(), "Doc_1-ok");
        assert_eq!(id.to_string(), "Doc_1-ok");

        let dir = LockTempDir::new("contention");
        assert!(matches!(
            ensure_safe_dir(Path::new("")),
            Err(RecoveryError::UnsafePath(_, _))
        ));
        let blocker_file = dir.0.join("not_a_dir");
        fs::write(&blocker_file, b"x").expect("file");
        assert!(matches!(
            ensure_safe_dir(&blocker_file),
            Err(RecoveryError::UnsafePath(_, _))
        ));
        assert!(matches!(
            verify_existing_regular_file(&dir.0),
            Err(RecoveryError::UnsafePath(_, _))
        ));
        assert!(!validate_existing_safe_dir(&dir.0.join("missing")).expect("missing ok"));

        let lock1 = DocumentLock::try_acquire(&dir.0, &id).expect("first lock");
        assert_eq!(lock1.doc_id(), &id);
        assert!(matches!(
            DocumentLock::try_acquire(&dir.0, &id),
            Err(RecoveryError::DocumentLocked(_))
        ));
        let path = lock1.lock_path().to_path_buf();
        lock1.unlock_and_remove();
        assert!(!path.exists());
    }
}
