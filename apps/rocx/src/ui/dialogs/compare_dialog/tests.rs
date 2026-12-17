use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::{CommandError, EditorSession, PathSandbox, SessionConfig};
use rocx_contracts::{AuthorIdentity, ResourceLimits};
use rocx_i18n::{Locale, catalog};
use rocx_store::{OoxmlPackage, read_tracking_settings, serialize_ooxml_part};
use rocx_versioning::{MAX_VERSION_LABEL_BYTES, VersionStore, VersionStoreConfig};
use serde_json::json;

use super::{CompareDialogState, SaveNamedVersionDialogState};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rocx-cmp-dlg-{prefix}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn build_docx_bytes(text: &str) -> Vec<u8> {
    let mut s = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let cmd = rocx_commands::CommandRequest::new(
        rocx_contracts::CommandId::new("edit.insertText").expect("id"),
        json!({ "text": text }),
    );
    s.execute_command(cmd).expect("insert text");
    s.package().to_bytes().expect("serialize docx")
}

#[test]
fn compare_dialog_validates_paths_builds_command_and_enforces_sandbox() {
    let tmp = TempDirGuard::new("sandbox");
    let allowed = tmp.path().join("allowed");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&allowed).expect("allowed dir");
    fs::create_dir_all(&outside).expect("outside dir");

    let orig_path = allowed.join("original.docx");
    let rev_path = allowed.join("revised.docx");
    let outside_path = outside.join("secret.docx");
    fs::write(&orig_path, build_docx_bytes("Alpha one")).expect("write orig");
    fs::write(&rev_path, build_docx_bytes("Alpha two")).expect("write rev");
    fs::write(&outside_path, build_docx_bytes("Secret")).expect("write outside");

    let sandbox = PathSandbox::confined(vec![allowed.clone()], vec![allowed.clone()]);
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox,
        author: AuthorIdentity::new("Alice", Some("AL")).expect("author"),
        ..SessionConfig::default()
    })
    .expect("session");
    let cat = catalog(Locale::En);

    let mut dlg = CompareDialogState::from_session(&session);
    assert!(dlg.original_path.is_empty());
    assert_eq!(dlg.author, "Alice");
    assert!(
        dlg.build_command(cat).is_err(),
        "empty original must reject"
    );

    dlg.original_path = orig_path.to_string_lossy().into_owned();
    assert!(dlg.build_command(cat).is_err(), "empty revised must reject");

    dlg.revised_path = rev_path.to_string_lossy().into_owned();
    let req = dlg.build_command(cat).expect("valid compare command");
    assert_eq!(req.command.as_str(), "compare.documents");
    let outcome = session.execute_command(req).expect("execute compare");
    assert_eq!(outcome.data["identical"], json!(false));

    let redline = session
        .take_pending_compare_package()
        .expect("pending compare package");
    assert!(
        read_tracking_settings(&redline).track_revisions,
        "redline package must enable w:trackRevisions"
    );
    let bytes = redline.to_bytes().expect("redline bytes");
    let (reopened, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen redline");
    let doc_xml = serialize_ooxml_part(reopened.main_part()).expect("serialize main");
    assert!(!doc_xml.is_empty());

    dlg.revised_path = orig_path.to_string_lossy().into_owned();
    let same_req = dlg.build_command(cat).expect("identical compare command");
    let same_out = session
        .execute_command(same_req)
        .expect("execute identical");
    assert_eq!(same_out.data["identical"], json!(true));
    let _ = session.take_pending_compare_package();

    dlg.revised_path = outside_path.to_string_lossy().into_owned();
    let out_req = dlg.build_command(cat).expect("build command");
    let err = session
        .execute_command(out_req)
        .expect_err("out-of-root path must be refused");
    assert!(matches!(err, CommandError::SandboxViolation(_)));

    let mut bound = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![allowed.clone()], vec![allowed]),
        author: AuthorIdentity::new("Bob", None).expect("bob"),
        ..SessionConfig::default()
    })
    .expect("bound");
    let save_req = rocx_commands::CommandRequest::new(
        rocx_contracts::CommandId::new("file.saveAs").expect("id"),
        json!({ "path": orig_path.to_string_lossy() }),
    );
    bound.execute_command(save_req).expect("saveAs");
    let bound_dlg = CompareDialogState::from_session(&bound);
    assert!(!bound_dlg.original_path.is_empty());
    assert_eq!(bound_dlg.author, "Bob");
}

#[test]
fn save_named_version_dialog_validates_label_bounds_and_executes() {
    let tmp = TempDirGuard::new("save-named");
    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(
            tmp.path().join("versions"),
        ))
        .expect("vstore"),
    );
    let mut session = EditorSession::new_blank(SessionConfig {
        version_store: Some(vstore),
        author: AuthorIdentity::new("Reviewer", None).expect("author"),
        ..SessionConfig::default()
    })
    .expect("session");
    let cat = catalog(Locale::En);

    let empty_dlg = SaveNamedVersionDialogState {
        label: "   ".to_owned(),
        validation_error: None,
    };
    assert!(empty_dlg.build_command(cat).is_err());

    let ctrl_dlg = SaveNamedVersionDialogState {
        label: "bad\nlabel".to_owned(),
        validation_error: None,
    };
    assert!(ctrl_dlg.build_command(cat).is_err());

    let too_long = SaveNamedVersionDialogState {
        label: "a".repeat(MAX_VERSION_LABEL_BYTES + 1),
        validation_error: None,
    };
    assert!(too_long.build_command(cat).is_err());

    let valid = SaveNamedVersionDialogState {
        label: "Milestone 1".to_owned(),
        validation_error: None,
    };
    let req = valid.build_command(cat).expect("valid saveNamed request");
    assert_eq!(req.command.as_str(), "version.saveNamed");
    let outcome = session.execute_command(req).expect("execute saveNamed");
    assert_eq!(outcome.data["version"]["kind"], "named");
    assert_eq!(outcome.data["version"]["pinned"], true);
    assert_eq!(outcome.data["version"]["label"], "Milestone 1");
}

#[test]
fn compare_dialog_flags_and_blank_author_build_command_edges() {
    let cat = catalog(Locale::En);
    let dlg = CompareDialogState {
        original_path: "  orig.docx ".to_owned(),
        revised_path: " rev.docx ".to_owned(),
        author: "   ".to_owned(),
        compare_formatting: false,
        compare_tables: false,
        compare_headers_footers: false,
        compare_notes: false,
        validation_error: None,
        status_message: None,
    };
    let req = dlg.build_command(cat).expect("valid");
    assert!(req.params.get("author").is_none());
    assert_eq!(req.params["compareFormatting"], json!(false));
    assert_eq!(req.params["compareTables"], json!(false));
    assert_eq!(req.params["compareHeadersFooters"], json!(false));
    assert_eq!(req.params["compareNotes"], json!(false));
}
