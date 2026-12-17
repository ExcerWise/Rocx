use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{AuthorIdentity, CommandId, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, ops::find_element_in_part, project_final_paragraph_text,
    write_zip_deterministic,
};
use rocx_versioning::{VersionStore, VersionStoreConfig};
use serde_json::{Value, json};

use crate::commands::{CommandOutcome, CommandRequest};
use crate::error::CommandError;
use crate::sandbox::PathSandbox;
use crate::session::{EditorSession, SessionConfig};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_ver_cmd_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn exec(
    session: &mut EditorSession,
    id: &str,
    params: Value,
) -> Result<CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(cmd(id), params))
}

fn build_pkg(body_text: &str, settings_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{body_text}</w:t></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0
}

#[test]
fn compare_and_version_commands_enforce_path_sandbox_and_round_trip() {
    let root = TempDirGuard::new("roundtrip");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    let versions_root = root.path().join("versions");
    fs::create_dir_all(&read_dir).unwrap();
    fs::create_dir_all(&write_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root))
            .expect("version store"),
    );
    let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox,
        version_store: Some(Arc::clone(&vstore)),
        author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
        date_override: Some("2026-11-22T12:00:00Z".to_owned()),
        ..SessionConfig::default()
    })
    .expect("session");

    assert_compare_sandbox_gates(&mut session, &read_dir, &write_dir, &outside_dir);
    let v1_id = assert_version_save_rename_pin_and_compare(&mut session, &write_dir);
    assert_version_restore_and_delete(&mut session, &v1_id, &write_dir, &outside_dir);
    assert_version_protection_and_unconfigured(&vstore);
}

fn assert_compare_sandbox_gates(
    session: &mut EditorSession,
    read_dir: &Path,
    write_dir: &Path,
    outside_dir: &Path,
) {
    let orig_path = read_dir.join("orig.docx");
    let rev_path = read_dir.join("rev.docx");
    let outside_doc = outside_dir.join("outside.docx");
    fs::write(&orig_path, build_pkg("Alpha one", "").to_bytes().unwrap()).unwrap();
    fs::write(&rev_path, build_pkg("Alpha two", "").to_bytes().unwrap()).unwrap();
    fs::write(&outside_doc, build_pkg("Secret", "").to_bytes().unwrap()).unwrap();

    let outside_read = exec(
        session,
        "compare.documents",
        json!({
            "originalPath": outside_doc.to_string_lossy(),
            "revisedPath": rev_path.to_string_lossy(),
        }),
    )
    .expect_err("outside originalPath must fail");
    assert!(matches!(outside_read, CommandError::SandboxViolation(_)));

    let outside_write = exec(
        session,
        "compare.documents",
        json!({
            "originalPath": orig_path.to_string_lossy(),
            "revisedPath": rev_path.to_string_lossy(),
            "outputPath": outside_dir.join("escape.docx").to_string_lossy(),
        }),
    )
    .expect_err("outside outputPath must fail");
    assert!(matches!(outside_write, CommandError::SandboxViolation(_)));

    let diff_out = write_dir.join("diff.docx");
    let cmp_ok = exec(
        session,
        "compare.documents",
        json!({
            "originalPath": orig_path.to_string_lossy(),
            "revisedPath": rev_path.to_string_lossy(),
            "outputPath": diff_out.to_string_lossy(),
        }),
    )
    .expect("compare inside sandbox");
    assert_eq!(cmp_ok.data["modifiedParagraphs"], 1);
    assert!(diff_out.exists());
    assert!(session.take_pending_compare_package().is_some());
}

fn assert_version_save_rename_pin_and_compare(
    session: &mut EditorSession,
    write_dir: &Path,
) -> String {
    exec(
        session,
        "file.saveAs",
        json!({ "path": write_dir.join("active.docx").to_string_lossy() }),
    )
    .expect("bind active path");
    exec(session, "edit.insertText", json!({ "text": "Version one" })).expect("insert v1");

    let saved_v1 = exec(
        session,
        "version.saveNamed",
        json!({ "label": "Milestone 1" }),
    )
    .expect("saveNamed");
    let v1_id = saved_v1.data["version"]["versionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(saved_v1.data["version"]["pinned"], true);

    let listed_1 = exec(session, "version.list", json!({})).expect("list 1");
    let list1_arr = listed_1.data["versions"].as_array().unwrap();
    assert_eq!(list1_arr.len(), 2);
    assert!(list1_arr.iter().any(|v| v["kind"] == "autoSave"));
    assert!(list1_arr.iter().any(|v| v["kind"] == "named"));

    let renamed = exec(
        session,
        "version.rename",
        json!({ "versionId": v1_id, "label": "Renamed 1" }),
    )
    .expect("rename");
    assert_eq!(renamed.data["version"]["label"], "Renamed 1");

    let unpinned = exec(
        session,
        "version.setPinned",
        json!({ "versionId": v1_id, "pinned": false }),
    )
    .expect("unpin");
    assert_eq!(unpinned.data["version"]["pinned"], false);

    exec(session, "edit.insertText", json!({ "text": " extra" })).expect("insert extra");
    let cmp_curr = exec(
        session,
        "version.compareWithCurrent",
        json!({ "versionId": v1_id }),
    )
    .expect("compareWithCurrent");
    assert_eq!(cmp_curr.data["modifiedParagraphs"], 1);
    assert!(session.take_pending_compare_package().is_some());
    v1_id
}

fn assert_version_restore_and_delete(
    session: &mut EditorSession,
    v1_id: &str,
    write_dir: &Path,
    outside_dir: &Path,
) {
    let escape_copy = exec(
        session,
        "version.restoreAsCopy",
        json!({
            "versionId": v1_id,
            "outputPath": outside_dir.join("copy_escape.docx").to_string_lossy(),
        }),
    )
    .expect_err("restoreAsCopy outside write_roots must fail");
    assert!(matches!(escape_copy, CommandError::SandboxViolation(_)));

    let copy_out = write_dir.join("restored_copy.docx");
    let copy_ok = exec(
        session,
        "version.restoreAsCopy",
        json!({
            "versionId": v1_id,
            "outputPath": copy_out.to_string_lossy(),
        }),
    )
    .expect("restoreAsCopy inside write_roots");
    assert!(copy_out.exists());
    assert!(copy_ok.data["byteLen"].as_u64().unwrap() > 0);
    assert!(session.take_pending_compare_package().is_some());

    let p0_before = session.store().body().index().paragraphs()[0];
    let p0_el_before = find_element_in_part(session.package().main_part(), p0_before).unwrap();
    assert_eq!(
        project_final_paragraph_text(p0_el_before),
        "Version one extra"
    );

    let pane = exec(session, "version.togglePane", json!({})).expect("togglePane");
    assert!(pane.snapshot.version_history_pane_open);

    let restored = exec(
        session,
        "version.restoreIntoCurrent",
        json!({ "versionId": v1_id }),
    )
    .expect("restoreIntoCurrent");
    assert_eq!(restored.data["safetySnapshot"]["kind"], "preRestore");
    let p0_after = session.store().body().index().paragraphs()[0];
    let p0_el_after = find_element_in_part(session.package().main_part(), p0_after).unwrap();
    assert_eq!(project_final_paragraph_text(p0_el_after), "Version one");

    let listed_after_restore = exec(session, "version.list", json!({})).expect("list 2");
    assert_eq!(
        listed_after_restore.data["versions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    exec(session, "version.delete", json!({ "versionId": v1_id })).expect("delete v1");
    let listed_after_del = exec(session, "version.list", json!({})).expect("list 3");
    assert_eq!(
        listed_after_del.data["versions"].as_array().unwrap().len(),
        2
    );
}

fn assert_version_protection_and_unconfigured(vstore: &Arc<VersionStore>) {
    let no_vs = EditorSession::new_blank(SessionConfig::default()).expect("no vs");
    assert_eq!(
        no_vs.can_execute(&cmd("version.list")).reason_key,
        Some("disabledReason.noVersionHistory")
    );

    let mut tc_session = EditorSession::from_package(
            build_pkg(
                "Protected",
                r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
            ),
            None,
            SessionConfig {
                version_store: Some(Arc::clone(vstore)),
                ..SessionConfig::default()
            },
        )
        .expect("tc session");
    assert_eq!(
        tc_session
            .can_execute(&cmd("version.restoreIntoCurrent"))
            .reason_key,
        Some("disabledReason.trackedOnly")
    );
    let tc_err = exec(
        &mut tc_session,
        "version.restoreIntoCurrent",
        json!({ "versionId": "v1" }),
    )
    .expect_err("TrackedChanges must block restoreIntoCurrent");
    assert_eq!(
        tc_err.disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );
}
