#![forbid(unsafe_code)]

//! Atomic installation receipt (`install-manifest.json`) tracking installed files and owned OS associations.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::InstallError;

/// Manifest file name stored inside the installation root directory.
pub const INSTALL_MANIFEST_FILENAME: &str = "install-manifest.json";
/// Current manifest schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Hard cap when reading `install-manifest.json` from disk (`1 MiB`).
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;

static MANIFEST_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Installation privilege/visibility scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallScope {
    /// Per-user installation requiring no elevation.
    #[default]
    User,
    /// System-wide installation for all users.
    System,
}

impl InstallScope {
    /// Returns `"user"` or `"system"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
        }
    }

    /// Parses `"user"` or `"system"` case-insensitively.
    pub fn parse_str(raw: &str) -> Result<Self, InstallError> {
        if raw.trim().eq_ignore_ascii_case("user") {
            Ok(Self::User)
        } else if raw.trim().eq_ignore_ascii_case("system") {
            Ok(Self::System)
        } else {
            Err(InstallError::InvalidInput(format!(
                "invalid scope `{raw}`; expected `user` or `system`"
            )))
        }
    }
}

/// Checksummed installed file entry relative to the installation root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledFileRecord {
    /// Forward-slash relative path inside the install root.
    pub relative_path: String,
    /// Uncompressed file length in bytes.
    pub size_bytes: u64,
    /// Lowercase SHA-256 digest.
    pub sha256_hex: String,
    /// Whether POSIX executable permissions (`0o755`) should be set.
    pub executable: bool,
}

/// Persisted installation receipt stored at `<install_dir>/install-manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallManifest {
    /// Schema version (`1`).
    pub schema_version: u32,
    /// Edition identifier (`"community"`, `"pro"`).
    pub edition_id: String,
    /// Installed application version string.
    pub version: String,
    /// Target scope (`User` or `System`).
    pub scope: InstallScope,
    /// Resolved installation directory path.
    pub install_dir: PathBuf,
    /// Files written by the installer.
    pub installed_files: Vec<InstalledFileRecord>,
    /// Stable IDs of document formats registered by the installer (`"docx"`, `"dotx"`, ...).
    pub registered_formats: Vec<String>,
    /// Prior OS default handler recorded per MIME type or UTI before Rocx claimed it.
    pub previous_handlers: BTreeMap<String, Option<String>>,
    /// Whether the installer added Rocx's CLI directory to the user/system PATH.
    pub path_added: bool,
    /// Shortcut or symlink paths created outside `install_dir`.
    pub shortcuts: Vec<PathBuf>,
}

impl Default for InstallManifest {
    fn default() -> Self {
        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            edition_id: "community".to_owned(),
            version: String::new(),
            scope: InstallScope::User,
            install_dir: PathBuf::new(),
            installed_files: Vec::new(),
            registered_formats: Vec::new(),
            previous_handlers: BTreeMap::new(),
            path_added: false,
            shortcuts: Vec::new(),
        }
    }
}

impl InstallManifest {
    /// Rejects symlinks and reads a bounded `install-manifest.json` if present.
    pub fn load_optional(path: &Path) -> Result<Option<Self>, InstallError> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(InstallError::UnsafePath(format!(
                        "manifest `{}` must not be a symlink",
                        path.display()
                    )));
                }
                if meta.len() > MAX_MANIFEST_BYTES as u64 {
                    return Err(InstallError::InvalidInput(format!(
                        "manifest `{}` exceeds {MAX_MANIFEST_BYTES} bytes",
                        path.display()
                    )));
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(InstallError::Io(err)),
        }

        let file = File::open(path)?;
        let mut limited = file.take((MAX_MANIFEST_BYTES + 1) as u64);
        let mut buf = Vec::new();
        limited.read_to_end(&mut buf)?;
        if buf.len() > MAX_MANIFEST_BYTES {
            return Err(InstallError::InvalidInput(format!(
                "manifest `{}` exceeds {MAX_MANIFEST_BYTES} bytes",
                path.display()
            )));
        }
        let parsed: Self = serde_json::from_slice(&buf)?;
        Ok(Some(parsed))
    }

    /// Atomically writes `install-manifest.json` into `path` (creating parent dirs as needed).
    pub fn save_atomic(&self, path: &Path) -> Result<(), InstallError> {
        let Some(parent) = path.parent() else {
            return Err(InstallError::InvalidInput(
                "manifest path has no parent directory".to_owned(),
            ));
        };
        std::fs::create_dir_all(parent)?;
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.file_type().is_symlink()
        {
            return Err(InstallError::UnsafePath(format!(
                "manifest `{}` must not be a symlink",
                path.display()
            )));
        }

        let json = serde_json::to_vec_pretty(self)?;
        let seq = MANIFEST_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(
            ".{INSTALL_MANIFEST_FILENAME}.tmp.{}.{seq}",
            std::process::id()
        ));
        {
            let mut tmp = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            tmp.write_all(&json)?;
            tmp.sync_all()?;
        }
        if let Err(err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(InstallError::Io(err));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        INSTALL_MANIFEST_FILENAME, InstallManifest, InstallScope, InstalledFileRecord,
        MANIFEST_SCHEMA_VERSION,
    };

    #[test]
    fn scope_parse_and_manifest_round_trip() {
        assert_eq!(InstallScope::parse_str("USER").unwrap(), InstallScope::User);
        assert_eq!(
            InstallScope::parse_str("system").unwrap(),
            InstallScope::System
        );
        assert!(InstallScope::parse_str("global").is_err());

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-install-manifest-{nanos}"));
        let manifest_path = root.join(INSTALL_MANIFEST_FILENAME);
        assert_eq!(
            InstallManifest::load_optional(&manifest_path).unwrap(),
            None
        );

        let mut prev = BTreeMap::new();
        prev.insert(
            "application/pdf".to_owned(),
            Some("org.gnome.Evince.desktop".to_owned()),
        );
        let manifest = InstallManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            edition_id: "community".to_owned(),
            version: "0.1.0".to_owned(),
            scope: InstallScope::User,
            install_dir: root.clone(),
            installed_files: vec![InstalledFileRecord {
                relative_path: "rocx.exe".to_owned(),
                size_bytes: 42,
                sha256_hex: "00".repeat(32),
                executable: true,
            }],
            registered_formats: vec!["docx".to_owned(), "dotx".to_owned()],
            previous_handlers: prev,
            path_added: true,
            shortcuts: vec![root.join("Rocx.lnk")],
        };

        manifest.save_atomic(&manifest_path).unwrap();
        let loaded = InstallManifest::load_optional(&manifest_path)
            .unwrap()
            .expect("manifest saved");
        assert_eq!(loaded, manifest);

        let _ = std::fs::remove_dir_all(&root);
    }
}
