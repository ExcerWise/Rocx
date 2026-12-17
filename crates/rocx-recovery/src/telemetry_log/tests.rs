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
    diag.record(
        FidelityDiagnosticKind::FontOutlineFallbackVariable,
        "variable_font",
    );

    let mut record =
        TelemetryLogRecord::new(TelemetryOperation::PdfExport, "docx", "pdf", 3, &diag);
    // Simulate accidental PII injection to verify defense-in-depth scrubbing.
    record.app_version = r"C:\Users\alice\secret.docx alice workstation-alice".to_owned();
    record.source_format = "alice@example.com".to_owned();
    record.target_format = "https://internal.corp/secret".to_owned();

    let cfg = TelemetryLogConfig {
        max_file_bytes: 220,
        max_rotated_files: 3,
    };
    for _ in 0..8 {
        let written = append_telemetry_record_with_config(&log_dir, &record, &cfg, &scrubber)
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
        assert_eq!(
            parsed.schema_version,
            rocx_contracts::TELEMETRY_SCHEMA_VERSION
        );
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
