#![forbid(unsafe_code)]

//! Layer 3 crash AutoRecover storage, native OS advisory file locks, and throttled worker.

pub mod crash_report;
pub mod error;
pub mod limits;
pub mod lock;
pub mod store;
pub mod telemetry_log;
pub mod worker;

pub use crash_report::{
    CrashBreadcrumb, CrashNotification, CrashNotifier, CrashReport, CrashReporterConfig,
    PiiScrubber, format_cli_crash_notice, install_panic_hook, install_panic_hook_with_notifier,
    is_crash_notice_suppressed, record_crash_breadcrumb, with_suppressed_crash_notice,
    write_crash_report,
};
pub use error::RecoveryError;
pub use limits::{
    DEFAULT_AUTORECOVER_INTERVAL_SECS, DEFAULT_MAX_GENERATIONS, MAX_AUTORECOVER_INTERVAL_SECS,
    MAX_CRASH_BREADCRUMBS, MAX_CRASH_REPORT_BYTES, MAX_CRASH_REPORTS, MAX_DOCUMENT_ID_LEN,
    MAX_GENERATION_FILES_PER_DOC, MAX_GENERATIONS, MAX_META_JSON_BYTES, MAX_PROFILE_RECOVERY_BYTES,
    MAX_RECOVERY_DOCUMENTS, MAX_SCAN_DIR_ENTRIES, MAX_SNAPSHOT_BYTES, MAX_SOURCE_NAME_BYTES,
};
pub use lock::{DocumentId, DocumentLock};
pub use store::{
    OriginalBackupMeta, RecoverableDraft, RecoveryConfig, RecoveryRestoreResult, RecoveryStore,
    RestoredOriginalBackup, SnapshotMeta,
};
pub use telemetry_log::{
    DEFAULT_MAX_TELEMETRY_FILE_BYTES, DEFAULT_MAX_TELEMETRY_ROTATED_FILES,
    MAX_TELEMETRY_LINE_BYTES, TELEMETRY_LOG_FILE_NAME, TelemetryLogConfig,
    append_telemetry_record, append_telemetry_record_with_config, resolve_telemetry_log_dir,
    resolve_telemetry_log_dir_with_env, serialize_scrubbed_telemetry_line,
};
pub use worker::{RecoveryHandle, RecoveryWorker};
