//! Owner-only filesystem storage for the optional Zotero Web API v3 key.
//!
//! Stores the raw trimmed key in `<profile_dir>/zotero.key` (`0600` on Unix/macOS) and never
//! writes secrets into `settings.json`, `.workspace` files, `.docx` packages, or logs.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use rocx_contracts::SecretCredential;

const ZOTERO_KEY_FILENAME: &str = "zotero.key";
const MAX_ZOTERO_API_KEY_BYTES: usize = 512;

/// Returns the path of the dedicated Zotero Web API key file under `profile_dir`.
#[must_use]
pub fn zotero_api_key_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join(ZOTERO_KEY_FILENAME)
}

/// Loads the optional Zotero Web API key from `<profile_dir>/zotero.key`.
///
/// Rejects symlinks, non-regular files, oversized files, and invalid UTF-8 by returning `None`.
#[must_use]
pub fn load_zotero_api_key(profile_dir: &Path) -> Option<SecretCredential> {
    let path = zotero_api_key_path(profile_dir);
    let link_meta = fs::symlink_metadata(&path).ok()?;

    if link_meta.file_type().is_symlink() || !link_meta.file_type().is_file() {
        return None;
    }

    if link_meta.len() > MAX_ZOTERO_API_KEY_BYTES as u64 {
        return None;
    }

    let file = File::open(&path).ok()?;

    if !file.metadata().ok()?.is_file() {
        return None;
    }

    let mut bytes = Vec::with_capacity(
        usize::try_from(link_meta.len())
            .unwrap_or(0)
            .min(MAX_ZOTERO_API_KEY_BYTES),
    );
    file.take((MAX_ZOTERO_API_KEY_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;

    if bytes.len() > MAX_ZOTERO_API_KEY_BYTES {
        return None;
    }

    let text = std::str::from_utf8(&bytes).ok()?.trim();

    if text.is_empty() {
        return None;
    }

    Some(SecretCredential::new(text))
}

/// Returns `true` when a readable, non-empty Zotero Web API key exists in `profile_dir`.
#[must_use]
pub fn has_zotero_api_key(profile_dir: &Path) -> bool {
    load_zotero_api_key(profile_dir).is_some()
}

/// Atomically writes `raw_key` to `<profile_dir>/zotero.key` with owner-only permissions on Unix.
///
/// An empty/whitespace-only key deletes the stored key file.
pub fn save_zotero_api_key(profile_dir: &Path, raw_key: &str) -> io::Result<()> {
    let trimmed = raw_key.trim();

    if trimmed.is_empty() {
        return clear_zotero_api_key(profile_dir);
    }

    if trimmed.len() > MAX_ZOTERO_API_KEY_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Zotero API key exceeds maximum allowed length",
        ));
    }

    if trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Zotero API key contains invalid control characters",
        ));
    }

    ensure_non_symlink_dir(profile_dir)?;
    let target = zotero_api_key_path(profile_dir);
    reject_existing_symlink(&target)?;

    let tmp_path = profile_dir.join(format!("{ZOTERO_KEY_FILENAME}.tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp_path);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(&tmp_path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }

    if let Err(err) = file
        .write_all(trimmed.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);

    if let Err(err) = replace_file_atomic(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

/// Removes `<profile_dir>/zotero.key` if present.
pub fn clear_zotero_api_key(profile_dir: &Path) -> io::Result<()> {
    let target = zotero_api_key_path(profile_dir);

    match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "refusing to delete non-regular Zotero key path",
                ));
            }
            fs::remove_file(&target)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn ensure_non_symlink_dir(profile_dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(profile_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "profile directory must be a non-symlink directory",
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => fs::create_dir_all(profile_dir),
        Err(err) => Err(err),
    }
}

fn reject_existing_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            Err(io::Error::new(
                ErrorKind::InvalidInput,
                "refusing to overwrite non-regular or symlinked Zotero key path",
            ))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn replace_file_atomic(tmp_path: &Path, target: &Path) -> io::Result<()> {
    match fs::rename(tmp_path, target) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) => {
            let _ = fs::remove_file(target);
            fs::rename(tmp_path, target)
        }
        #[cfg(not(windows))]
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests;
