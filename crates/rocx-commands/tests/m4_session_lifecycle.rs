#![forbid(unsafe_code)]

//! Milestone 4 full end-to-end session lifecycle integration test covering templates,
//! UTF-16 emoji & IME composition, formatting/tables/styles, ProofEngine spellcheck,
//! Word HTML/OOXML clipboard, find/replace single-step undo, word count, AutoRecover,
//! lossy `.md`/`.pdf` Save As enforcement, live ChromeMode/Locale/RTL switching, and
//! authenticated loopback `ControlServer` replay rejection.

use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rocx_commands::{
    ChromeMode, CommandError, CommandOutcome, CommandRequest, ControlClient, ControlServer,
    ControlServerConfig, DocumentSelection, EditorSession, PathSandbox, QueuedDocumentHost,
    SessionConfig, slot_descriptor, slot_state,
};
use rocx_contracts::{CommandId, NodeId};
use rocx_i18n::{Locale, TextDirection, catalog};
use rocx_layout::CaretPosition;
use rocx_recovery::{DocumentId, RecoveryConfig, RecoveryStore, RecoveryWorker};
use rocx_store::{
    OoxmlProperty, StoryScope, StyleDefinition, StyleKind, StyleOp, TransactionOptions, TreeDocOp,
    TreePackageStore, canonical_ooxml_hash, embedded_default_normal_dotx, get_style,
    ops::find_element_in_part, project_final_paragraph_text, validate_package_invariants,
};
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-m4-lifecycle-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create lifecycle temp dir");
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

fn exec(
    session: &mut EditorSession,
    id: &str,
    params: Value,
) -> Result<CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(cmd(id), params))
}

fn para_text(session: &EditorSession, para_id: NodeId) -> String {
    let elem = find_element_in_part(session.package().main_part(), para_id)
        .expect("target paragraph must exist");
    project_final_paragraph_text(elem)
}

fn create_brand_dotx(path: &Path) {
    let mut tpl = TreePackageStore::new(embedded_default_normal_dotx());
    let mut style = StyleDefinition::new(StyleKind::Paragraph, "TemplateBanner", "Template Banner");
    style.based_on = Some("Normal".to_owned());
    tpl.apply_style_op(StyleOp::CreateStyle(style))
        .expect("create TemplateBanner style in .dotx");
    let bytes = tpl.package().to_bytes().expect("serialize .dotx template");
    fs::write(path, bytes).expect("write .dotx template");
}

fn step_open_template_edit_emoji_and_ime(session: &mut EditorSession, dotx_path: &Path) -> NodeId {
    let open_tpl = exec(
        session,
        "file.newFromTemplate",
        json!({ "path": dotx_path.to_string_lossy() }),
    )
    .expect("open .dotx template");
    assert!(open_tpl.changed);
    assert!(get_style(session.package(), "TemplateBanner").is_some());
    assert!(!session.lifecycle().lossy_source);
    assert!(session.lifecycle().source_path.is_none());
    assert!(session.requires_save_as());

    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    // Insert misspelling + surrogate-pair emoji ("Helo" = 0..4, " " = 4..5, "🚀" = 5..7, " world" = 7..13).
    exec(
        session,
        "edit.insertText",
        json!({ "text": "Helo 🚀 world" }),
    )
    .expect("insert emoji text");
    assert_eq!(para_text(session, p0), "Helo 🚀 world");

    // Place caret immediately after 2-unit UTF-16 surrogate emoji and insert cleanly.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 7,
            },
        ))
        .expect("set caret after emoji");
    exec(session, "edit.insertText", json!({ "text": " fast" }))
        .expect("insert after emoji boundary");
    assert_eq!(para_text(session, p0), "Helo 🚀 fast world");

    // Move caret to paragraph end and exercise IME commit + IME cancel.
    let end_u16 = u32::try_from("Helo 🚀 fast world".encode_utf16().count()).expect("fits u32");
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: end_u16,
            },
        ))
        .expect("move caret to paragraph end");

    exec(session, "ime.start", json!({})).expect("ime start commit");
    exec(session, "ime.update", json!({ "text": " 日本" })).expect("ime update commit");
    exec(session, "ime.commit", json!({ "text": " 日本語" })).expect("ime commit");

    exec(session, "ime.start", json!({})).expect("ime start cancel");
    exec(session, "ime.update", json!({ "text": " dropped_preedit" })).expect("ime update cancel");
    exec(session, "ime.cancel", json!({})).expect("ime cancel");

    assert_eq!(para_text(session, p0), "Helo 🚀 fast world 日本語");
    p0
}

fn step_format_list_table_and_styles(session: &mut EditorSession, p0: NodeId) -> NodeId {
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 8,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 12,
                },
            )
            .expect("valid range selection"),
        )
        .expect("select range on p0");

    exec(session, "text.bold", json!({})).expect("bold");
    assert!(session.can_execute(&cmd("text.bold")).active);
    exec(session, "text.italic", json!({})).expect("italic");
    exec(session, "text.color", json!({ "color": "C00000" })).expect("color");
    exec(session, "paragraph.align", json!({ "align": "center" })).expect("align center");
    exec(session, "paragraph.listToggle", json!({ "kind": "bullet" })).expect("toggle bullet list");

    let end_u16 = u32::try_from(para_text(session, p0).encode_utf16().count()).expect("fits u32");
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: end_u16,
            },
        ))
        .expect("caret to end of p0");
    exec(session, "edit.splitParagraph", json!({})).expect("split paragraph");
    let p1 = session.ordered_selection().start.paragraph_id;
    assert_ne!(p1, p0);

    // Insert 2x3 table after p1 and merge the first two cells.
    let tbl_out = exec(
        session,
        "table.insert",
        json!({ "rows": 2, "cols": 3, "insertAfter": true }),
    )
    .expect("insert table");
    let table_id = tbl_out.data["tableId"].as_u64().expect("tableId");
    let cell_ids: Vec<u64> = tbl_out.data["cellIds"]
        .as_array()
        .expect("cellIds")
        .iter()
        .map(|v| v.as_u64().expect("cell id u64"))
        .collect();
    assert_eq!(cell_ids.len(), 6);
    exec(
        session,
        "table.mergeCells",
        json!({ "tableId": table_id, "cellIds": [cell_ids[0], cell_ids[1]] }),
    )
    .expect("merge first two table cells");

    // Create custom style via style.create and apply it to p1.
    exec(
        session,
        "style.create",
        json!({
            "styleId": "ExecutiveNote",
            "name": "Executive Note",
            "kind": "paragraph",
            "basedOn": "Normal",
            "rPr": [{ "local_name": "b", "attributes": {} }]
        }),
    )
    .expect("create ExecutiveNote style");
    let style_get = exec(session, "style.get", json!({ "styleId": "ExecutiveNote" }))
        .expect("get ExecutiveNote style");
    assert_eq!(style_get.data["style"]["name"], "Executive Note");

    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: p1,
                properties: vec![OoxmlProperty::with_attrs(
                    "pStyle",
                    [("val", "ExecutiveNote")],
                )],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("apply custom style ExecutiveNote to p1");

    let p1_elem = find_element_in_part(session.package().main_part(), p1).expect("p1 present");
    let p1_has_style = p1_elem
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pPr"))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|e| e.is_wml("pStyle"))
        })
        .and_then(|ps| ps.wml_attr("val"))
        == Some("ExecutiveNote");
    assert!(p1_has_style, "p1 should carry applied style ExecutiveNote");

    p1
}

fn step_proofing_clipboard_and_search(session: &mut EditorSession, p0: NodeId, p1: NodeId) {
    let part_id = session.package().main_part_id().clone();

    // Proofing: place caret inside "Helo" (0..4) on p0, check suggestions & replace misspelling.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 2,
            },
        ))
        .expect("caret on Helo");

    let proof_all = exec(session, "proof.checkDocument", json!({})).expect("proof.checkDocument");
    let spans = proof_all.data["spans"].as_array().expect("spans array");
    assert!(!spans.is_empty(), "expected at least one misspelling span");

    let sugg =
        exec(session, "proof.suggestionsAtCaret", json!({})).expect("proof.suggestionsAtCaret");
    let sugg_list = sugg.data["suggestions"]
        .as_array()
        .expect("suggestions array");
    assert!(
        !sugg_list.is_empty(),
        "expected spelling suggestions for Helo"
    );

    exec(
        session,
        "proof.replaceMisspelling",
        json!({
            "paragraphId": p0.0,
            "start": 0,
            "end": 4,
            "replacement": "Hello"
        }),
    )
    .expect("replace Helo with Hello");
    assert!(para_text(session, p0).starts_with("Hello 🚀 fast world 日本語"));

    // Copy "Hello" from p0, yielding both Word HTML and OOXML fragment.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .expect("select Hello"),
        )
        .expect("select Hello range");
    let _copy_out = exec(session, "edit.copy", json!({})).expect("copy Hello");
    let copied = session
        .last_clipboard()
        .expect("copied clipboard payload stored")
        .clone();
    assert_eq!(copied.plain_text.as_deref(), Some("Hello"));
    let copied_html = copied.word_html.expect("copied word_html present");
    let copied_ooxml = copied
        .ooxml_fragment
        .expect("copied ooxml_fragment present");

    // Paste Word HTML and OOXML fragment into p1.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p1,
                utf16_offset: 0,
            },
        ))
        .expect("caret on p1");
    exec(
        session,
        "edit.paste",
        json!({ "wordHtml": copied_html, "mode": "keepSourceFormatting" }),
    )
    .expect("paste Word HTML fragment");
    exec(session, "edit.insertText", json!({ "text": " " })).expect("space separator");
    exec(
        session,
        "edit.paste",
        json!({ "ooxmlFragment": copied_ooxml, "mode": "keepSourceFormatting" }),
    )
    .expect("paste OOXML fragment");
    exec(
        session,
        "edit.insertText",
        json!({ "text": " alpha beta alpha" }),
    )
    .expect("insert find/replace targets");
    assert_eq!(para_text(session, p1), "Hello Hello alpha beta alpha");

    // doc.find + doc.replaceAll + single-step edit.undo + doc.wordCount.
    let found = exec(session, "doc.find", json!({ "query": "alpha" })).expect("doc.find");
    assert_eq!(found.data["totalMatches"], 2);

    let replaced = exec(
        session,
        "doc.replaceAll",
        json!({ "query": "alpha", "replacement": "omega" }),
    )
    .expect("doc.replaceAll");
    assert_eq!(replaced.data["replacedCount"], 2);
    assert_eq!(para_text(session, p1), "Hello Hello omega beta omega");

    let undo_replace = exec(session, "edit.undo", json!({})).expect("single-step undo replaceAll");
    assert!(undo_replace.changed);
    assert_eq!(para_text(session, p1), "Hello Hello alpha beta alpha");

    let wc = exec(session, "doc.wordCount", json!({})).expect("doc.wordCount");
    let words = wc.data["words"].as_usize_or_u64().expect("words integer");
    assert!(words >= 7);
    assert_eq!(words, u64::try_from(session.snapshot().word_count).unwrap());
}

trait JsonU64Ext {
    fn as_usize_or_u64(&self) -> Option<u64>;
}

impl JsonU64Ext for Value {
    fn as_usize_or_u64(&self) -> Option<u64> {
        self.as_u64()
    }
}

fn step_recovery_crash_and_explicit_save(
    session: &mut EditorSession,
    recovery_dir: &Path,
    saved_docx: &Path,
) {
    let store1 = RecoveryStore::new(
        recovery_dir,
        RecoveryConfig {
            interval: Duration::from_secs(60),
            ..RecoveryConfig::default()
        },
    )
    .expect("open primary recovery store");
    let worker1 = RecoveryWorker::spawn(store1).expect("spawn primary recovery worker");
    let doc_id = DocumentId::new("m4_lifecycle_doc").expect("valid recovery DocumentId");
    worker1
        .register_document(doc_id.clone(), Some("DraftSource.docx".to_owned()), true)
        .expect("register doc for recovery");
    let rev = session.snapshot().revision;
    let expected_hash = canonical_ooxml_hash(session.package().main_part());
    worker1
        .notify_dirty(&doc_id, rev, session.package())
        .expect("notify dirty");
    worker1.flush_now().expect("flush recovery snapshot");

    // While worker1 holds <doc_id>.lock, a second instance must skip the live locked document.
    let store2 =
        RecoveryStore::new(recovery_dir, RecoveryConfig::default()).expect("open second store");
    assert!(
        store2
            .scan_recoverable()
            .expect("scan while locked")
            .is_empty(),
        "live locked document must not be offered for crash recovery"
    );

    // Simulate process exit dropping OS file locks without explicit save cleanup.
    worker1.shutdown();

    let drafts = store2
        .scan_recoverable()
        .expect("scan recoverable after crash");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].doc_id, doc_id);
    assert_eq!(
        drafts[0].meta.source_name.as_deref(),
        Some("DraftSource.docx")
    );

    let restored = store2.restore_draft(&doc_id).expect("restore crash draft");
    assert_eq!(
        canonical_ooxml_hash(restored.package.main_part()),
        expected_hash
    );

    // Restoring in a second EditorSession keeps it untitled (`source_path == None`).
    let restored_session =
        EditorSession::from_package(restored.package, None, SessionConfig::default())
            .expect("open restored draft as untitled session");
    assert!(restored_session.lifecycle().source_path.is_none());
    assert!(!restored_session.lifecycle().lossy_source);
    assert!(restored_session.requires_save_as());

    // Explicit `file.saveAs` + `mark_saved_and_clear` purges stale recovery drafts.
    let store3 = RecoveryStore::new(
        recovery_dir,
        RecoveryConfig {
            interval: Duration::from_secs(60),
            ..RecoveryConfig::default()
        },
    )
    .expect("reopen recovery store");
    let worker2 = RecoveryWorker::spawn(store3).expect("spawn recovery worker after save");
    worker2
        .register_document(doc_id.clone(), Some("DraftSource.docx".to_owned()), true)
        .expect("re-register recovered doc");
    exec(
        session,
        "file.saveAs",
        json!({ "path": saved_docx.to_string_lossy() }),
    )
    .expect("explicit file.saveAs");
    worker2
        .mark_saved_and_clear(&doc_id)
        .expect("clear recovery state on explicit save");
    worker2.shutdown();

    assert!(
        store2
            .scan_recoverable()
            .expect("scan after save clear")
            .is_empty(),
        "explicit save must clear all recovery snapshots"
    );
}

fn step_lossy_md_and_pdf_imports(session: &mut EditorSession, dir: &Path) {
    let md_path = dir.join("roundtrip.md");
    let pdf_path = dir.join("roundtrip.pdf");
    let md_saved_docx = dir.join("from_md.docx");
    let pdf_saved_docx = dir.join("from_pdf.docx");

    exec(
        session,
        "file.export",
        json!({ "path": md_path.to_string_lossy(), "format": "md" }),
    )
    .expect("export markdown");
    exec(
        session,
        "file.export",
        json!({ "path": pdf_path.to_string_lossy(), "format": "pdf" }),
    )
    .expect("export pdf");

    // Verify native Markdown opens bound for direct editing/saving and converts cleanly via Save As.
    exec(
        session,
        "file.open",
        json!({ "path": md_path.to_string_lossy() }),
    )
    .expect("open exported .md");
    assert!(!session.requires_save_as());
    assert!(!session.lifecycle().lossy_source);
    assert_eq!(
        session.lifecycle().source_path,
        Some(fs::canonicalize(&md_path).expect("canonical md_path"))
    );
    exec(session, "file.save", json!({})).expect("direct file.save works on native .md");
    exec(
        session,
        "file.saveAs",
        json!({ "path": md_saved_docx.to_string_lossy() }),
    )
    .expect("saveAs from .md");
    assert!(!session.requires_save_as());
    exec(session, "file.save", json!({})).expect("direct file.save works after saveAs");

    // Verify lossy PDF open requires Save As before direct Save.
    exec(
        session,
        "file.open",
        json!({ "path": pdf_path.to_string_lossy() }),
    )
    .expect("open exported .pdf");
    assert!(session.requires_save_as());
    let pdf_save_err = exec(session, "file.save", json!({}))
        .expect_err("file.save on lossy .pdf import must be refused");
    assert!(matches!(pdf_save_err, CommandError::Rejected(_)));
    exec(
        session,
        "file.saveAs",
        json!({ "path": pdf_saved_docx.to_string_lossy() }),
    )
    .expect("saveAs from .pdf");
    assert!(!session.requires_save_as());
    exec(session, "file.save", json!({})).expect("direct file.save works after pdf saveAs");
}

fn step_chrome_locale_rtl_and_slots(session: &mut EditorSession) {
    assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);
    assert_eq!(session.locale(), Locale::En);
    assert_eq!(session.direction(), TextDirection::Ltr);

    exec(session, "view.chrome_mode", json!({ "mode": "classic" }))
        .expect("switch to ClassicMenus");
    assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
    exec(session, "view.chrome_mode", json!({ "mode": "modern" }))
        .expect("switch back to ModernRibbon");
    assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);

    let bold_desc = slot_descriptor("text.bold").expect("text.bold slot descriptor");
    let en_bold_label = catalog(Locale::En).translate(bold_desc.label_key);
    let en_unwired = slot_state(session, "styles.inspector");
    assert!(!en_unwired.enabled);

    exec(session, "view.set_locale", json!({ "locale": "ar" })).expect("switch locale to Arabic");
    assert_eq!(session.locale(), Locale::Ar);
    assert_eq!(session.direction(), TextDirection::Rtl);

    let ar_bold_label = catalog(session.locale()).translate(bold_desc.label_key);
    assert_ne!(
        ar_bold_label, en_bold_label,
        "Arabic localized slot label should differ from English"
    );
    let ar_unwired = slot_state(session, "styles.inspector");
    assert!(!ar_unwired.enabled);
    assert!(!ar_unwired.disabled_reason.is_empty());
    assert_ne!(ar_unwired.disabled_reason, en_unwired.disabled_reason);

    exec(session, "view.set_locale", json!({ "locale": "en" })).expect("switch locale back to En");
    assert_eq!(session.locale(), Locale::En);
    assert_eq!(session.direction(), TextDirection::Ltr);
}

fn step_control_server_roundtrip(session: &mut EditorSession, profile_dir: &Path) {
    let instance_id = "m4-lifecycle";
    let (host_client, mut inbox) = QueuedDocumentHost::pair(16);
    let mut server = ControlServer::start_with_client(
        ControlServerConfig {
            bind_port: 0,
            profile_dir: profile_dir.to_path_buf(),
            instance_id: instance_id.to_owned(),
            ..ControlServerConfig::default()
        },
        host_client,
    )
    .expect("start ControlServer on 127.0.0.1:0");

    let addr = server.local_addr();
    assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(addr.port(), 0);
    let key_path = server.key_path().to_path_buf();
    assert!(key_path.exists());

    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let done_ref = &done;
        let client_thread = scope.spawn(move || {
            let wrong_auth = ControlClient::connect_with_key(addr, &"0".repeat(64));
            assert!(
                matches!(wrong_auth, Err(CommandError::Unauthorized(_))),
                "wrong control key must be rejected as Unauthorized"
            );

            let mut client = ControlClient::connect_from_profile(addr, profile_dir, instance_id)
                .expect("authenticate via ControlKeyGuard file");

            let out = client
                .execute(
                    CommandRequest::new(cmd("edit.insertText"), json!({ "text": " via-control" }))
                        .with_request_id("req-unique-1"),
                )
                .expect("execute edit.insertText over control socket");
            assert!(out.changed);

            let replay_err = client
                .execute(
                    CommandRequest::new(cmd("edit.insertText"), json!({ "text": " replay" }))
                        .with_request_id("req-unique-1"),
                )
                .expect_err("duplicate request_id must be rejected");
            assert!(
                matches!(replay_err, CommandError::Rejected(_)),
                "expected replay rejection, got {replay_err:?}"
            );

            let can_bold = client
                .can_execute(&cmd("text.bold"))
                .expect("can_execute over control socket");
            assert!(can_bold.enabled);

            let snap = client.snapshot().expect("snapshot over control socket");
            assert_eq!(snap.revision, out.revision);
            done_ref.store(true, Ordering::Release);
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        while !done.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "timed out draining HostInbox during ControlServer test"
            );
            if inbox.drain_on_main_thread(session) == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        inbox.drain_on_main_thread(session);
        client_thread.join().expect("control client thread joined");
    });

    server.stop();
    assert!(!key_path.exists(), "ControlKeyGuard must clean up key file");
}

#[test]
fn m4_full_session_lifecycle_roundtrip() {
    let root = TempDirGuard::new("full");
    let workspace_dir = root.path().join("workspace");
    let recovery_dir = root.path().join("recovery");
    let profile_dir = root.path().join("profile");
    fs::create_dir_all(&workspace_dir).expect("create workspace dir");
    fs::create_dir_all(&profile_dir).expect("create profile dir");

    let dotx_path = workspace_dir.join("BrandTemplate.dotx");
    create_brand_dotx(&dotx_path);

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![workspace_dir.clone()], vec![workspace_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("create confined EditorSession");

    let p0 = step_open_template_edit_emoji_and_ime(&mut session, &dotx_path);
    let p1 = step_format_list_table_and_styles(&mut session, p0);
    step_proofing_clipboard_and_search(&mut session, p0, p1);
    step_recovery_crash_and_explicit_save(
        &mut session,
        &recovery_dir,
        &workspace_dir.join("SavedLifecycle.docx"),
    );
    step_lossy_md_and_pdf_imports(&mut session, &workspace_dir);
    step_chrome_locale_rtl_and_slots(&mut session);
    step_control_server_roundtrip(&mut session, &profile_dir);

    validate_package_invariants(session.package())
        .expect("final lifecycle package invariants must hold");
}

#[test]
fn original_document_backup_is_kept_while_editing_survives_panics_and_is_removed_only_after_save() {
    let root = TempDirGuard::new("orig-backup");
    let workspace_dir = root.path().join("workspace");
    let recovery_dir = root.path().join("recovery");
    fs::create_dir_all(&workspace_dir).expect("mkdir workspace");

    let doc_path = workspace_dir.join("Contract.docx");
    let v1_bytes = rocx_store::OoxmlPackage::new_blank()
        .to_bytes()
        .expect("blank docx");
    fs::write(&doc_path, &v1_bytes).expect("write initial docx");

    // 1. Session with RecoveryHandle: original.bak is preserved while editing, survives panic,
    //    is removed only after successful save, and refreshes on subsequent edits.
    let rec_store = RecoveryStore::new(
        &recovery_dir,
        RecoveryConfig {
            interval: Duration::from_secs(60),
            ..RecoveryConfig::default()
        },
    )
    .expect("store");
    let worker = RecoveryWorker::spawn(rec_store.clone()).expect("spawn");
    let doc_id = DocumentId::new("cmd_orig_backup_doc").expect("doc id");

    let mut session = EditorSession::new_blank(SessionConfig {
        document_id: Some(doc_id.clone()),
        recovery: Some(worker.handle()),
        sandbox: PathSandbox::confined(vec![workspace_dir.clone()], vec![workspace_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("session");

    exec(
        &mut session,
        "file.open",
        json!({ "path": doc_path.to_string_lossy() }),
    )
    .expect("open docx");
    assert!(worker.handle().has_original_backup(&doc_id));

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Clause one." }),
    )
    .expect("edit v1");
    assert_eq!(fs::read(&doc_path).expect("read disk v1"), v1_bytes);
    assert!(worker.handle().has_original_backup(&doc_id));

    // A panic inside a command rolls back atomically and leaves original file + backup intact.
    let panic_err = session
        .run_protected_mutation(cmd("test.panic"), |_s| -> Result<_, CommandError> {
            panic!("simulated editor panic");
        })
        .expect_err("panic must return error");
    assert!(panic_err.to_string().contains("panicked"));
    assert_eq!(fs::read(&doc_path).expect("read disk post-panic"), v1_bytes);
    assert!(worker.handle().has_original_backup(&doc_id));

    // A failed Save As leaves original file and backup copy untouched.
    let outside_target = root.path().join("outside").join("Forbidden.docx");
    assert!(
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": outside_target.to_string_lossy() }),
        )
        .is_err()
    );
    assert!(worker.handle().has_original_backup(&doc_id));

    // Successful save clears the backup copy.
    exec(&mut session, "file.save", json!({})).expect("save v2");
    let v2_bytes = fs::read(&doc_path).expect("read saved v2");
    assert_ne!(v2_bytes, v1_bytes);
    assert!(!worker.handle().has_original_backup(&doc_id));

    // Subsequent edit creates a fresh backup matching v2_bytes.
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": " Clause two." }),
    )
    .expect("edit v2");
    assert!(worker.handle().has_original_backup(&doc_id));

    // Clean drop of an un-saved session simulates crash only if worker shuts down without drop;
    // verify explicit clear via save removes it again.
    exec(&mut session, "file.save", json!({})).expect("save v3");
    assert!(!worker.handle().has_original_backup(&doc_id));
    drop(session);
    worker.shutdown();
    assert!(
        rec_store
            .scan_original_backups()
            .expect("scan backups")
            .is_empty()
    );

    // 2. Session WITHOUT RecoveryHandle: sibling backup file exists while editing and is removed
    //    only after successful save.
    let mut no_rec = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![workspace_dir.clone()], vec![workspace_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("session without recovery");
    exec(
        &mut no_rec,
        "file.open",
        json!({ "path": doc_path.to_string_lossy() }),
    )
    .expect("open without recovery");
    assert!(no_rec.sibling_original_backup_path().is_none());

    exec(
        &mut no_rec,
        "edit.insertText",
        json!({ "text": " Sibling edit." }),
    )
    .expect("edit without recovery");
    let bak_path = no_rec
        .sibling_original_backup_path()
        .expect("sibling backup created on edit")
        .to_path_buf();
    assert!(bak_path.is_file());
    let v3_bytes = fs::read(&doc_path).expect("read v3");
    assert_eq!(fs::read(&bak_path).expect("read sibling bak"), v3_bytes);

    exec(&mut no_rec, "file.save", json!({})).expect("save clears sibling backup");
    assert!(no_rec.sibling_original_backup_path().is_none());
    assert!(!bak_path.exists());
}
