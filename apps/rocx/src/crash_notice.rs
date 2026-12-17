#![forbid(unsafe_code)]

//! User-facing desktop crash notification formatting, dialog suppression, and OS alert dispatch.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use rocx_recovery::{CrashNotification, CrashNotifier};

use crate::cli::CliArgs;

const MAX_PANIC_SUMMARY_CHARS: usize = 240;

/// Configuration describing recovery state and display options for the desktop crash handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopCrashNoticeConfig {
    /// Human-readable application edition name (e.g. `"Rocx"`).
    pub edition_display_name: String,
    /// Per-profile AutoRecover directory (`<profile>/recovery`).
    pub recovery_dir: PathBuf,
    /// Whether AutoRecover was enabled for this session.
    pub autorecover_enabled: bool,
    /// Configured AutoRecover flush interval in seconds.
    pub autorecover_interval_secs: u64,
    /// Whether to present a native modal OS dialog in addition to logging to `stderr`.
    pub show_native_dialog: bool,
}

/// Formatted title and body displayed when an unhandled desktop panic occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashDialogContent {
    /// Window title for the OS error dialog.
    pub title: String,
    /// Multi-section guidance describing the error, crash log path, and recovery steps.
    pub body: String,
}

/// Returns `true` when interactive desktop runs should display a native OS crash dialog.
#[must_use]
pub fn should_show_crash_dialog(cli: &CliArgs) -> bool {
    should_show_crash_dialog_with_env(cli, |key| std::env::var_os(key))
}

/// Evaluates whether a native OS crash dialog should be shown given `cli` and `read_env`.
pub fn should_show_crash_dialog_with_env<F>(cli: &CliArgs, mut read_env: F) -> bool
where
    F: FnMut(&str) -> Option<OsString>,
{
    if cli.headless_probe || cli.smoke_exit_ms.is_some() || cli.control_port.is_some() {
        return false;
    }
    if env_flag_truthy(read_env("ROCX_NO_CRASH_DIALOG")) || env_flag_truthy(read_env("CI")) {
        return false;
    }
    true
}

fn env_flag_truthy(raw: Option<OsString>) -> bool {
    let Some(val) = raw else {
        return false;
    };
    let text = val.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

fn sanitize_summary_line(raw: &str) -> Option<String> {
    let mut cleaned = String::new();
    let mut last_was_space = false;
    for ch in raw.trim().chars() {
        let mapped = if ch.is_control() { ' ' } else { ch };
        if mapped.is_whitespace() {
            if !last_was_space && !cleaned.is_empty() {
                cleaned.push(' ');
                last_was_space = true;
            }
        } else {
            cleaned.push(mapped);
            last_was_space = false;
        }
    }
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((byte_idx, _)) = trimmed.char_indices().nth(MAX_PANIC_SUMMARY_CHARS) {
        let prefix = trimmed[..byte_idx].trim_end();
        return Some(format!("{prefix}..."));
    }
    Some(trimmed.to_owned())
}

fn format_crash_log_section(notification: &CrashNotification) -> String {
    match (&notification.report_path, &notification.write_error) {
        (Some(path), _) => format!(
            "Crash log written to:\n{}\nPersonal data (usernames, paths, emails) inside the log has been scrubbed so it is safe to share when reporting this issue.",
            path.display()
        ),
        (None, Some(err)) => format!(
            "Crash log could not be written to:\n{}\nReason: {err}",
            notification.crash_dir.display()
        ),
        (None, None) => format!("Crash log directory:\n{}", notification.crash_dir.display()),
    }
}

fn format_recovery_section(config: &DesktopCrashNoticeConfig) -> String {
    let app = &config.edition_display_name;
    let recovery_dir = config.recovery_dir.display();
    if config.autorecover_enabled {
        format!(
            "How to recover your document(s):\n1. Reopen {app}. AutoRecover saves snapshots every {} seconds while you edit and will automatically open the Document Recovery dialog on startup.\n2. Select \"Restore Recovered Document\" for each draft you want to keep, then save it with File -> Save As.\n3. AutoRecover snapshots are stored in:\n   {recovery_dir}\n   You can copy this folder before restarting if you want a manual backup.",
            config.autorecover_interval_secs
        )
    } else {
        format!(
            "How to recover your document(s):\nAutoRecover was disabled for this session, so automatic crash snapshots may not be available.\n1. Reopen {app} and open your last saved copy of the document.\n2. Any earlier AutoRecover snapshots, if present, are stored in:\n   {recovery_dir}"
        )
    }
}

/// Builds the title and body shown to the user when an unhandled crash occurs.
#[must_use]
pub fn build_crash_dialog_content(
    config: &DesktopCrashNoticeConfig,
    notification: &CrashNotification,
) -> CrashDialogContent {
    let app = &config.edition_display_name;
    let title = format!("{app} — Unexpected Error");
    let mut sections = vec![match sanitize_summary_line(&notification.message) {
        Some(summary) => {
            format!("{app} encountered an unexpected error and needs to close.\nDetails: {summary}")
        }
        None => format!("{app} encountered an unexpected error and needs to close."),
    }];
    sections.push(format_crash_log_section(notification));
    sections.push(format_recovery_section(config));

    CrashDialogContent {
        title,
        body: sections.join("\n\n"),
    }
}

#[cfg(not(test))]
fn show_native_crash_dialog(content: &CrashDialogContent) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(&content.title)
        .set_description(&content.body)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

#[cfg(test)]
fn show_native_crash_dialog(_content: &CrashDialogContent) {}

/// Builds a [`CrashNotifier`] that prints the formatted crash notice to `stderr` and optionally
/// shows a native OS error dialog.
#[must_use]
pub fn build_desktop_crash_notifier(config: DesktopCrashNoticeConfig) -> CrashNotifier {
    Arc::new(move |notification| {
        let content = build_crash_dialog_content(&config, notification);
        eprintln!("{}\n\n{}", content.title, content.body);
        if config.show_native_dialog {
            show_native_crash_dialog(&content);
        }
    })
}

/// Builds a [`CrashNotifier`] forwarding formatted [`CrashDialogContent`] into `sink` for testing.
#[must_use]
pub fn build_desktop_crash_notifier_with_sink(
    config: DesktopCrashNoticeConfig,
    sink: Arc<dyn Fn(&CrashDialogContent) + Send + Sync>,
) -> CrashNotifier {
    Arc::new(move |notification| {
        let content = build_crash_dialog_content(&config, notification);
        sink(&content);
    })
}

#[cfg(test)]
mod tests;
