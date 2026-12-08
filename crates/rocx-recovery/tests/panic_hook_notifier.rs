#![forbid(unsafe_code)]

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rocx_recovery::{
    CrashNotification, CrashReporterConfig, install_panic_hook_with_notifier,
    with_suppressed_crash_notice,
};

static NOTIFIER_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct NotifierTempDir(PathBuf);

impl NotifierTempDir {
    fn new(tag: &str) -> Self {
        let seq = NOTIFIER_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "rocx-panic-notifier-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
}

impl Drop for NotifierTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn list_crash_files(crash_dir: &std::path::Path) -> Vec<PathBuf> {
    fs::read_dir(crash_dir)
        .expect("read crash_dir")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("crash-") && name.ends_with(".json"))
        })
        .collect()
}

#[test]
fn panic_hook_writes_reports_for_all_panics_and_notifies_once_outside_suppressed_scope() {
    let tmp = NotifierTempDir::new("hook");
    let crash_dir = tmp.0.join("crashes");
    let captured: Arc<Mutex<Vec<CrashNotification>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_cb = Arc::clone(&captured);

    install_panic_hook_with_notifier(
        CrashReporterConfig {
            crash_dir: crash_dir.clone(),
            app_name: "rocx-test".to_owned(),
            app_version: "0.1.0".to_owned(),
        },
        Some(Arc::new(move |note| {
            captured_cb.lock().expect("lock").push(note.clone());
        })),
    );

    // 1. Caught transaction panic inside `with_suppressed_crash_notice`: writes JSON, no popup.
    let res_suppressed = with_suppressed_crash_notice(|| {
        catch_unwind(AssertUnwindSafe(|| {
            panic!("recoverable transaction panic");
        }))
    });
    assert!(res_suppressed.is_err());
    assert_eq!(list_crash_files(&crash_dir).len(), 1);
    assert_eq!(captured.lock().expect("lock").len(), 0);

    // 2. Unhandled panic outside suppressed scope: writes JSON and notifies once.
    let res_first = catch_unwind(AssertUnwindSafe(|| {
        panic!(r"unhandled crash for alice@example.com at C:\Users\Alice\doc.docx");
    }));
    assert!(res_first.is_err());
    assert_eq!(list_crash_files(&crash_dir).len(), 2);

    {
        let notes = captured.lock().expect("lock");
        assert_eq!(notes.len(), 1);
        let report_path = notes[0]
            .report_path
            .as_ref()
            .expect("report_path should be populated");
        assert!(report_path.is_file());
        assert!(!notes[0].message.contains("alice@example.com"));
        assert!(!notes[0].message.contains("Alice"));
    }

    // 3. Follow-up panic (e.g., `panic_cannot_unwind`): writes JSON, does not notify twice.
    let res_second = catch_unwind(AssertUnwindSafe(|| {
        panic!("panic in a function that cannot unwind");
    }));
    assert!(res_second.is_err());
    assert_eq!(list_crash_files(&crash_dir).len(), 3);
    assert_eq!(captured.lock().expect("lock").len(), 1);
}
