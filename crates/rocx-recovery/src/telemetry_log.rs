#![forbid(unsafe_code)]

//! Bounded, symlink-safe, PII-scrubbed JSONL writer for fidelity diagnostic telemetry.
//!
//! All records are written strictly inside `<profile>/logs/fidelity-telemetry.jsonl`
//! (or `<ROCX_LOG_DIR>/fidelity-telemetry.jsonl` when `ROCX_LOG_DIR` is set).

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use rocx_contracts::TelemetryLogRecord;

use crate::crash_report::PiiScrubber;
use crate::error::RecoveryError;
use crate::lock::{ensure_safe_dir, verify_existing_regular_file};

/// Canonical filename created inside the application or override log folder.
pub const TELEMETRY_LOG_FILE_NAME: &str = "fidelity-telemetry.jsonl";

/// Maximum serialized UTF-8 byte length permitted for a single JSONL telemetry record.
pub const MAX_TELEMETRY_LINE_BYTES: usize = 16 * 1024;

/// Default maximum byte size of `fidelity-telemetry.jsonl` before rotation (`2 MiB`).
pub const DEFAULT_MAX_TELEMETRY_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Default total telemetry log files retained (active file plus rotated archives).
pub const DEFAULT_MAX_TELEMETRY_ROTATED_FILES: usize = 5;

/// Rotation and bounding configuration for [`append_telemetry_record_with_config`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetryLogConfig {
    /// Byte size threshold triggering log rotation before appending the next record.
    pub max_file_bytes: u64,
    /// Maximum number of log files retained including the active `.jsonl` file.
    pub max_rotated_files: usize,
}

impl Default for TelemetryLogConfig {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_TELEMETRY_FILE_BYTES,
            max_rotated_files: DEFAULT_MAX_TELEMETRY_ROTATED_FILES,
        }
    }
}

/// Resolves the target log directory from `ROCX_LOG_DIR` or `<profile_dir>/logs`.
#[must_use]
pub fn resolve_telemetry_log_dir(profile_dir: Option<&Path>) -> Option<PathBuf> {
    let env_val = std::env::var_os("ROCX_LOG_DIR");
    resolve_telemetry_log_dir_with_env(profile_dir, env_val.as_deref())
}

/// Pure helper resolving the telemetry log directory from an optional `ROCX_LOG_DIR` value.
#[must_use]
pub fn resolve_telemetry_log_dir_with_env(
    profile_dir: Option<&Path>,
    env_override: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(raw) = env_override
        && !raw.to_string_lossy().trim().is_empty()
    {
        return Some(PathBuf::from(raw));
    }
    profile_dir.map(|dir| dir.join("logs"))
}

/// Serializes `record` as a single scrubbed JSONL line validated against [`MAX_TELEMETRY_LINE_BYTES`].
pub fn serialize_scrubbed_telemetry_line(
    record: &TelemetryLogRecord,
    scrubber: &PiiScrubber,
) -> Result<String, RecoveryError> {
    let raw = serde_json::to_string(record)?;
    let scrubbed = scrubber.scrub_pii(&raw);
    if scrubbed.contains('\n') || scrubbed.contains('\r') {
        return Err(RecoveryError::InvalidConfig(
            "telemetry record must serialize to a single line".to_owned(),
        ));
    }
    if scrubbed.len() + 1 > MAX_TELEMETRY_LINE_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "telemetry record exceeds {MAX_TELEMETRY_LINE_BYTES} bytes"
        )));
    }
    let _: TelemetryLogRecord = serde_json::from_str(&scrubbed)?;
    let mut line = scrubbed;
    line.push('\n');
    Ok(line)
}

/// Appends `record` to `<log_dir>/fidelity-telemetry.jsonl` using default rotation limits.
pub fn append_telemetry_record(
    log_dir: &Path,
    record: &TelemetryLogRecord,
) -> Result<PathBuf, RecoveryError> {
    append_telemetry_record_with_config(
        log_dir,
        record,
        &TelemetryLogConfig::default(),
        PiiScrubber::cached(),
    )
}

/// Appends `record` inside `log_dir`, enforcing symlink safety, PII scrubbing, and rotation.
pub fn append_telemetry_record_with_config(
    log_dir: &Path,
    record: &TelemetryLogRecord,
    config: &TelemetryLogConfig,
    scrubber: &PiiScrubber,
) -> Result<PathBuf, RecoveryError> {
    if config.max_file_bytes == 0 || config.max_rotated_files == 0 {
        return Err(RecoveryError::InvalidConfig(
            "telemetry log limits must be >= 1".to_owned(),
        ));
    }
    ensure_safe_dir(log_dir)?;

    let line = serialize_scrubbed_telemetry_line(record, scrubber)?;
    let active_path = log_dir.join(TELEMETRY_LOG_FILE_NAME);
    rotate_telemetry_if_needed(log_dir, &active_path, config)?;

    let mut open = OpenOptions::new();
    open.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut file = open.open(&active_path)?;
    file.write_all(line.as_bytes())?;
    file.flush()?;
    Ok(active_path)
}

fn rotated_log_path(log_dir: &Path, index: usize) -> PathBuf {
    log_dir.join(format!("{TELEMETRY_LOG_FILE_NAME}.{index}"))
}

fn rotate_telemetry_if_needed(
    log_dir: &Path,
    active_path: &Path,
    config: &TelemetryLogConfig,
) -> Result<(), RecoveryError> {
    let meta = match verify_existing_regular_file(active_path) {
        Ok(m) => m,
        Err(RecoveryError::Io(err)) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if meta.len() < config.max_file_bytes {
        return Ok(());
    }

    if config.max_rotated_files <= 1 {
        fs::remove_file(active_path)?;
        return Ok(());
    }

    let max_archive_idx = config.max_rotated_files - 1;
    let oldest = rotated_log_path(log_dir, max_archive_idx);
    remove_regular_if_exists(&oldest)?;

    for idx in (1..max_archive_idx).rev() {
        let src = rotated_log_path(log_dir, idx);
        let dst = rotated_log_path(log_dir, idx + 1);
        rename_regular_if_exists(&src, &dst)?;
    }

    let first_archive = rotated_log_path(log_dir, 1);
    rename_regular_if_exists(active_path, &first_archive)?;
    Ok(())
}

fn remove_regular_if_exists(path: &Path) -> Result<(), RecoveryError> {
    match verify_existing_regular_file(path) {
        Ok(_) => fs::remove_file(path).map_err(RecoveryError::Io),
        Err(RecoveryError::Io(err)) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn rename_regular_if_exists(src: &Path, dst: &Path) -> Result<(), RecoveryError> {
    match verify_existing_regular_file(src) {
        Ok(_) => {
            remove_regular_if_exists(dst)?;
            fs::rename(src, dst).map_err(RecoveryError::Io)
        }
        Err(RecoveryError::Io(err)) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{FidelityDiagnosticKind, FidelityDiagnostics, TelemetryOperation};

    use super::*;

    static SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rocx-telemetry-test-{prefix}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn resolves_log_dir_from_env_override_or_profile_logs() {
        let profile = Path::new("C:\\Users\\demo\\AppData\\Roaming\\Rocx");
        assert_eq!(
            resolve_telemetry_log_dir_with_env(Some(profile), None),
            Some(profile.join("logs"))
        );
        assert_eq!(
            resolve_telemetry_log_dir_with_env(Some(profile), Some(OsStr::new("  "))),
            Some(profile.join("logs"))
        );
        assert_eq!(
            resolve_telemetry_log_dir_with_env(Some(profile), Some(OsStr::new("/tmp/custom-logs"))),
            Some(PathBuf::from("/tmp/custom-logs"))
        );
        assert_eq!(resolve_telemetry_log_dir_with_env(None, None), None);
    }

    #[test]
    fn writes_rotates_and_scrubs_pii_from_jsonl_records() {
        let dir = TempDirGuard::new("rotate");
        let log_dir = dir.0.join("logs");
        let scrubber = PiiScrubber::from_values(
            &[r"C:\Users\alice", "/home/alice"],
            &["alice"],
            &["workstation-alice"],
        );

        let mut diag = FidelityDiagnostics::new();
        diag.record(FidelityDiagnosticKind::FontOutlineFallbackVariable, "variable_font");

        let mut record = TelemetryLogRecord::new(
            TelemetryOperation::PdfExport,
            "docx",
            "pdf",
            3,
            &diag,
        );
        // Simulate accidental PII injection to verify defense-in-depth scrubbing.
        record.app_version = r"C:\Users\alice\secret.docx alice workstation-alice".to_owned();
        record.source_format = "alice@example.com".to_owned();
        record.target_format = "https://internal.corp/secret".to_owned();

        let cfg = TelemetryLogConfig {
            max_file_bytes: 220,
            max_rotated_files: 3,
        };
        for _ in 0..8 {
            let written =
                append_telemetry_record_with_config(&log_dir, &record, &cfg, &scrubber)
                    .expect("append telemetry");
            assert_eq!(written.parent(), Some(log_dir.as_path()));
        }

        // Active + .1 + .2 exist (max_rotated_files == 3), .3 must never exist.
        let active = log_dir.join(TELEMETRY_LOG_FILE_NAME);
        assert!(active.is_file());
        assert!(rotated_log_path(&log_dir, 1).is_file());
        assert!(rotated_log_path(&log_dir, 2).is_file());
        assert!(!rotated_log_path(&log_dir, 3).exists());

        let content = fs::read_to_string(&active).expect("read active log");
        assert!(!content.contains("alice"));
        assert!(!content.contains("example.com"));
        assert!(!content.contains("internal.corp"));
        assert!(!content.contains("secret.docx"));
        for line in content.lines() {
            let parsed: TelemetryLogRecord = serde_json::from_str(line).expect("valid json line");
            assert_eq!(parsed.schema_version, rocx_contracts::TELEMETRY_SCHEMA_VERSION);
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_log_dir_and_target_file() {
        let dir = TempDirGuard::new("symlink");
        let real_dir = dir.0.join("real");
        fs::create_dir_all(&real_dir).expect("real dir");
        let link_dir = dir.0.join("link_logs");
        std::os::unix::fs::symlink(&real_dir, &link_dir).expect("symlink dir");

        let rec = TelemetryLogRecord::new(
            TelemetryOperation::Convert,
            "docx",
            "pdf",
            1,
            &FidelityDiagnostics::new(),
        );
        let scrubber = PiiScrubber::from_values(&[], &[], &[]);
        let err = append_telemetry_record_with_config(
            &link_dir,
            &rec,
            &TelemetryLogConfig::default(),
            &scrubber,
        );
        assert!(matches!(err, Err(RecoveryError::UnsafePath(_, _))));

        let link_file = real_dir.join(TELEMETRY_LOG_FILE_NAME);
        let target_file = dir.0.join("outside.jsonl");
        fs::write(&target_file, b"").expect("outside file");
        std::os::unix::fs::symlink(&target_file, &link_file).expect("symlink file");
        let err2 = append_telemetry_record_with_config(
            &real_dir,
            &rec,
            &TelemetryLogConfig::default(),
            &scrubber,
        );
        assert!(matches!(err2, Err(RecoveryError::UnsafePath(_, _))));
    }
}
