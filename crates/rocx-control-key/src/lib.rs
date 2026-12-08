#![forbid(unsafe_code)]

//! Layer 0 loopback control-key file lifecycle and host guard for `Rocx`.
//!
//! Generates per-window 256-bit random hex keys stored in a profile directory with
//! restrictive permissions (`0600` on Unix/macOS) and validates that control targets
//! are strictly IPv4 loopback (`127.0.0.1` or `localhost`).

use std::collections::BTreeSet;
use std::fs::{self, DirEntry, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

const KEY_BYTES_LEN: usize = 32;
const KEY_HEX_LEN: usize = 64;
const MAX_KEY_FILE_BYTES: u64 = 128;
const KEY_FILE_PREFIX: &str = "control-key.";

/// Errors returned by loopback control-key creation, lookup, and target validation.
#[derive(Debug, Error)]
pub enum ControlKeyError {
    /// Instance identifier was empty, contained traversal sequences, or used disallowed characters.
    #[error("invalid control instance name: {0}")]
    InvalidInstanceName(String),
    /// Control target host was outside the strict `127.0.0.1` / `localhost` allowlist.
    #[error("disallowed control target host: {0}")]
    DisallowedHost(String),
    /// Filesystem I/O failure while creating, reading, or securing a control-key file.
    #[error("control key I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Operating-system CSPRNG failed to supply 256 bits of entropy.
    #[error("control key entropy failure: {0}")]
    Entropy(String),
}

/// Owns a per-window 256-bit loopback control-key file and removes it on [`Drop`].
#[derive(Debug)]
pub struct ControlKeyGuard {
    key_hex: String,
    path: PathBuf,
}

impl ControlKeyGuard {
    /// Creates `profile_dir` if needed, generates a 256-bit random hex key, and writes it
    /// to `control-key.<instance_id>` (`0600` on Unix/macOS).
    pub fn create(profile_dir: &Path, instance_id: &str) -> Result<Self, ControlKeyError> {
        validate_instance_id(instance_id)?;
        validate_profile_dir_not_symlink(profile_dir, true)?;

        let mut random_bytes = [0u8; KEY_BYTES_LEN];
        getrandom::fill(&mut random_bytes)
            .map_err(|err| ControlKeyError::Entropy(err.to_string()))?;
        let key_hex = hex::encode(random_bytes);

        fs::create_dir_all(profile_dir)?;
        validate_profile_dir_not_symlink(profile_dir, false)?;
        let path = key_file_path(profile_dir, instance_id);
        write_key_file(&path, key_hex.as_bytes())?;

        Ok(Self { key_hex, path })
    }

    /// Returns the 64-character lowercase hexadecimal control key.
    pub fn key_hex(&self) -> &str {
        &self.key_hex
    }

    /// Returns the filesystem path of the managed control-key file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ControlKeyGuard {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_file(&self.path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            // Cleanup on drop is best-effort; never panic during stack unwind.
        }
    }
}

/// Reads and validates the loopback control key for `instance_id` from `profile_dir`.
///
/// Rejects symlinks, directories, oversized files (`> 128` bytes), and files that do not
/// contain 64 lowercase hexadecimal digits.
pub fn read_control_key(profile_dir: &Path, instance_id: &str) -> Result<String, ControlKeyError> {
    validate_instance_id(instance_id)?;
    validate_profile_dir_not_symlink(profile_dir, false)?;
    let path = key_file_path(profile_dir, instance_id);
    read_valid_control_key_file(&path)
}

/// Discovers valid non-symlink `control-key.<instance_id>` entries inside `profile_dir`.
///
/// Returns deterministically sorted `instance_id` values, skipping symlinks, directories,
/// invalid instance names, oversized files (`> 128` bytes), and malformed key contents.
/// A non-existent `profile_dir` yields an empty `Vec`.
pub fn list_control_instances(profile_dir: &Path) -> Result<Vec<String>, ControlKeyError> {
    if !validate_profile_dir_not_symlink(profile_dir, true)? {
        return Ok(Vec::new());
    }

    let mut instances = BTreeSet::new();
    for entry_res in fs::read_dir(profile_dir)? {
        let entry = entry_res?;
        if let Some(instance_id) = valid_instance_from_entry(&entry) {
            instances.insert(instance_id);
        }
    }

    Ok(instances.into_iter().collect())
}

fn check_dir_metadata(meta: &fs::Metadata) -> Result<(), ControlKeyError> {
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "profile directory must be a non-symlink directory",
        )));
    }
    Ok(())
}

fn validate_profile_dir_not_symlink(
    profile_dir: &Path,
    allow_missing: bool,
) -> Result<bool, ControlKeyError> {
    match fs::symlink_metadata(profile_dir) {
        Ok(meta) => {
            check_dir_metadata(&meta)?;
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if !allow_missing {
                return Err(ControlKeyError::Io(err));
            }
            validate_nearest_existing_ancestor(profile_dir)?;
            Ok(false)
        }
        Err(err) => Err(ControlKeyError::Io(err)),
    }
}

fn validate_nearest_existing_ancestor(path: &Path) -> Result<(), ControlKeyError> {
    let mut ancestor = path.parent();
    while let Some(dir) = ancestor {
        if dir.as_os_str().is_empty() {
            break;
        }
        match fs::symlink_metadata(dir) {
            Ok(meta) => return check_dir_metadata(&meta),
            Err(err) if err.kind() == ErrorKind::NotFound => ancestor = dir.parent(),
            Err(err) => return Err(ControlKeyError::Io(err)),
        }
    }
    Ok(())
}

fn valid_instance_from_entry(entry: &DirEntry) -> Option<String> {
    let file_name = entry.file_name();
    let name = file_name.to_str()?;
    let instance_id = name.strip_prefix(KEY_FILE_PREFIX)?;
    validate_instance_id(instance_id).ok()?;
    read_valid_control_key_file(&entry.path()).ok()?;
    Some(instance_id.to_owned())
}

fn read_valid_control_key_file(path: &Path) -> Result<String, ControlKeyError> {
    let link_meta = fs::symlink_metadata(path)?;
    if link_meta.file_type().is_symlink() {
        return Err(ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "control key file cannot be a symlink",
        )));
    }
    if !link_meta.file_type().is_file() {
        return Err(ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "control key path must be a regular file",
        )));
    }
    if link_meta.len() > MAX_KEY_FILE_BYTES {
        return Err(ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "control key file exceeds 128 bytes",
        )));
    }

    let file = File::open(path)?;
    let open_meta = file.metadata()?;
    if !open_meta.is_file() {
        return Err(ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "control key path must be a regular file",
        )));
    }

    let mut bytes = Vec::with_capacity(usize::try_from(open_meta.len()).unwrap_or(0).min(128));
    file.take(MAX_KEY_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_KEY_FILE_BYTES {
        return Err(ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "control key file exceeds 128 bytes",
        )));
    }

    let text = std::str::from_utf8(&bytes).map_err(|_| {
        ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidData,
            "control key file must be valid UTF-8",
        ))
    })?;
    validate_hex_key(text)
}

fn validate_hex_key(raw: &str) -> Result<String, ControlKeyError> {
    let trimmed = raw.trim();
    let is_valid = trimmed.len() == KEY_HEX_LEN
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !is_valid {
        return Err(ControlKeyError::Io(std::io::Error::new(
            ErrorKind::InvalidData,
            "control key must contain 64 lowercase ASCII hex digits",
        )));
    }
    Ok(trimmed.to_owned())
}

/// Validates that `host` is strictly `"127.0.0.1"` or `"localhost"`.
pub fn validate_control_target(host: &str) -> Result<(), ControlKeyError> {
    match host {
        "127.0.0.1" | "localhost" => Ok(()),
        _ => Err(ControlKeyError::DisallowedHost(host.to_owned())),
    }
}

fn validate_instance_id(instance_id: &str) -> Result<(), ControlKeyError> {
    let valid_chars = instance_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));

    if instance_id.is_empty() || instance_id == "." || instance_id.contains("..") || !valid_chars {
        return Err(ControlKeyError::InvalidInstanceName(instance_id.to_owned()));
    }

    Ok(())
}

fn key_file_path(profile_dir: &Path, instance_id: &str) -> PathBuf {
    profile_dir.join(format!("{KEY_FILE_PREFIX}{instance_id}"))
}

fn write_key_file(path: &Path, contents: &[u8]) -> Result<(), std::io::Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "refusing to overwrite non-regular or symlinked control key path",
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "control key path must be a regular file",
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }

    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ControlKeyError, ControlKeyGuard, read_control_key, validate_control_target};

    #[test]
    fn creates_64_hex_key_reads_back_and_cleans_up_on_drop() {
        let dir = std::env::temp_dir().join(format!("rust-docx-key-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let key_path;
        {
            let guard = ControlKeyGuard::create(&dir, "local-7981").expect("create key");
            assert_eq!(guard.key_hex().len(), 64);
            assert!(guard.key_hex().bytes().all(|b| b.is_ascii_hexdigit()));
            key_path = guard.path().to_path_buf();
            let read_back = read_control_key(&dir, "local-7981").expect("read back");
            assert_eq!(read_back, guard.key_hex());
        }
        assert!(!key_path.exists(), "key file must be removed on drop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_traversal_instance_and_non_v4_loopback_hosts() {
        let dir = std::env::temp_dir();
        assert!(matches!(
            ControlKeyGuard::create(&dir, "../escape"),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(matches!(
            ControlKeyGuard::create(&dir, "a/b"),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(matches!(
            ControlKeyGuard::create(&dir, "a\\b"),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(matches!(
            ControlKeyGuard::create(&dir, ".."),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(matches!(
            ControlKeyGuard::create(&dir, ""),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(validate_control_target("127.0.0.1").is_ok());
        assert!(validate_control_target("localhost").is_ok());
        assert!(matches!(
            validate_control_target("::1"),
            Err(ControlKeyError::DisallowedHost(_))
        ));
        assert!(matches!(
            validate_control_target("127.0.0.2"),
            Err(ControlKeyError::DisallowedHost(_))
        ));
        assert!(matches!(
            validate_control_target("192.168.1.5"),
            Err(ControlKeyError::DisallowedHost(_))
        ));
    }

    #[test]
    fn read_control_key_also_validates_instance_id_and_drop_ignores_missing_file() {
        let dir =
            std::env::temp_dir().join(format!("rust-docx-key-edge-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        assert!(matches!(
            read_control_key(&dir, "../escape"),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(matches!(
            read_control_key(&dir, "."),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(matches!(
            ControlKeyGuard::create(&dir, "bad host"),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        assert!(matches!(
            validate_control_target("0.0.0.0"),
            Err(ControlKeyError::DisallowedHost(_))
        ));
        assert!(matches!(
            validate_control_target(""),
            Err(ControlKeyError::DisallowedHost(_))
        ));

        let guard = ControlKeyGuard::create(&dir, "win_1.main").expect("create key");
        assert!(guard.key_hex().bytes().all(|b| !b.is_ascii_uppercase()));
        std::fs::remove_file(guard.path()).expect("pre-remove key file");
        drop(guard);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn creates_key_file_with_0600_permissions_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir =
            std::env::temp_dir().join(format!("rust-docx-key-perm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let guard = ControlKeyGuard::create(&dir, "unix-perm").expect("create key");
        let mode = std::fs::metadata(guard.path())
            .expect("stat key file")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        drop(guard);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_control_instances_sorts_valid_keys_and_rejects_symlinks_and_corrupt_files() {
        use super::list_control_instances;

        let dir = std::env::temp_dir().join(format!(
            "rust-docx-key-discovery-test-{}",
            std::process::id()
        ));
        let outside_dir =
            std::env::temp_dir().join(format!("rust-docx-key-outside-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside_dir);
        std::fs::create_dir_all(&outside_dir).expect("create outside dir");

        // Missing profile directory yields empty instance list cleanly.
        assert_eq!(
            list_control_instances(&dir).expect("missing dir yields empty"),
            Vec::<String>::new()
        );

        let guard_z = ControlKeyGuard::create(&dir, "zeta-2").expect("create zeta");
        let guard_a = ControlKeyGuard::create(&dir, "alpha-1").expect("create alpha");

        // Corrupt, malformed, oversized, non-hex, uppercase, directory, and unrelated entries.
        std::fs::write(dir.join("other.txt"), guard_a.key_hex()).expect("write unrelated");
        std::fs::write(dir.join("control-key."), guard_a.key_hex()).expect("write empty id");
        std::fs::write(dir.join("control-key.."), guard_a.key_hex()).expect("write dot id");
        std::fs::write(dir.join("control-key.bad name"), guard_a.key_hex())
            .expect("write bad-name id");
        std::fs::write(dir.join("control-key.empty"), b"").expect("write empty key");
        std::fs::write(dir.join("control-key.nonhex"), b"not-hex-key-at-all")
            .expect("write non-hex");
        std::fs::write(dir.join("control-key.upperhex"), "A".repeat(64)).expect("write upper hex");
        std::fs::write(dir.join("control-key.shorthex"), "a".repeat(63)).expect("write short hex");
        std::fs::write(
            dir.join("control-key.oversized"),
            format!("{}{}", "a".repeat(64), " ".repeat(100)),
        )
        .expect("write oversized");
        std::fs::create_dir_all(dir.join("control-key.dir_entry")).expect("create dir entry");

        // Directory junction/symlink must be rejected by both list_control_instances and read_control_key.
        let junc_link = dir.join("control-key.junc_entry");
        #[cfg(windows)]
        let junc_created = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_link.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|out| out.status.success());
        #[cfg(unix)]
        let junc_created = std::os::unix::fs::symlink(&outside_dir, &junc_link).is_ok();
        assert!(
            junc_created,
            "directory junction/symlink setup must succeed"
        );

        // File symlink pointing to a valid outside 64-hex key must also be rejected when supported.
        let outside_key = outside_dir.join("secret.key");
        let outside_hex = "0123456789abcdef".repeat(4);
        std::fs::write(&outside_key, &outside_hex).expect("write outside key");
        let file_sym_link = dir.join("control-key.sym_entry");
        #[cfg(unix)]
        let sym_created = {
            std::os::unix::fs::symlink(&outside_key, &file_sym_link).expect("create file symlink");
            true
        };
        #[cfg(windows)]
        let sym_created = match std::os::windows::fs::symlink_file(&outside_key, &file_sym_link) {
            Ok(()) => true,
            Err(err) if err.raw_os_error() == Some(1314) => false,
            Err(err) => panic!("unexpected windows symlink_file error: {err}"),
        };

        let listed = list_control_instances(&dir).expect("list valid instances");
        assert_eq!(listed, vec!["alpha-1".to_owned(), "zeta-2".to_owned()]);

        for bad_id in [
            "dir_entry",
            "junc_entry",
            "empty",
            "nonhex",
            "upperhex",
            "shorthex",
            "oversized",
        ] {
            assert!(
                read_control_key(&dir, bad_id).is_err(),
                "read_control_key must reject `{bad_id}`"
            );
        }
        assert!(matches!(
            read_control_key(&dir, "bad name"),
            Err(ControlKeyError::InvalidInstanceName(_))
        ));
        if sym_created {
            assert!(
                read_control_key(&dir, "sym_entry").is_err(),
                "read_control_key must reject symlinked key file"
            );
        }

        // Passing a regular file as profile_dir must fail cleanly.
        let file_as_dir = outside_dir.join("not_a_dir");
        std::fs::write(&file_as_dir, b"x").expect("write non-dir file");
        assert!(list_control_instances(&file_as_dir).is_err());

        drop(guard_a);
        drop(guard_z);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn read_and_create_reject_symlinked_profile_dir_and_non_regular_key_target() {
        use super::list_control_instances;

        let base = std::env::temp_dir().join(format!(
            "rust-docx-key-profile-symlink-test-{}",
            std::process::id()
        ));
        let outside_dir = base.join("outside");
        let real_dir = base.join("real");
        let junc_profile = base.join("junc_profile");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&outside_dir).expect("create outside dir");
        std::fs::create_dir_all(&real_dir).expect("create real dir");

        let probe_hex = "0123456789abcdef".repeat(4);
        std::fs::write(outside_dir.join("control-key.probe"), &probe_hex).expect("write probe key");

        #[cfg(windows)]
        let link_created = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_profile.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|out| out.status.success());
        #[cfg(unix)]
        let link_created = std::os::unix::fs::symlink(&outside_dir, &junc_profile).is_ok();
        assert!(link_created, "profile symlink/junction setup must succeed");

        assert!(
            list_control_instances(&junc_profile).is_err(),
            "list_control_instances must reject symlinked/junctioned profile_dir"
        );
        assert!(
            read_control_key(&junc_profile, "probe").is_err(),
            "read_control_key must reject symlinked/junctioned profile_dir"
        );
        assert!(
            ControlKeyGuard::create(&junc_profile, "new-inst").is_err(),
            "ControlKeyGuard::create must reject symlinked/junctioned profile_dir"
        );
        assert!(
            ControlKeyGuard::create(&junc_profile.join("nested"), "new-inst").is_err(),
            "ControlKeyGuard::create must reject missing profile_dir under symlinked/junctioned ancestor"
        );

        // Pre-existing directory at the target key file path must be rejected by write_key_file.
        let dir_target = real_dir.join("control-key.dir-target");
        std::fs::create_dir_all(&dir_target).expect("create dir at key target");
        assert!(
            ControlKeyGuard::create(&real_dir, "dir-target").is_err(),
            "ControlKeyGuard::create must refuse overwriting a non-regular target"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
