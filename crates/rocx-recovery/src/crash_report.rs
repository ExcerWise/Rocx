//! PII-scrubbed crash report generation, panic hook installation, and non-PII breadcrumbs.

use std::backtrace::Backtrace;
use std::cell::Cell;
use std::collections::VecDeque;
use std::fs;
use std::panic::{AssertUnwindSafe, PanicHookInfo, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};

use crate::error::RecoveryError;
use crate::limits::{MAX_CRASH_BREADCRUMBS, MAX_CRASH_REPORT_BYTES, MAX_CRASH_REPORTS};
use crate::lock::{ensure_safe_dir, validate_existing_safe_dir};
use crate::store::{StageTempFile, current_epoch_secs};

const CRASH_REPORT_SCHEMA_VERSION: u32 = 1;
const MAX_BREADCRUMB_FIELD_LEN: usize = 96;
const MIN_TOKEN_SCRUB_LEN: usize = 3;

static CRASH_REPORT_SEQ: AtomicU64 = AtomicU64::new(0);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static IN_PANIC_HOOK: AtomicBool = AtomicBool::new(false);
static CRASH_NOTIFIED: AtomicBool = AtomicBool::new(false);
static SCRUBBER_CACHE: OnceLock<PiiScrubber> = OnceLock::new();
static BREADCRUMBS: OnceLock<Mutex<VecDeque<CrashBreadcrumb>>> = OnceLock::new();

thread_local! {
    static SUPPRESS_CRASH_NOTICE_DEPTH: Cell<u32> = const { Cell::new(0) };
}

struct CrashNoticeSuppressionGuard;

impl Drop for CrashNoticeSuppressionGuard {
    fn drop(&mut self) {
        SUPPRESS_CRASH_NOTICE_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_sub(1));
        });
    }
}

/// Suppresses user-facing crash notifications on the current thread while `f` executes.
///
/// Crash reports are still written to disk inside the panic hook, while caught `catch_unwind`
/// recovery boundaries avoid popping a fatal crash dialog to the user.
pub fn with_suppressed_crash_notice<R>(f: impl FnOnce() -> R) -> R {
    SUPPRESS_CRASH_NOTICE_DEPTH.with(|depth| {
        depth.set(depth.get().saturating_add(1));
    });
    let _guard = CrashNoticeSuppressionGuard;
    f()
}

/// Returns `true` when user-facing crash notifications are suppressed on the current thread.
#[must_use]
pub fn is_crash_notice_suppressed() -> bool {
    SUPPRESS_CRASH_NOTICE_DEPTH.with(|depth| depth.get() > 0)
}

/// Summary passed to the user-facing crash handler after a panic report is captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashNotification {
    /// Application identifier (`"rocx"`, `"rocx-cli"`, etc.).
    pub app_name: String,
    /// Semantic application version string.
    pub app_version: String,
    /// Configured directory where crash reports are stored.
    pub crash_dir: PathBuf,
    /// Exact path of the crash report JSON written for this panic, if writing succeeded.
    pub report_path: Option<PathBuf>,
    /// Error description if writing the crash report JSON failed.
    pub write_error: Option<String>,
    /// Scrubbed panic payload message.
    pub message: String,
    /// Scrubbed source file, line, and column where the panic occurred.
    pub location: Option<String>,
    /// UTC ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
    pub timestamp_utc: String,
}

/// Callback invoked at most once when an unhandled panic occurs outside suppressed boundaries.
pub type CrashNotifier = Arc<dyn Fn(&CrashNotification) + Send + Sync>;

/// Non-PII operational breadcrumb recorded before panics for root-cause diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrashBreadcrumb {
    /// Non-PII operation or command identifier (e.g., `"edit.insertText"`, `"file.save"`).
    pub action: String,
    /// Optional format identifier (`"docx"`, `"odt"`, etc.).
    pub format: Option<String>,
    /// Optional monotonic store revision number.
    pub revision: Option<u64>,
    /// Unix epoch timestamp in seconds.
    pub timestamp_epoch_secs: u64,
}

/// Configuration for [`install_panic_hook`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReporterConfig {
    /// Safe non-symlink directory where crash report JSON files are written.
    pub crash_dir: PathBuf,
    /// Application binary identifier (`"rocx"` or `"rocx-cli"`).
    pub app_name: String,
    /// Semantic version string (`env!("CARGO_PKG_VERSION")`).
    pub app_version: String,
}

/// Structured, PII-scrubbed panic report written atomically to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrashReport {
    /// Report format schema version (`1`).
    pub schema_version: u32,
    /// Application identifier.
    pub app_name: String,
    /// Application version.
    pub app_version: String,
    /// Unix epoch timestamp in seconds when the panic occurred.
    pub timestamp_epoch_secs: u64,
    /// UTC ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
    pub timestamp_utc: String,
    /// Target OS (`std::env::consts::OS`).
    pub os: String,
    /// Target CPU architecture (`std::env::consts::ARCH`).
    pub arch: String,
    /// OS family (`std::env::consts::FAMILY`).
    pub family: String,
    /// Operating system process ID.
    pub process_id: u32,
    /// Scrubbed name of the panicking thread, if available.
    pub thread_name: Option<String>,
    /// Scrubbed source file, line, and column where the panic occurred.
    pub location: Option<String>,
    /// Scrubbed panic payload message.
    pub message: String,
    /// Scrubbed captured stack backtrace.
    pub backtrace: String,
    /// Recent non-PII command/lifecycle breadcrumbs leading up to the panic.
    pub breadcrumbs: Vec<CrashBreadcrumb>,
}

/// Environment-aware PII scrubber replacing usernames, home paths, hostnames, emails, URLs, and IPs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiiScrubber {
    home_dirs: Vec<String>,
    usernames: Vec<String>,
    hostnames: Vec<String>,
}

impl PiiScrubber {
    /// Builds a [`PiiScrubber`] from explicit environment-derived values, sorted longest-first.
    #[must_use]
    pub fn from_values(home_dirs: &[&str], usernames: &[&str], hostnames: &[&str]) -> Self {
        Self {
            home_dirs: normalize_candidates(home_dirs, 2),
            usernames: normalize_candidates(usernames, MIN_TOKEN_SCRUB_LEN),
            hostnames: normalize_candidates(hostnames, MIN_TOKEN_SCRUB_LEN),
        }
    }

    /// Captures process environment identifiers (`USERPROFILE`, `HOME`, `USERNAME`, etc.).
    #[must_use]
    pub fn from_env() -> Self {
        let env_vals = |keys: &[&str]| -> Vec<String> {
            keys.iter()
                .filter_map(|k| std::env::var(k).ok())
                .filter(|v| !v.trim().is_empty())
                .collect()
        };
        let homes = env_vals(&["USERPROFILE", "HOME"]);
        let users = env_vals(&["USERNAME", "USER", "LOGNAME"]);
        let hosts = env_vals(&["COMPUTERNAME", "HOSTNAME"]);
        let home_refs: Vec<&str> = homes.iter().map(String::as_str).collect();
        let user_refs: Vec<&str> = users.iter().map(String::as_str).collect();
        let host_refs: Vec<&str> = hosts.iter().map(String::as_str).collect();
        Self::from_values(&home_refs, &user_refs, &host_refs)
    }

    /// Returns the process-cached [`PiiScrubber`] safe to query inside a panic hook.
    #[must_use]
    pub fn cached() -> &'static Self {
        SCRUBBER_CACHE.get_or_init(Self::from_env)
    }

    /// Scrubs all PII from `input` while preserving crate-relative source paths for debugging.
    #[must_use]
    pub fn scrub_pii(&self, input: &str) -> String {
        let mut out = normalize_crate_paths(input);
        out = redact_file_uris(&out);
        out = redact_urls(&out);
        out = redact_emails(&out);
        out = redact_ipv4(&out);
        out = redact_absolute_paths(&out);
        for home in &self.home_dirs {
            out = replace_home_path_case_insensitive(&out, home);
        }
        for user in &self.usernames {
            out = replace_token_boundary_insensitive(&out, user, "<USER>");
        }
        for host in &self.hostnames {
            out = replace_token_boundary_insensitive(&out, host, "<HOST>");
        }
        out
    }
}

/// Records a non-PII technical breadcrumb into the bounded global ring buffer.
pub fn record_crash_breadcrumb(action: &str, format: Option<&str>, revision: Option<u64>) {
    let clean_action = clamp_breadcrumb_token(action);
    if clean_action.is_empty() {
        return;
    }
    let clean_format = format.map(clamp_breadcrumb_token).filter(|s| !s.is_empty());
    let crumb = CrashBreadcrumb {
        action: clean_action,
        format: clean_format,
        revision,
        timestamp_epoch_secs: current_epoch_secs(),
    };
    let ring =
        BREADCRUMBS.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_CRASH_BREADCRUMBS)));
    let mut guard = ring.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.len() >= MAX_CRASH_BREADCRUMBS {
        guard.pop_front();
    }
    guard.push_back(crumb);
}

/// Returns a snapshot of recent non-PII breadcrumbs in chronological order.
#[must_use]
pub fn snapshot_crash_breadcrumbs() -> Vec<CrashBreadcrumb> {
    let Some(ring) = BREADCRUMBS.get() else {
        return Vec::new();
    };
    let guard = ring.lock().unwrap_or_else(PoisonError::into_inner);
    guard.iter().cloned().collect()
}

/// Clears recorded breadcrumbs (primarily for deterministic testing).
pub fn clear_crash_breadcrumbs() {
    if let Some(ring) = BREADCRUMBS.get() {
        let mut guard = ring.lock().unwrap_or_else(PoisonError::into_inner);
        guard.clear();
    }
}

/// Installs the global panic hook once, writing PII-free crash reports into `config.crash_dir`.
///
/// The hook guards against re-entrant panics, captures full technical details (location,
/// scrubbed payload, scrubbed forced backtrace, OS/arch, recent non-PII breadcrumbs), writes
/// the report atomically to disk, and then invokes the previously installed hook.
pub fn install_panic_hook(config: CrashReporterConfig) {
    install_panic_hook_with_notifier(config, None);
}

/// Installs the global panic hook once, writing PII-free crash reports into `config.crash_dir`
/// and optionally notifying the user via `notifier` on unsuppressed panics.
pub fn install_panic_hook_with_notifier(
    config: CrashReporterConfig,
    notifier: Option<CrashNotifier>,
) {
    let _ = SCRUBBER_CACHE.get_or_init(PiiScrubber::from_env);
    if HOOK_INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !IN_PANIC_HOOK.swap(true, Ordering::AcqRel) {
            let _guard = HookReentrancyGuard;
            let report = build_crash_report_from_panic_info(&config, info);
            let (report_path, write_error) = match write_crash_report(&config.crash_dir, &report) {
                Ok(path) => (Some(path), None),
                Err(err) => (None, Some(err.to_string())),
            };
            let notification = CrashNotification {
                app_name: report.app_name,
                app_version: report.app_version,
                crash_dir: config.crash_dir.clone(),
                report_path,
                write_error,
                message: report.message,
                location: report.location,
                timestamp_utc: report.timestamp_utc,
            };
            let _ = dispatch_crash_notification(&notification, &CRASH_NOTIFIED, notifier.as_ref());
        }
        previous(info);
    }));
}

pub(crate) fn dispatch_crash_notification(
    notification: &CrashNotification,
    notified_flag: &AtomicBool,
    notifier: Option<&CrashNotifier>,
) -> bool {
    if is_crash_notice_suppressed() {
        return false;
    }
    let Some(cb) = notifier else {
        return false;
    };
    if notified_flag.swap(true, Ordering::AcqRel) {
        return false;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| cb(notification)));
    true
}

/// Formats a concise terminal crash notice containing the crash log path for CLI processes.
#[must_use]
pub fn format_cli_crash_notice(notification: &CrashNotification) -> String {
    match (&notification.report_path, &notification.write_error) {
        (Some(path), _) => format!(
            "{} {} encountered an unexpected error.\nCrash log written to: {}\nPersonal data (usernames, paths, emails) inside the log has been scrubbed.",
            notification.app_name,
            notification.app_version,
            path.display()
        ),
        (None, Some(err)) => format!(
            "{} {} encountered an unexpected error.\nCrash log could not be written to {} ({err}).",
            notification.app_name,
            notification.app_version,
            notification.crash_dir.display()
        ),
        (None, None) => format!(
            "{} {} encountered an unexpected error.\nCrash log directory: {}",
            notification.app_name,
            notification.app_version,
            notification.crash_dir.display()
        ),
    }
}

struct HookReentrancyGuard;

impl Drop for HookReentrancyGuard {
    fn drop(&mut self) {
        IN_PANIC_HOOK.store(false, Ordering::Release);
    }
}

/// Builds a scrubbed [`CrashReport`] from panic hook metadata and a forced backtrace.
#[must_use]
pub fn build_crash_report_from_panic_info(
    config: &CrashReporterConfig,
    info: &PanicHookInfo<'_>,
) -> CrashReport {
    let message = extract_panic_payload_str(info.payload());
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
    let thread_name = std::thread::current().name().map(str::to_owned);
    let backtrace = Backtrace::force_capture().to_string();
    build_crash_report_from_parts(
        config,
        PiiScrubber::cached(),
        thread_name.as_deref(),
        location.as_deref(),
        &message,
        &backtrace,
        snapshot_crash_breadcrumbs(),
    )
}

/// Builds a scrubbed [`CrashReport`] from explicit raw fields and a [`PiiScrubber`].
#[must_use]
pub fn build_crash_report_from_parts(
    config: &CrashReporterConfig,
    scrubber: &PiiScrubber,
    thread_name: Option<&str>,
    location: Option<&str>,
    raw_message: &str,
    raw_backtrace: &str,
    breadcrumbs: Vec<CrashBreadcrumb>,
) -> CrashReport {
    let epoch = current_epoch_secs();
    CrashReport {
        schema_version: CRASH_REPORT_SCHEMA_VERSION,
        app_name: config.app_name.clone(),
        app_version: config.app_version.clone(),
        timestamp_epoch_secs: epoch,
        timestamp_utc: format_epoch_iso8601_utc(epoch),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        family: std::env::consts::FAMILY.to_owned(),
        process_id: std::process::id(),
        thread_name: thread_name.map(|s| scrubber.scrub_pii(s)),
        location: location.map(|s| scrubber.scrub_pii(s)),
        message: scrubber.scrub_pii(raw_message),
        backtrace: scrubber.scrub_pii(raw_backtrace),
        breadcrumbs,
    }
}

/// Atomically writes `report` to `crash_dir`, enforces [`MAX_CRASH_REPORT_BYTES`], and prunes
/// oldest reports beyond [`MAX_CRASH_REPORTS`].
pub fn write_crash_report(
    crash_dir: &Path,
    report: &CrashReport,
) -> Result<PathBuf, RecoveryError> {
    if crash_dir.as_os_str().is_empty() {
        return Err(RecoveryError::InvalidConfig(
            "crash_dir cannot be empty".to_owned(),
        ));
    }
    ensure_safe_dir(crash_dir)?;

    let bytes = encode_bounded_crash_report(report)?;
    let seq = CRASH_REPORT_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = format!(
        "crash-{:013}-{}-{seq}.json",
        report.timestamp_epoch_secs, report.process_id
    );
    let dest_path = crash_dir.join(file_name);
    let staged = StageTempFile::create_and_write(crash_dir, "crash.part", &bytes)?;
    staged.persist(&dest_path)?;

    prune_old_crash_reports(crash_dir)?;
    Ok(dest_path)
}

fn encode_bounded_crash_report(report: &CrashReport) -> Result<Vec<u8>, RecoveryError> {
    let mut encoded = serde_json::to_vec_pretty(report)?;
    if encoded.len() <= MAX_CRASH_REPORT_BYTES {
        return Ok(encoded);
    }

    let mut bounded = report.clone();
    let overhead = encoded.len().saturating_sub(bounded.backtrace.len());
    let marker = "\n... [backtrace truncated to stay within 512 KiB limit]";
    let target_bt_len = MAX_CRASH_REPORT_BYTES.saturating_sub(overhead + marker.len() + 64);
    let mut cut = target_bt_len.min(bounded.backtrace.len());
    while cut > 0 && !bounded.backtrace.is_char_boundary(cut) {
        cut -= 1;
    }
    bounded.backtrace.truncate(cut);
    bounded.backtrace.push_str(marker);

    encoded = serde_json::to_vec_pretty(&bounded)?;
    if encoded.len() > MAX_CRASH_REPORT_BYTES {
        bounded.backtrace.clear();
        bounded.backtrace.push_str(marker.trim_start());
        encoded = serde_json::to_vec_pretty(&bounded)?;
    }
    if encoded.len() > MAX_CRASH_REPORT_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "crash report size {} exceeds {MAX_CRASH_REPORT_BYTES}",
            encoded.len()
        )));
    }
    Ok(encoded)
}

fn prune_old_crash_reports(crash_dir: &Path) -> Result<(), RecoveryError> {
    if !validate_existing_safe_dir(crash_dir)? {
        return Ok(());
    }
    let mut names: Vec<String> = Vec::new();
    for entry in fs::read_dir(crash_dir)?.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with("crash-") && name.ends_with(".json") {
            names.push(name);
        }
    }
    names.sort();
    let excess = names.len().saturating_sub(MAX_CRASH_REPORTS);
    for old_name in names.into_iter().take(excess) {
        let _ = fs::remove_file(crash_dir.join(old_name));
    }
    Ok(())
}

fn extract_panic_payload_str(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        return (*s).to_owned();
    }
    if let Some(s) = payload.downcast_ref::<String>() {
        return s.clone();
    }
    "non-string panic payload".to_owned()
}

fn clamp_breadcrumb_token(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_control() || out.len() >= MAX_BREADCRUMB_FIELD_LEN {
            break;
        }
        out.push(ch);
    }
    out.trim().to_owned()
}

fn normalize_candidates(raw: &[&str], min_len: usize) -> Vec<String> {
    let mut list: Vec<String> = raw
        .iter()
        .map(|s| s.trim())
        .filter(|s| s.len() >= min_len)
        .map(str::to_owned)
        .collect();
    list.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    list.dedup();
    list
}

fn normalize_crate_paths(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((prefix_end, marker_rel)) = find_next_crate_marker(rest) {
        if let Some(path_start) = find_path_token_start(&rest[..prefix_end]) {
            result.push_str(&rest[..path_start]);
            let normalized_tail = rest[prefix_end + marker_rel..].replace('\\', "/");
            // Advance until the end of this path token so remaining text keeps backslashes intact.
            let token_end = find_path_token_end(&rest[prefix_end..]).saturating_add(prefix_end);
            let rel_slice = &rest[prefix_end + marker_rel..token_end];
            let _ = normalized_tail;
            result.push_str(&rel_slice.replace('\\', "/"));
            rest = &rest[token_end..];
        } else {
            let advance = prefix_end + 1;
            result.push_str(&rest[..advance]);
            rest = &rest[advance..];
        }
    }
    result.push_str(rest);
    result
}

fn find_next_crate_marker(text: &str) -> Option<(usize, usize)> {
    const MARKERS: [&str; 4] = ["\\crates\\", "/crates/", "\\apps\\", "/apps/"];
    let mut best: Option<(usize, usize)> = None;
    for marker in MARKERS {
        if let Some(pos) = text.find(marker) {
            let cand = (pos, 1);
            if best.is_none_or(|(b_pos, _)| cand.0 < b_pos) {
                best = Some(cand);
            }
        }
    }
    best
}

fn find_path_token_start(before_marker: &str) -> Option<usize> {
    let bytes = before_marker.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        let b = bytes[i - 1];
        if b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'(' | b'<' | b'`') {
            break;
        }
        i -= 1;
    }
    let prefix = &before_marker[i..];
    let looks_rooted = (prefix.len() >= 2
        && prefix.as_bytes()[0].is_ascii_alphabetic()
        && prefix.as_bytes()[1] == b':')
        || prefix.starts_with('/')
        || prefix.starts_with("\\\\")
        || prefix.starts_with("file://");
    looks_rooted.then_some(i)
}

fn find_path_token_end(slice: &str) -> usize {
    let bytes = slice.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b')' | b'>' | b',' | b'`') {
            break;
        }
        if b == b':' && i > 1 && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            break;
        }
        i += 1;
    }
    i
}

fn replace_home_path_case_insensitive(haystack: &str, needle: &str) -> String {
    if needle.is_empty() || haystack.len() < needle.len() {
        return haystack.to_owned();
    }
    let h_lower = haystack.to_ascii_lowercase();
    let n_lower = needle.to_ascii_lowercase();
    if h_lower.len() != haystack.len() {
        return haystack.replace(needle, "<HOME>");
    }
    let bytes = haystack.as_bytes();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(rel) = h_lower[pos..].find(&n_lower) {
        let idx = pos + rel;
        let mut end = idx + needle.len();
        if matches!(bytes.get(end), Some(b'\\' | b'/')) {
            end += scan_path_until_delim(&bytes[end..]);
        }
        out.push_str(&haystack[pos..idx]);
        out.push_str("<HOME>");
        pos = end;
    }
    out.push_str(&haystack[pos..]);
    out
}

fn replace_token_boundary_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || haystack.len() < needle.len() {
        return haystack.to_owned();
    }
    let h_lower = haystack.to_ascii_lowercase();
    let n_lower = needle.to_ascii_lowercase();
    if h_lower.len() != haystack.len() {
        return haystack.replace(needle, replacement);
    }
    let bytes = haystack.as_bytes();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(rel) = h_lower[pos..].find(&n_lower) {
        let idx = pos + rel;
        let end = idx + needle.len();
        let left_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
        let right_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        out.push_str(&haystack[pos..idx]);
        if left_ok && right_ok {
            out.push_str(replacement);
        } else {
            out.push_str(&haystack[idx..end]);
        }
        pos = end;
    }
    out.push_str(&haystack[pos..]);
    out
}

const fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn redact_file_uris(input: &str) -> String {
    redact_prefixed_tokens(input, &["file://"], "<PATH>")
}

fn redact_urls(input: &str) -> String {
    redact_prefixed_tokens(input, &["https://", "http://", "ftp://"], "<URL>")
}

fn redact_prefixed_tokens(input: &str, prefixes: &[&str], replacement: &str) -> String {
    let lower = input.to_ascii_lowercase();
    if lower.len() != input.len() {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while pos < input.len() {
        let next = prefixes
            .iter()
            .filter_map(|p| lower[pos..].find(p).map(|rel| pos + rel))
            .min();
        let Some(start) = next else {
            out.push_str(&input[pos..]);
            break;
        };
        out.push_str(&input[pos..start]);
        out.push_str(replacement);
        pos = start + scan_non_delim(&input.as_bytes()[start..]);
    }
    out
}

fn scan_non_delim(bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b')' | b'>' | b']' | b'`') {
            break;
        }
        i += 1;
    }
    i
}

fn redact_emails(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@'
            && let Some((start, end)) = match_email_span(bytes, i)
            && out.len() >= (i - start)
        {
            let keep = out.len() - (i - start);
            out.truncate(keep);
            out.push_str("<EMAIL>");
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_email_span(bytes: &[u8], at_idx: usize) -> Option<(usize, usize)> {
    let mut start = at_idx;
    while start > 0 && is_email_local_byte(bytes[start - 1]) {
        start -= 1;
    }
    if start == at_idx {
        return None;
    }
    let mut end = at_idx + 1;
    let mut saw_dot = false;
    while end < bytes.len() && is_email_domain_byte(bytes[end]) {
        if bytes[end] == b'.' {
            saw_dot = true;
        }
        end += 1;
    }
    let domain = &bytes[at_idx + 1..end];
    if !saw_dot || domain.starts_with(b".") || domain.ends_with(b".") || domain.len() < 3 {
        return None;
    }
    Some((start, end))
}

const fn is_email_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+')
}

const fn is_email_domain_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

fn redact_ipv4(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'.')
            && let Some(end) = match_ipv4_end(bytes, i)
        {
            out.push_str("<IP>");
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_ipv4_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut idx = start;
    for octet in 0..4 {
        let mut digits = 0usize;
        let mut val = 0u16;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            val = val * 10 + u16::from(bytes[idx] - b'0');
            digits += 1;
            idx += 1;
            if digits > 3 || val > 255 {
                return None;
            }
        }
        if digits == 0 {
            return None;
        }
        if octet < 3 {
            if bytes.get(idx) != Some(&b'.') {
                return None;
            }
            idx += 1;
        }
    }
    if bytes
        .get(idx)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'.')
    {
        return None;
    }
    Some(idx)
}

fn redact_absolute_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = match_sensitive_abs_path(bytes, i) {
            out.push_str("<PATH>");
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_sensitive_abs_path(bytes: &[u8], i: usize) -> Option<usize> {
    let prev_ok = i == 0
        || bytes[i - 1].is_ascii_whitespace()
        || matches!(bytes[i - 1], b'"' | b'\'' | b'(' | b'<' | b'`' | b'=');
    if !prev_ok {
        return None;
    }
    if bytes.get(i..i + 4).is_some_and(|w| w == b"\\\\?\\")
        || bytes.get(i..i + 2).is_some_and(|w| w == b"\\\\")
    {
        return Some(i + scan_path_until_delim(&bytes[i..]));
    }
    let is_win_drive = bytes.get(i).is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(i + 1) == Some(&b':')
        && matches!(bytes.get(i + 2), Some(b'\\' | b'/'));
    if is_win_drive {
        return Some(i + scan_path_until_delim(&bytes[i..]));
    }
    const UNIX_ROOTS: [&[u8]; 8] = [
        b"/Users/",
        b"/home/",
        b"/tmp/",
        b"/var/",
        b"/private/",
        b"/data/user/",
        b"/data/data/",
        b"/storage/emulated/",
    ];
    if UNIX_ROOTS.iter().any(|p| bytes[i..].starts_with(p)) {
        return Some(i + scan_path_until_delim(&bytes[i..]));
    }
    None
}

fn scan_path_until_delim(bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b')' | b'>' | b',' | b'`') {
            break;
        }
        if b == b':' && i > 1 && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            break;
        }
        i += 1;
    }
    i
}

fn format_epoch_iso8601_utc(epoch_secs: u64) -> String {
    let days = i128::from(epoch_secs / 86_400);
    let rem = epoch_secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i128::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    use super::{
        CrashBreadcrumb, CrashNotification, CrashNotifier, CrashReporterConfig, PiiScrubber,
        build_crash_report_from_parts, clear_crash_breadcrumbs, dispatch_crash_notification,
        format_cli_crash_notice, format_epoch_iso8601_utc, is_crash_notice_suppressed,
        record_crash_breadcrumb, snapshot_crash_breadcrumbs, with_suppressed_crash_notice,
        write_crash_report,
    };
    use crate::error::RecoveryError;
    use crate::limits::{MAX_CRASH_BREADCRUMBS, MAX_CRASH_REPORT_BYTES, MAX_CRASH_REPORTS};

    static CRASH_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct CrashTempDir(PathBuf);

    impl CrashTempDir {
        fn new(tag: &str) -> Self {
            let seq = CRASH_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "rocx-crash-test-{tag}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
    }

    impl Drop for CrashTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn scrubber_redacts_all_pii_while_preserving_crate_paths() {
        let scrubber = PiiScrubber::from_values(
            &[r"C:\Users\Alice", "/home/alice"],
            &["Alice", "bob"],
            &["WORKSTATION-07"],
        );
        let raw = r#"thread 'alice-worker' panicked at C:\Users\Alice\source\Rocx\crates\rocx-io\src\rtf.rs:42:9:
failed for Alice on WORKSTATION-07: cannot open "C:\Users\Alice\Documents\secret.docx" or /Users/alice/notes.md or \\corp\share\payroll.docx or file:///C:/Users/Alice/x.docx, contact alice.smith@example.com via https://internal.corp/doc?token=abc on 192.168.1.45 (bob_helper untouched)"#;

        let scrubbed = scrubber.scrub_pii(raw);

        assert!(scrubbed.contains("crates/rocx-io/src/rtf.rs:42:9"));
        assert!(!scrubbed.contains("Alice"));
        assert!(!scrubbed.contains("alice"));
        assert!(!scrubbed.contains("WORKSTATION-07"));
        assert!(!scrubbed.contains("secret.docx"));
        assert!(!scrubbed.contains("notes.md"));
        assert!(!scrubbed.contains("payroll.docx"));
        assert!(!scrubbed.contains("example.com"));
        assert!(!scrubbed.contains("internal.corp"));
        assert!(!scrubbed.contains("192.168.1.45"));
        assert!(scrubbed.contains("<EMAIL>"));
        assert!(scrubbed.contains("<URL>"));
        assert!(scrubbed.contains("<IP>"));
        assert!(scrubbed.contains("<PATH>"));
        assert!(scrubbed.contains("<HOST>"));
        assert!(scrubbed.contains("bob_helper"));
    }

    #[test]
    fn scrubber_redacts_android_app_and_emulated_storage_paths() {
        let scrubber = PiiScrubber::from_values(&[], &[], &[]);
        let raw = concat!(
            "failed opening /data/user/0/dev.rocx.app/files/secret.docx, ",
            "cache=\"/data/data/pro.rocx.app/cache/tmp.docx\", ",
            "and /storage/emulated/0/Documents/confidential.docx"
        );

        let scrubbed = scrubber.scrub_pii(raw);

        assert!(!scrubbed.contains("/data/user/"));
        assert!(!scrubbed.contains("dev.rocx.app"));
        assert!(!scrubbed.contains("secret.docx"));
        assert!(!scrubbed.contains("/data/data/"));
        assert!(!scrubbed.contains("pro.rocx.app"));
        assert!(!scrubbed.contains("tmp.docx"));
        assert!(!scrubbed.contains("/storage/emulated/"));
        assert!(!scrubbed.contains("confidential.docx"));
        assert_eq!(scrubbed.matches("<PATH>").count(), 3);
    }

    #[test]
    fn breadcrumbs_ring_is_bounded_and_sanitizes_control_chars() {
        clear_crash_breadcrumbs();
        for idx in 0..(MAX_CRASH_BREADCRUMBS + 4) {
            record_crash_breadcrumb(&format!("cmd.{idx}\nline2"), Some("docx"), Some(idx as u64));
        }
        let snap = snapshot_crash_breadcrumbs();
        assert_eq!(snap.len(), MAX_CRASH_BREADCRUMBS);
        assert_eq!(snap.first().map(|b| b.action.as_str()), Some("cmd.4"));
        assert_eq!(snap.last().map(|b| b.action.as_str()), Some("cmd.19"));
    }

    #[test]
    fn write_crash_report_truncates_oversized_backtrace_and_prunes_oldest() {
        let tmp = CrashTempDir::new("prune");
        let crash_dir = tmp.0.join("crashes");
        let scrubber = PiiScrubber::from_values(&[r"C:\Users\Jdoe"], &["jdoe"], &["HOST-X"]);
        let cfg = CrashReporterConfig {
            crash_dir: crash_dir.clone(),
            app_name: "rocx".to_owned(),
            app_version: "0.1.0".to_owned(),
        };

        let huge_bt = "at frame C:\\Users\\Jdoe\\secret.txt\n".repeat(40_000);
        let big_report = build_crash_report_from_parts(
            &cfg,
            &scrubber,
            Some("main"),
            Some(r"C:\Users\Jdoe\repo\apps\rocx\src\main.rs:10:5"),
            "panic on jdoe@example.org",
            &huge_bt,
            vec![CrashBreadcrumb {
                action: "file.save".to_owned(),
                format: Some("docx".to_owned()),
                revision: Some(3),
                timestamp_epoch_secs: 1_700_000_000,
            }],
        );
        assert!(!big_report.message.contains("jdoe"));
        assert_eq!(
            big_report.location.as_deref(),
            Some("apps/rocx/src/main.rs:10:5")
        );

        let first_path =
            write_crash_report(&crash_dir, &big_report).expect("write oversized report");
        let raw = fs::read(&first_path).expect("read written report");
        assert!(raw.len() <= MAX_CRASH_REPORT_BYTES);
        let text = String::from_utf8(raw).expect("valid utf-8");
        assert!(text.contains("backtrace truncated"));
        assert!(!text.contains("Jdoe"));

        for _ in 0..(MAX_CRASH_REPORTS + 5) {
            let small = build_crash_report_from_parts(
                &cfg,
                &scrubber,
                Some("worker"),
                None,
                "boom",
                "stack",
                Vec::new(),
            );
            write_crash_report(&crash_dir, &small).expect("write small report");
        }

        let kept = fs::read_dir(&crash_dir)
            .expect("read dir")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
            .count();
        assert_eq!(kept, MAX_CRASH_REPORTS);
        assert_eq!(format_epoch_iso8601_utc(0), "1970-01-01T00:00:00Z");

        let blocker = tmp.0.join("not_a_dir");
        fs::write(&blocker, b"x").expect("write blocker");
        assert!(matches!(
            write_crash_report(&blocker, &big_report),
            Err(RecoveryError::UnsafePath(_, _))
        ));
    }

    fn sample_notification(
        report_path: Option<PathBuf>,
        write_error: Option<&str>,
    ) -> CrashNotification {
        CrashNotification {
            app_name: "rocx".to_owned(),
            app_version: "0.1.0".to_owned(),
            crash_dir: PathBuf::from(r"C:\Users\Test\AppData\Roaming\Rocx\crashes"),
            report_path,
            write_error: write_error.map(str::to_owned),
            message: "boom".to_owned(),
            location: Some("apps/rocx/src/ui/mod.rs:1:1".to_owned()),
            timestamp_utc: "2026-12-02T14:46:59Z".to_owned(),
        }
    }

    #[test]
    fn dispatch_crash_notification_notifies_at_most_once() {
        let notified = AtomicBool::new(false);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_cb = Arc::clone(&calls);
        let notifier: CrashNotifier = Arc::new(move |_| {
            calls_cb.fetch_add(1, Ordering::Relaxed);
        });
        let note = sample_notification(Some(PathBuf::from(r"C:\crashes\crash-1.json")), None);

        assert!(dispatch_crash_notification(
            &note,
            &notified,
            Some(&notifier)
        ));
        assert!(!dispatch_crash_notification(
            &note,
            &notified,
            Some(&notifier)
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn suppressed_crash_notice_restores_after_nested_and_unwinding_scopes() {
        let notified = AtomicBool::new(false);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_cb = Arc::clone(&calls);
        let notifier: CrashNotifier = Arc::new(move |_| {
            calls_cb.fetch_add(1, Ordering::Relaxed);
        });
        let note = sample_notification(None, Some("disk full"));

        assert!(!is_crash_notice_suppressed());
        let unwind_res = catch_unwind(AssertUnwindSafe(|| {
            with_suppressed_crash_notice(|| {
                assert!(is_crash_notice_suppressed());
                with_suppressed_crash_notice(|| {
                    assert!(!dispatch_crash_notification(
                        &note,
                        &notified,
                        Some(&notifier)
                    ));
                });
                assert!(is_crash_notice_suppressed());
                panic!("simulated caught transaction panic");
            });
        }));
        assert!(unwind_res.is_err());
        assert!(!is_crash_notice_suppressed());
        assert!(!notified.load(Ordering::Acquire));

        assert!(dispatch_crash_notification(
            &note,
            &notified,
            Some(&notifier)
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn panicking_notifier_is_caught_safely() {
        let notified = AtomicBool::new(false);
        let notifier: CrashNotifier = Arc::new(|_| {
            panic!("notifier failure");
        });
        let note = sample_notification(None, None);
        assert!(dispatch_crash_notification(
            &note,
            &notified,
            Some(&notifier)
        ));
    }

    #[test]
    fn format_cli_crash_notice_includes_report_path_or_error_fallback() {
        let with_path = format_cli_crash_notice(&sample_notification(
            Some(PathBuf::from("/tmp/rocx-crashes/crash-1.json")),
            None,
        ));
        assert!(with_path.contains("crash-1.json"));
        assert!(with_path.contains("scrubbed"));

        let with_err =
            format_cli_crash_notice(&sample_notification(None, Some("permission denied")));
        assert!(with_err.contains("permission denied"));
        assert!(with_err.contains("crashes"));
    }
}
