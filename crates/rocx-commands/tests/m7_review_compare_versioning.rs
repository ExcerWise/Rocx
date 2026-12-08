#![forbid(unsafe_code)]

//! Milestone 7 end-to-end integration tests driving `HeadlessDocumentHost` and `ControlServer` /
//! `ControlClient` through tracked authoring, markup views, threaded comments, document
//! comparison, and Keep-Standard local version history.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rocx_commands::{
    CommandRequest, ControlClient, ControlServer, ControlServerConfig, DocumentHost,
    DocumentSelection, EditorSession, HeadlessDocumentHost, PathSandbox, QueuedDocumentHost,
    SessionConfig, execute_slot, slot_state,
};
use rocx_contracts::{AuthorIdentity, CommandId, MarkupViewMode, ResourceLimits};
use rocx_layout::CaretPosition;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoryScope, WML_NS, XmlNamespace,
    canonical_ooxml_fingerprint, ops::find_element_in_part, project_final_paragraph_text,
    read_tracking_settings, read_zip_bounded, semantic_digest, validate_package_invariants,
    write_zip_deterministic,
};
use rocx_versioning::{VersionStore, VersionStoreConfig};
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-m7-e2e-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create M7 e2e temp dir");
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

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn build_pkg(paragraphs: &[&str], settings_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let mut body = String::new();
    for para in paragraphs {
        body.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
        body.push_str(para);
        body.push_str("</w:t></w:r></w:p>");
    }
    let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body}</w:body></w:document>"#);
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
    .expect("deterministic zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse pkg")
        .0
}

fn run_with_control_client<F>(
    host: &mut HeadlessDocumentHost,
    profile_dir: &Path,
    instance_id: &str,
    client_fn: F,
) where
    F: FnOnce(&mut ControlClient) + Send,
{
    let (host_client, mut inbox) = QueuedDocumentHost::pair(32);
    let mut server = ControlServer::start_with_client(
        ControlServerConfig {
            bind_port: 0,
            profile_dir: profile_dir.to_path_buf(),
            instance_id: instance_id.to_owned(),
            auth_timeout: Duration::from_secs(5),
            ..ControlServerConfig::default()
        },
        host_client,
    )
    .expect("start ControlServer");
    let addr = server.local_addr();
    let done = AtomicBool::new(false);

    thread::scope(|scope| {
        let done_ref = &done;
        let handle = scope.spawn(move || {
            let mut client = ControlClient::connect_from_profile(addr, profile_dir, instance_id)
                .expect("connect ControlClient");
            client_fn(&mut client);
            done_ref.store(true, Ordering::Release);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "timed out pumping ControlServer");
            if inbox.drain_on_main_thread(host.session_mut()) == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        inbox.drain_on_main_thread(host.session_mut());
        handle.join().expect("ControlClient thread joined");
    });

    server.stop();
}

fn client_exec(client: &mut ControlClient, id: &str, params: Value) -> Value {
    client
        .execute(CommandRequest::new(cmd(id), params))
        .unwrap_or_else(|err| panic!("ControlClient `{id}` failed: {err}"))
        .data
}

fn assert_keep_standard_docx(path: &Path) -> OoxmlPackage {
    let bytes = fs::read(path).expect("read .docx from disk");
    let zip = read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).expect("read bounded zip");
    assert!(
        !zip.entries.iter().any(|e| {
            let low = e.key.to_ascii_lowercase();
            low.contains("version") || low.contains("customxml")
        }),
        "Keep-Standard violation in {}: {:?}",
        path.display(),
        zip.entries.iter().map(|e| &e.key).collect::<Vec<_>>()
    );
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen .docx bytes");
    validate_package_invariants(&pkg).expect("reopened .docx invariants pass");
    pkg
}

fn main_paragraph_text(session: &EditorSession, idx: usize) -> String {
    let para_id = session.store().body().index().paragraphs()[idx];
    let elem = find_element_in_part(session.package().main_part(), para_id).expect("para present");
    project_final_paragraph_text(elem)
}

type ParaSig = (String, Vec<String>, Vec<(String, Vec<String>)>);

fn prop_tokens(container: Option<&OoxmlElement>) -> Vec<String> {
    let Some(cont) = container else {
        return Vec::new();
    };
    let mut tokens = Vec::new();
    for child in &cont.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(
                ce.local_name.as_ref(),
                "sectPr" | "pPrChange" | "rPrChange" | "rsid" | "rsids" | "ins" | "del"
            )
        {
            continue;
        }
        let mut attrs: Vec<String> = ce
            .attributes
            .iter()
            .filter(|a| !(a.namespace == XmlNamespace::Wml && a.local_name.starts_with("rsid")))
            .map(|a| format!("{}={}", a.local_name, a.value))
            .collect();
        attrs.sort();
        let sub = prop_tokens(Some(ce));
        tokens.push(format!(
            "{}({}):[{}]",
            ce.local_name,
            attrs.join(","),
            sub.join(",")
        ));
    }
    tokens.sort();
    tokens
}

fn run_plain_text(run: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        match ce.kind {
            NodeKind::Text => {
                for tc in &ce.children {
                    if let Some(t) = tc.as_text() {
                        out.push_str(&t.value);
                    }
                }
            }
            NodeKind::Tab => out.push('\t'),
            NodeKind::HardBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

fn body_paragraph_signatures(pkg: &OoxmlPackage) -> Vec<ParaSig> {
    let mut out = Vec::new();
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return out;
    };
    for child in &body.children {
        let Some(para) = child.as_element().filter(|e| e.kind == NodeKind::Paragraph) else {
            continue;
        };
        let text = project_final_paragraph_text(para);
        let ppr = para
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ParagraphProperties)
            .map(std::sync::Arc::as_ref);
        let p_tokens = prop_tokens(ppr);
        let mut runs: Vec<(String, Vec<String>)> = Vec::new();
        for rc in &para.children {
            let Some(run) = rc.as_element().filter(|e| e.kind == NodeKind::Run) else {
                continue;
            };
            let rpr = run
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::RunProperties)
                .map(std::sync::Arc::as_ref);
            let r_tokens = prop_tokens(rpr);
            let r_text = run_plain_text(run);
            if !r_text.is_empty() {
                if let Some((last_text, last_fmt)) = runs.last_mut()
                    && *last_fmt == r_tokens
                {
                    last_text.push_str(&r_text);
                } else {
                    runs.push((r_text, r_tokens));
                }
            }
        }
        out.push((text, p_tokens, runs));
    }
    out
}

fn author_tracked_changes_and_verify_modes(
    host: &mut HeadlessDocumentHost,
    profile_dir: &Path,
) -> (Vec<u8>, String, String) {
    let p0 = host.session().store().body().index().paragraphs()[0];
    let part_id = host.session().package().main_part_id().clone();
    let end_u16 = u32::try_from("Alpha baseline paragraph.".encode_utf16().count()).unwrap();

    // Enable Track Changes via slot and execute tracked insertion + bold + cross-author replace.
    assert!(!slot_state(host.session(), "review.track_changes").active);
    execute_slot(host.session_mut(), "review.track_changes", None).expect("toggle track on");
    assert!(slot_state(host.session(), "review.track_changes").active);

    host.session_mut()
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: end_u16,
            },
        ))
        .unwrap();
    host.execute(CommandRequest::new(
        cmd("edit.insertText"),
        json!({ "text": " added" }),
    ))
    .expect("tracked insert");

    host.session_mut()
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    host.execute(CommandRequest::new(
        cmd("text.bold"),
        json!({ "value": true }),
    ))
    .expect("tracked bold");

    host.session_mut()
        .set_author(AuthorIdentity::new("Bob", Some("B")).unwrap());
    run_with_control_client(host, profile_dir, "m7-s1-modes", |client| {
        client_exec(
            client,
            "doc.replace",
            json!({ "query": "baseline", "replacement": "revised" }),
        );
        for (mode_str, expected_mode) in [
            ("allMarkup", MarkupViewMode::AllMarkup),
            ("simpleMarkup", MarkupViewMode::SimpleMarkup),
            ("noMarkup", MarkupViewMode::NoMarkup),
            ("original", MarkupViewMode::Original),
        ] {
            client_exec(client, "review.setMarkupMode", json!({ "mode": mode_str }));
            let snap = client.snapshot().expect("snapshot");
            assert_eq!(snap.markup_mode, expected_mode);
        }
        client_exec(
            client,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        );
    });

    let p0_elem = find_element_in_part(host.session().package().main_part(), p0).unwrap();
    let all_text = host.session().project_paragraph_text(p0_elem);
    assert!(
        all_text.contains("baseline") && all_text.contains("revised") && all_text.contains("added")
    );

    execute_slot(
        host.session_mut(),
        "review.markup_mode",
        Some(json!("original")),
    )
    .unwrap();
    let p0_elem_orig = find_element_in_part(host.session().package().main_part(), p0).unwrap();
    assert_eq!(
        host.session().project_paragraph_text(p0_elem_orig),
        "Alpha baseline paragraph."
    );

    execute_slot(
        host.session_mut(),
        "review.markup_mode",
        Some(json!("noMarkup")),
    )
    .unwrap();
    let p0_elem_no = find_element_in_part(host.session().package().main_part(), p0).unwrap();
    assert_eq!(
        host.session().project_paragraph_text(p0_elem_no),
        "Alpha revised paragraph. added"
    );
    host.session_mut()
        .ensure_layout()
        .expect("layout in NoMarkup");

    let mut c1_id = String::new();
    let mut c2_id = String::new();
    run_with_control_client(host, profile_dir, "m7-s1-comments", |client| {
        let c1 = client_exec(client, "comment.create", json!({ "text": "Root note" }));
        c1_id = c1["commentId"].as_str().unwrap().to_owned();
        client_exec(
            client,
            "comment.reply",
            json!({ "parentCommentId": c1_id, "text": "Reply note" }),
        );
        client_exec(
            client,
            "comment.edit",
            json!({ "commentId": c1_id, "text": "Edited root note" }),
        );
        client_exec(client, "comment.resolve", json!({ "commentId": c1_id }));
        let threads = client_exec(client, "comment.listThreads", json!({}));
        assert_eq!(threads["threads"][0]["done"], true);
        assert_eq!(threads["threads"][0]["root"]["text"], "Edited root note");
        assert_eq!(
            threads["threads"][0]["replies"].as_array().unwrap().len(),
            1
        );
        client_exec(client, "comment.reopen", json!({ "commentId": c1_id }));

        let c2 = client_exec(client, "comment.create", json!({ "text": "Second note" }));
        c2_id = c2["commentId"].as_str().unwrap().to_owned();
        client_exec(client, "comment.next", json!({}));
        client_exec(client, "comment.prev", json!({}));
        let pane = client_exec(client, "comment.togglePane", json!({}));
        assert_eq!(pane["open"], true);
    });

    assert!(slot_state(host.session(), "comment.show_pane").active);
    let tracked_bytes = host.session().package().to_bytes().unwrap();
    (tracked_bytes, c1_id, c2_id)
}

#[test]
fn m7_e2e_tracked_authoring_markup_modes_comments_and_accept_reject_d9_parity() {
    let root = TempDirGuard::new("s1");
    let workspace = root.path().join("ws");
    let profile_dir = root.path().join("profile");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&profile_dir).unwrap();

    let orig_pkg = build_pkg(&["Alpha baseline paragraph."], "");
    let orig_sigs = body_paragraph_signatures(&orig_pkg);
    let sandbox = PathSandbox::confined(vec![workspace.clone()], vec![workspace.clone()]);
    let session = EditorSession::from_package(
        orig_pkg,
        None,
        SessionConfig {
            sandbox: sandbox.clone(),
            author: AuthorIdentity::new("Alice", Some("A")).unwrap(),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        },
    )
    .unwrap();
    let mut host = HeadlessDocumentHost::new(session);

    let (tracked_bytes, c1_id, c2_id) =
        author_tracked_changes_and_verify_modes(&mut host, &profile_dir);

    // Delete comments first on Reject All path and verify Reject All == original baseline D9.
    let rejected_path = workspace.join("rejected.docx");
    run_with_control_client(&mut host, &profile_dir, "m7-s1-reject", |client| {
        client_exec(client, "comment.delete", json!({ "commentId": c2_id }));
        client_exec(client, "comment.delete", json!({ "commentId": c1_id }));
        let left = client_exec(client, "comment.listThreads", json!({}));
        assert!(left["threads"].as_array().unwrap().is_empty());

        client_exec(client, "review.rejectAll", json!({}));
        let rem = client_exec(client, "review.listChanges", json!({}));
        assert!(rem["changes"].as_array().unwrap().is_empty());
        client_exec(
            client,
            "file.saveAs",
            json!({ "path": rejected_path.to_string_lossy() }),
        );
    });
    assert_eq!(
        body_paragraph_signatures(host.session().package()),
        orig_sigs
    );
    let reopened_rej = assert_keep_standard_docx(&rejected_path);
    assert_eq!(
        canonical_ooxml_fingerprint(host.session().package().main_part()),
        canonical_ooxml_fingerprint(reopened_rej.main_part())
    );
    assert_eq!(
        semantic_digest(host.session().package()),
        semantic_digest(&reopened_rej)
    );
    assert_eq!(body_paragraph_signatures(&reopened_rej), orig_sigs);

    // Accept All on second HeadlessDocumentHost loaded from tracked bytes -> save/reopen D9 parity.
    let (tracked_pkg, _) =
        OoxmlPackage::from_bytes(&tracked_bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut accept_host = HeadlessDocumentHost::new(
        EditorSession::from_package(
            tracked_pkg,
            None,
            SessionConfig {
                sandbox,
                ..SessionConfig::default()
            },
        )
        .unwrap(),
    );
    let accepted_path = workspace.join("accepted.docx");
    run_with_control_client(&mut accept_host, &profile_dir, "m7-s1-accept", |client| {
        client_exec(client, "comment.delete", json!({ "commentId": c2_id }));
        client_exec(client, "comment.delete", json!({ "commentId": c1_id }));
        client_exec(client, "review.acceptAll", json!({}));
        let rem = client_exec(client, "review.listChanges", json!({}));
        assert!(rem["changes"].as_array().unwrap().is_empty());
        client_exec(
            client,
            "file.saveAs",
            json!({ "path": accepted_path.to_string_lossy() }),
        );
    });
    assert_eq!(
        main_paragraph_text(accept_host.session(), 0),
        "Alpha revised paragraph. added"
    );
    let reopened_acc = assert_keep_standard_docx(&accepted_path);
    assert_eq!(
        canonical_ooxml_fingerprint(accept_host.session().package().main_part()),
        canonical_ooxml_fingerprint(reopened_acc.main_part())
    );
    assert_eq!(
        semantic_digest(accept_host.session().package()),
        semantic_digest(&reopened_acc)
    );
}

#[test]
fn m7_e2e_compare_documents_redline_accept_all_revised_reject_all_original() {
    let root = TempDirGuard::new("s2-compare");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let profile_dir = root.path().join("profile");
    fs::create_dir_all(&read_dir).unwrap();
    fs::create_dir_all(&write_dir).unwrap();
    fs::create_dir_all(&profile_dir).unwrap();

    let orig_pkg = build_pkg(
        &[
            "First stable sentence.",
            "Shared second sentence.",
            "Removed paragraph.",
        ],
        "",
    );
    let rev_pkg = build_pkg(
        &[
            "First updated sentence.",
            "Shared second sentence.",
            "Inserted paragraph.",
        ],
        "",
    );
    let orig_sigs = body_paragraph_signatures(&orig_pkg);
    let rev_sigs = body_paragraph_signatures(&rev_pkg);

    let orig_path = read_dir.join("original.docx");
    let rev_path = read_dir.join("revised.docx");
    let redline_path = write_dir.join("redline.docx");
    fs::write(&orig_path, orig_pkg.to_bytes().unwrap()).unwrap();
    fs::write(&rev_path, rev_pkg.to_bytes().unwrap()).unwrap();

    let sandbox = PathSandbox::confined(vec![read_dir, write_dir.clone()], vec![write_dir.clone()]);
    let mut host = HeadlessDocumentHost::new(
        EditorSession::new_blank(SessionConfig {
            sandbox: sandbox.clone(),
            author: AuthorIdentity::new("Comparator", Some("CM")).unwrap(),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        })
        .unwrap(),
    );

    run_with_control_client(&mut host, &profile_dir, "m7-s2-cmp", |client| {
        let stats = client_exec(
            client,
            "compare.documents",
            json!({
                "originalPath": orig_path.to_string_lossy(),
                "revisedPath": rev_path.to_string_lossy(),
                "outputPath": redline_path.to_string_lossy(),
            }),
        );
        assert_eq!(stats["identical"], false);
        assert!(stats["modifiedParagraphs"].as_u64().unwrap() >= 1);
    });
    assert!(host.session_mut().take_pending_compare_package().is_some());

    let redline_pkg = assert_keep_standard_docx(&redline_path);
    assert!(read_tracking_settings(&redline_pkg).track_revisions);

    // Accept All on redline == revised.
    let mut acc_host = HeadlessDocumentHost::new(
        EditorSession::from_package(
            redline_pkg.clone(),
            None,
            SessionConfig {
                sandbox: sandbox.clone(),
                ..SessionConfig::default()
            },
        )
        .unwrap(),
    );
    let acc_out = write_dir.join("redline_accepted.docx");
    run_with_control_client(&mut acc_host, &profile_dir, "m7-s2-acc", |client| {
        client_exec(client, "review.acceptAll", json!({}));
        client_exec(
            client,
            "file.saveAs",
            json!({ "path": acc_out.to_string_lossy() }),
        );
    });
    assert_eq!(
        body_paragraph_signatures(acc_host.session().package()),
        rev_sigs
    );
    let reopened_acc = assert_keep_standard_docx(&acc_out);
    assert_eq!(
        canonical_ooxml_fingerprint(acc_host.session().package().main_part()),
        canonical_ooxml_fingerprint(reopened_acc.main_part())
    );
    assert_eq!(
        semantic_digest(acc_host.session().package()),
        semantic_digest(&reopened_acc)
    );
    assert_eq!(body_paragraph_signatures(&reopened_acc), rev_sigs);

    // Reject All on redline == original.
    let mut rej_host = HeadlessDocumentHost::new(
        EditorSession::from_package(
            redline_pkg,
            None,
            SessionConfig {
                sandbox,
                ..SessionConfig::default()
            },
        )
        .unwrap(),
    );
    let rej_out = write_dir.join("redline_rejected.docx");
    run_with_control_client(&mut rej_host, &profile_dir, "m7-s2-rej", |client| {
        client_exec(client, "review.rejectAll", json!({}));
        client_exec(
            client,
            "file.saveAs",
            json!({ "path": rej_out.to_string_lossy() }),
        );
    });
    assert_eq!(
        body_paragraph_signatures(rej_host.session().package()),
        orig_sigs
    );
    let reopened_rej = assert_keep_standard_docx(&rej_out);
    assert_eq!(
        canonical_ooxml_fingerprint(rej_host.session().package().main_part()),
        canonical_ooxml_fingerprint(reopened_rej.main_part())
    );
    assert_eq!(
        semantic_digest(rej_host.session().package()),
        semantic_digest(&reopened_rej)
    );
    assert_eq!(body_paragraph_signatures(&reopened_rej), orig_sigs);
}

#[test]
fn m7_e2e_local_version_history_lifecycle_keeps_docx_100_percent_standard() {
    let root = TempDirGuard::new("s3-versioning");
    let workspace = root.path().join("ws");
    let versions_root = root.path().join("versions");
    let profile_dir = root.path().join("profile");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&profile_dir).unwrap();

    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root))
            .expect("create VersionStore"),
    );
    let doc_path = workspace.join("contract.docx");
    let sandbox = PathSandbox::confined(vec![workspace.clone()], vec![workspace]);
    let mut host = HeadlessDocumentHost::new(
        EditorSession::new_blank(SessionConfig {
            sandbox,
            version_store: Some(vstore),
            author: AuthorIdentity::new("Alice", Some("A")).unwrap(),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        })
        .unwrap(),
    );

    host.execute(CommandRequest::new(
        cmd("edit.insertText"),
        json!({ "text": "Clause A" }),
    ))
    .expect("seed clause A");
    host.session_mut()
        .save_to_path(&doc_path)
        .expect("initial save_to_path records auto-save");
    assert_keep_standard_docx(&doc_path);

    let mut named_id = String::new();
    let mut pre_restore_id = String::new();

    run_with_control_client(&mut host, &profile_dir, "m7-s3-ver", |client| {
        let saved = client_exec(
            client,
            "version.saveNamed",
            json!({ "label": "Signed Draft" }),
        );
        assert_eq!(saved["version"]["kind"], "named");
        assert_eq!(saved["version"]["pinned"], true);
        named_id = saved["version"]["versionId"].as_str().unwrap().to_owned();

        client_exec(
            client,
            "edit.insertText",
            json!({ "text": " + Amendment B" }),
        );
        client_exec(client, "file.save", json!({}));

        let cmp = client_exec(
            client,
            "version.compareWithCurrent",
            json!({ "versionId": named_id }),
        );
        assert_eq!(cmp["identical"], false);
        assert_eq!(cmp["modifiedParagraphs"], 1);
    });

    assert_eq!(
        main_paragraph_text(host.session(), 0),
        "Clause A + Amendment B"
    );
    let post_amend_digest = semantic_digest(host.session().package());
    assert!(host.session_mut().take_pending_compare_package().is_some());
    assert_keep_standard_docx(&doc_path);

    // Restore Named Version into Current -> creates PreRestore safety snapshot -> save stays standard.
    run_with_control_client(&mut host, &profile_dir, "m7-s3-restore", |client| {
        let restored = client_exec(
            client,
            "version.restoreIntoCurrent",
            json!({ "versionId": named_id }),
        );
        assert_eq!(restored["safetySnapshot"]["kind"], "preRestore");
        pre_restore_id = restored["safetySnapshot"]["versionId"]
            .as_str()
            .unwrap()
            .to_owned();
        client_exec(client, "file.save", json!({}));
    });
    assert_eq!(main_paragraph_text(host.session(), 0), "Clause A");
    assert_keep_standard_docx(&doc_path);

    // Restore BACK via PreRestore snapshot -> returns to "Clause A + Amendment B" cleanly.
    run_with_control_client(&mut host, &profile_dir, "m7-s3-prerestore", |client| {
        client_exec(
            client,
            "version.restoreIntoCurrent",
            json!({ "versionId": pre_restore_id }),
        );
        client_exec(client, "file.save", json!({}));
    });
    assert_eq!(
        main_paragraph_text(host.session(), 0),
        "Clause A + Amendment B"
    );
    assert_eq!(semantic_digest(host.session().package()), post_amend_digest);
    let reopened_final = assert_keep_standard_docx(&doc_path);
    assert_eq!(semantic_digest(&reopened_final), post_amend_digest);
}
