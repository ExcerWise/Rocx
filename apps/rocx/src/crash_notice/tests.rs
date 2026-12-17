use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rocx_recovery::CrashNotification;

use crate::cli::CliArgs;

use super::{
    CrashDialogContent, DesktopCrashNoticeConfig, MAX_PANIC_SUMMARY_CHARS,
    build_crash_dialog_content, build_desktop_crash_notifier_with_sink,
    should_show_crash_dialog_with_env,
};

fn base_config(autorecover_enabled: bool) -> DesktopCrashNoticeConfig {
    DesktopCrashNoticeConfig {
        edition_display_name: "Rocx".to_owned(),
        recovery_dir: PathBuf::from(r"C:\Users\andreas\AppData\Roaming\Rocx\recovery"),
        autorecover_enabled,
        autorecover_interval_secs: 10,
        show_native_dialog: true,
    }
}

fn base_notification(
    report_path: Option<PathBuf>,
    write_error: Option<&str>,
    message: &str,
) -> CrashNotification {
    CrashNotification {
        app_name: "rocx".to_owned(),
        app_version: "0.1.0".to_owned(),
        crash_dir: PathBuf::from(r"C:\Users\andreas\AppData\Roaming\Rocx\crashes"),
        report_path,
        write_error: write_error.map(str::to_owned),
        message: message.to_owned(),
        location: Some("apps/rocx/src/ui/dialogs/mod.rs:778:22".to_owned()),
        timestamp_utc: "2026-12-02T14:46:59Z".to_owned(),
    }
}

#[test]
fn should_show_crash_dialog_respects_automation_flags_and_env() {
    let interactive = CliArgs::default();
    assert!(should_show_crash_dialog_with_env(&interactive, |_| None));
    assert!(should_show_crash_dialog_with_env(&interactive, |k| {
        (k == "ROCX_NO_CRASH_DIALOG").then(|| OsString::from("0"))
    }));
    assert!(should_show_crash_dialog_with_env(&interactive, |k| {
        (k == "CI").then(|| OsString::from("false"))
    }));

    assert!(!should_show_crash_dialog_with_env(&interactive, |k| {
        (k == "ROCX_NO_CRASH_DIALOG").then(|| OsString::from("1"))
    }));
    assert!(!should_show_crash_dialog_with_env(&interactive, |k| {
        (k == "CI").then(|| OsString::from("true"))
    }));

    let headless = CliArgs {
        headless_probe: true,
        ..CliArgs::default()
    };
    assert!(!should_show_crash_dialog_with_env(&headless, |_| None));

    let smoke = CliArgs {
        smoke_exit_ms: Some(250),
        ..CliArgs::default()
    };
    assert!(!should_show_crash_dialog_with_env(&smoke, |_| None));

    let controlled = CliArgs {
        control_port: Some(4123),
        ..CliArgs::default()
    };
    assert!(!should_show_crash_dialog_with_env(&controlled, |_| None));
}

#[test]
fn build_crash_dialog_content_includes_log_path_and_autorecover_instructions() {
    let log_path = PathBuf::from(
        r"C:\Users\andreas\AppData\Roaming\Rocx\crashes\crash-0001796222819-47864-0.json",
    );
    let content = build_crash_dialog_content(
        &base_config(true),
        &base_notification(Some(log_path.clone()), None, "double lease"),
    );

    assert_eq!(content.title, "Rocx — Unexpected Error");
    assert!(content.body.contains("Details: double lease"));
    assert!(content.body.contains(&log_path.display().to_string()));
    assert!(content.body.contains("scrubbed"));
    assert!(content.body.contains("every 10 seconds"));
    assert!(content.body.contains("Document Recovery"));
    assert!(content.body.contains("Restore Recovered Document"));
    assert!(
        content
            .body
            .contains(r"C:\Users\andreas\AppData\Roaming\Rocx\recovery")
    );
}

#[test]
fn build_crash_dialog_content_handles_write_failure_disabled_autorecover_and_long_messages() {
    let long_msg = format!(
        "line1\n\t{}\nline3",
        "ä".repeat(MAX_PANIC_SUMMARY_CHARS + 20)
    );
    let content = build_crash_dialog_content(
        &base_config(false),
        &base_notification(None, Some("disk full"), &long_msg),
    );

    assert!(content.body.contains("Details: line1 "));
    assert!(content.body.contains("..."));
    assert!(content.body.contains("could not be written"));
    assert!(content.body.contains("Reason: disk full"));
    assert!(
        content
            .body
            .contains(r"C:\Users\andreas\AppData\Roaming\Rocx\crashes")
    );
    assert!(content.body.contains("AutoRecover was disabled"));
    assert!(
        content
            .body
            .contains(r"C:\Users\andreas\AppData\Roaming\Rocx\recovery")
    );

    let empty_msg_content =
        build_crash_dialog_content(&base_config(true), &base_notification(None, None, "   \n"));
    assert!(!empty_msg_content.body.contains("Details:"));
}

#[test]
fn build_desktop_crash_notifier_with_sink_forwards_formatted_content() {
    let received: Arc<Mutex<Vec<CrashDialogContent>>> = Arc::new(Mutex::new(Vec::new()));
    let received_cb = Arc::clone(&received);
    let notifier = build_desktop_crash_notifier_with_sink(
        base_config(true),
        Arc::new(move |content| {
            received_cb.lock().expect("lock").push(content.clone());
        }),
    );

    let note = base_notification(
        Some(PathBuf::from(r"C:\crashes\crash-1.json")),
        None,
        "boom",
    );
    notifier(&note);

    let items = received.lock().expect("lock");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Rocx — Unexpected Error");
    assert!(items[0].body.contains(r"C:\crashes\crash-1.json"));
}
