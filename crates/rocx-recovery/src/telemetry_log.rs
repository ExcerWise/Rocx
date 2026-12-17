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
mod tests;
