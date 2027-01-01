use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_contracts::ResourceLimits;
use rocx_io::{FormatId, TemplateOpenMode};
use rocx_render::RgbaTile;
use rocx_sandbox::{FrameKind, RetryTier, WorkerRequest, WorkerResponse, read_frame, write_frame};

use super::{
    AndroidAppRuntime, AndroidAuditRecord, AndroidAuditSink, AndroidPolicyConfig,
    AndroidSandboxTransport, AndroidTileRequest, process_worker_frame,
};
use crate::bitmap_jni::copy_rgba_tile_into_slice;
use crate::error::AndroidFfiError;

use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct TestTransport(Arc<AtomicUsize>);

impl AndroidSandboxTransport for TestTransport {
    fn execute_request(
        &self,
        request_frame: Vec<u8>,
        _extra_args: Vec<String>,
        _wall_timeout_ms: u64,
        _max_memory_bytes: u64,
        _max_response_bytes: u64,
    ) -> Result<Vec<u8>, AndroidFfiError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        process_worker_frame(request_frame)
    }
}

struct TestAuditSink {
    events: Arc<Mutex<Vec<AndroidAuditRecord>>>,
}

impl AndroidAuditSink for TestAuditSink {
    fn record(&self, event: AndroidAuditRecord) {
        self.events.lock().expect("lock").push(event);
    }
}

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!(
        "rocx-android-ffi-{label}-{}-{nanos}",
        std::process::id()
    ))
}

#[test]
fn runtime_document_editing_ime_and_render_work() {
    let dir = unique_temp_dir("edit");
    #[cfg(not(feature = "pro"))]
    let runtime = AndroidAppRuntime::new(
        dir.to_string_lossy().into_owned(),
        Box::<TestTransport>::default(),
        None,
    )
    .expect("runtime initializes");
    #[cfg(feature = "pro")]
    let runtime = AndroidAppRuntime::new_with_hooks(
        dir.to_string_lossy().into_owned(),
        Box::<TestTransport>::default(),
        None,
        Arc::new(
            rocx_pro_core::ProEditionHooks::from_license_startup()
                .with_license_path(dir.join("license.rocxlic")),
        ),
    )
    .expect("runtime initializes");

    let edition = runtime.edition_info();
    #[cfg(not(feature = "pro"))]
    {
        assert_eq!(edition.id, "community");
        assert!(edition.is_community);
        assert!(runtime.about_info_lines().is_empty());
        assert!(runtime.about_license_prompt().is_none());
        assert!(runtime.install_license_bytes(b"lic".to_vec()).is_err());
    }
    #[cfg(feature = "pro")]
    {
        assert_eq!(edition.id, "pro");
        assert!(!edition.is_community);
        assert!(runtime.about_info_lines().is_empty());
        assert!(runtime.about_license_prompt().is_some());
        assert!(runtime.install_license_bytes(b"lic".to_vec()).is_err());
    }
    assert!(
        runtime
            .supported_import_extensions()
            .contains(&"docx".to_owned())
    );
    assert!(runtime.supported_locales().contains(&"en".to_owned()));

    let blank = runtime.new_blank_document().expect("blank doc");
    #[cfg(not(feature = "pro"))]
    {
        assert!(
            runtime
                .status_badges(Arc::clone(&blank))
                .expect("badges")
                .is_empty()
        );
        assert!(runtime.ui_actions(&blank).expect("ui_actions").is_empty());
        assert!(
            runtime
                .execute_ui_action(&blank, "pro.audit_summary".to_owned(), "{}".to_owned())
                .is_err()
        );
    }
    #[cfg(feature = "pro")]
    {
        assert!(
            runtime
                .status_badges(Arc::clone(&blank))
                .expect("badges")
                .is_empty()
        );
        assert!(runtime.ui_actions(&blank).expect("ui_actions").is_empty());
        for action in ["pro.signing.sign_document", "pro.crypto.encrypt_export"] {
            assert!(
                runtime
                    .execute_ui_action(&blank, action.to_owned(), "{}".to_owned())
                    .is_err()
            );
        }
    }
    assert!(!blank.page_metrics().expect("metrics").is_empty());

    blank.ime_set_composing("に".to_owned()).expect("composing");
    blank.ime_commit_text("Hello ".to_owned()).expect("commit");
    let cmd_json = blank
        .execute_command(
            "edit.insertText".to_owned(),
            r#"{"text":"Tablet"}"#.to_owned(),
        )
        .expect("insertText");
    assert!(cmd_json.contains("\"changed\":true"));
    assert_eq!(
        blank
            .active_paragraph_text()
            .expect("active text")
            .as_deref(),
        Some("Hello Tablet")
    );

    let summary = blank.summary().expect("summary");
    assert!(summary.dirty);
    assert_eq!(summary.format_id, "docx");
    assert_eq!(summary.word_count, 2);
    assert_eq!(summary.view_mode, "print_layout");

    let slots = blank
        .slot_snapshots(vec!["text.bold".to_owned(), "unknown.slot".to_owned()])
        .expect("slots");
    assert_eq!(slots.len(), 2);
    assert!(slots[0].enabled);

    assert!(
        blank
            .outline_headings_json()
            .expect("outline")
            .contains("entries")
    );

    let tile = blank
        .render_tile_rgba(AndroidTileRequest {
            page_index: 0,
            scale_factor: 1.0,
            origin_x_px: 0,
            origin_y_px: 0,
            width_px: 64,
            height_px: 64,
        })
        .expect("render tile");
    assert_eq!(tile.pixels.len(), 64 * 64 * 4);

    let mut blit_buf = vec![0u8; 64 * 64 * 4];
    copy_rgba_tile_into_slice(
        &RgbaTile {
            width_px: tile.width_px,
            height_px: tile.height_px,
            pixels: tile.pixels,
        },
        &mut blit_buf,
        64 * 4,
        64,
        64,
    )
    .expect("blit succeeds");

    blank.trim_tile_cache(0).expect("trim cache");
    let _hit = blank.hit_test(0, 72.0, 72.0).expect("hit test");

    blank.set_dark_canvas(true).expect("dark canvas");
    blank.set_zoom(1.5).expect("zoom");
    blank
        .set_viewport_width_pt(Some(600.0))
        .expect("viewport width");
    blank
        .set_view_mode("web_layout".to_owned())
        .expect("view mode");
    assert_eq!(blank.summary().expect("summary").view_mode, "web_layout");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn runtime_policy_save_export_recovery_and_reopen_work() {
    let dir = unique_temp_dir("policy");
    let requests = Arc::new(AtomicUsize::new(0));
    let events = Arc::new(Mutex::new(Vec::new()));
    let runtime = AndroidAppRuntime::new(
        dir.to_string_lossy().into_owned(),
        Box::new(TestTransport(Arc::clone(&requests))),
        Some(Box::new(TestAuditSink {
            events: Arc::clone(&events),
        })),
    )
    .expect("runtime initializes");

    runtime
        .apply_policy(AndroidPolicyConfig {
            disabled_commands: vec![],
            disabled_export_formats: vec!["html".to_owned()],
            block_external_network: true,
            locked_watermark: None,
            mandatory_template_path: None,
            require_audit_logging: true,
            ..AndroidPolicyConfig::default()
        })
        .expect("apply policy");

    let blank = runtime.new_blank_document().expect("blank doc");
    blank
        .execute_command(
            "edit.insertText".to_owned(),
            r#"{"text":"Policy Doc"}"#.to_owned(),
        )
        .expect("insertText");

    let saved_docx = blank.save_to_bytes("docx".to_owned()).expect("save docx");
    assert!(!saved_docx.is_empty());

    let html_err = blank
        .export_to_bytes("html".to_owned())
        .expect_err("policy blocks html export");
    assert!(matches!(html_err, AndroidFfiError::PolicyBlocked { .. }));

    let txt_bytes = blank.export_to_bytes("txt".to_owned()).expect("export txt");
    assert!(!txt_bytes.is_empty());
    assert!(
        events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| e.kind == "document_exported")
    );

    let recovery_dir = dir.join("recovery-out");
    let recovery_json = blank
        .flush_recovery_draft(recovery_dir.to_string_lossy().into_owned())
        .expect("flush recovery");
    assert!(recovery_json.contains("generation"));

    let reopened = runtime
        .open_document_bytes(
            saved_docx,
            Some("sample.docx".to_owned()),
            Some("docx".to_owned()),
            false,
            false,
        )
        .expect("reopen via sandbox transport");
    assert!(
        requests.load(Ordering::Relaxed) > 0,
        "Android transport was bypassed"
    );
    assert_eq!(
        reopened
            .active_paragraph_text()
            .expect("reopened text")
            .as_deref(),
        Some("Policy Doc")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn process_worker_frame_and_validation_errors_are_enforced() {
    let err = AndroidAppRuntime::new(String::new(), Box::<TestTransport>::default(), None)
        .err()
        .expect("empty files_dir rejected");
    assert!(matches!(err, AndroidFfiError::InvalidInput { .. }));

    let req = WorkerRequest::ImportDocument {
        format: FormatId::PlainText,
        raw_bytes: b"worker check".to_vec(),
        limits: Box::new(ResourceLimits::DEFAULT),
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        is_global_normal: false,
        skip_embedded_media: false,
        source_file_name: None,
        password: None,
        capability_token: None,
    };
    let encoded = postcard::to_allocvec(&req).expect("serialize");
    let mut frame = Vec::new();
    write_frame(
        &mut frame,
        FrameKind::Request,
        &encoded,
        1024 * 1024,
        RetryTier::Standard,
        false,
    )
    .expect("frame");
    let resp_frame = process_worker_frame(frame).expect("process_worker_frame");
    let resp_bytes = read_frame(
        &mut Cursor::new(&resp_frame),
        FrameKind::Response,
        1024 * 1024,
        RetryTier::Standard,
        false,
    )
    .expect("read resp");
    let resp: WorkerResponse = postcard::from_bytes(&resp_bytes).expect("decode resp");
    assert!(matches!(resp, WorkerResponse::Ok(_)));
}

#[test]
fn phase2_runtime_and_document_handle_exports_work_end_to_end() {
    let dir = unique_temp_dir("phase2");
    let runtime = AndroidAppRuntime::new(
        dir.to_string_lossy().into_owned(),
        Box::<TestTransport>::default(),
        None,
    )
    .expect("runtime");

    assert!(!runtime.proofing_pack_catalog().is_empty());
    assert!(
        runtime
            .available_font_families()
            .contains(&"Calibri".to_owned())
    );

    let doc = runtime.new_blank_document().expect("doc");
    doc.ime_replace_range(0, 0, "Phase Two".to_owned())
        .expect("replace");
    assert_eq!(doc.ime_text_for_range(0, 5).expect("range"), "Phase");
    doc.ime_set_composing_in_range(9, 9, "!".to_owned())
        .expect("composing");
    doc.ime_finish_composing().expect("finish");
    doc.ime_set_selection(0, 5).expect("select");

    let clip = doc.copy_selection_clipboard().expect("copy");
    assert_eq!(clip.plain_text, "Phase");
    doc.ime_set_selection(10, 10).expect("end");
    doc.paste_clipboard(clip, "plain_text".to_owned())
        .expect("paste");
    doc.ime_delete_surrounding(5, 0)
        .expect("delete surrounding");

    let sel_state = doc.tap_select(0, 72.0, 72.0, 2, false).expect("double tap");
    assert!(sel_state.has_selection);
    let _dragged = doc
        .drag_selection_handle(false, 0, 140.0, 72.0)
        .expect("drag");
    assert!(
        doc.handle_hardware_key("b".to_owned(), true, false, false, false)
            .expect("ctrl+b")
            .is_some()
    );
    assert!(
        doc.context_menu_json(0, 72.0, 72.0)
            .expect("ctx")
            .contains("canUndo")
    );

    assert!(!doc.ribbon_projection().expect("ribbon").is_empty());
    assert!(!doc.classic_menus_projection().expect("menus").is_empty());
    assert!(
        !doc.classic_toolbars_projection()
            .expect("toolbars")
            .is_empty()
    );
    assert_eq!(doc.qat_slots_projection(vec![]).expect("qat").len(), 5);
    assert!(
        doc.execute_slot_action("text.italic".to_owned(), None)
            .is_ok()
    );

    assert!(doc.set_locale("he-IL".to_owned()).expect("rtl"));
    assert!(!doc.set_locale("en-US".to_owned()).expect("ltr"));
    assert_eq!(
        doc.translate_key("toolbar.save".to_owned()).expect("tr"),
        "Save"
    );

    assert!(doc.side_pane_snapshot_json("navigation".to_owned()).is_ok());
    assert!(
        doc.accessibility_tree_json(0)
            .expect("a11y")
            .contains("nodes")
    );

    let rec_dir = dir.join("rec");
    let rec_str = rec_dir.to_string_lossy().into_owned();
    let meta_json = doc.flush_recovery_draft(rec_str.clone()).expect("flush");
    let meta: serde_json::Value = serde_json::from_str(&meta_json).expect("meta");
    let doc_id = meta["documentId"].as_str().expect("docId").to_owned();

    let drafts = runtime
        .list_recoverable_drafts(rec_str.clone())
        .expect("drafts");
    assert_eq!(drafts.len(), 1);
    let restored = runtime
        .restore_recoverable_draft(rec_str.clone(), doc_id.clone())
        .expect("restore");
    assert_eq!(
        restored.active_paragraph_text().expect("text").as_deref(),
        Some("Phase Two!")
    );
    runtime
        .discard_recoverable_draft(rec_str, doc_id)
        .expect("discard");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zotero_commands_slots_and_policy_work_over_android_ffi() {
    let dir = unique_temp_dir("zotero");
    #[cfg(not(feature = "pro"))]
    let runtime = AndroidAppRuntime::new(
        dir.to_string_lossy().into_owned(),
        Box::<TestTransport>::default(),
        None,
    )
    .expect("runtime initializes");
    #[cfg(feature = "pro")]
    let runtime = AndroidAppRuntime::new_with_hooks(
        dir.to_string_lossy().into_owned(),
        Box::<TestTransport>::default(),
        None,
        Arc::new(
            rocx_pro_core::ProEditionHooks::from_license_startup()
                .with_license_path(dir.join("license.rocxlic")),
        ),
    )
    .expect("runtime initializes");

    let doc = runtime.new_blank_document().expect("blank doc");

    // Verify all 6 Zotero slots appear in the ribbon projection
    let ribbon = doc.ribbon_projection().expect("ribbon");
    let refs = ribbon
        .iter()
        .find(|t| t.id == "references")
        .expect("references tab");
    let zgroup = refs
        .groups
        .iter()
        .find(|g| g.id == "references.zotero")
        .expect("references.zotero group");
    for expected in [
        "zotero.addEditCitation",
        "zotero.insertBibliography",
        "zotero.refresh",
        "zotero.documentPrefs",
        "zotero.unlinkCitations",
        "zotero.togglePane",
    ] {
        assert!(zgroup.slots.iter().any(|s| s.id == expected));
    }

    // Configure Web API key via zotero.configure (never echoed back)
    let cfg_out = doc
        .execute_command(
            "zotero.configure".to_owned(),
            r#"{"enabled":true,"mode":"webApi","webUserId":"42","apiKey":"android-secret-key"}"#
                .to_owned(),
        )
        .expect("configure");
    assert!(cfg_out.contains("\"hasApiKey\":true"));
    assert!(!cfg_out.contains("android-secret-key"));

    // Insert citation, bibliography, switch style, refresh offline, unlink
    let ins_json = r#"{"items":[{"id":1,"uris":["http://zotero.org/users/42/items/AND1"],"itemData":{"id":"AND1","type":"book","title":"Tablet Guide","author":[{"family":"Lovelace","given":"Ada"}],"issued":{"date-parts":[[1843]]}}}]}"#;
    let ins = doc
        .execute_command("zotero.insertCitation".to_owned(), ins_json.to_owned())
        .expect("insert citation");
    assert!(ins.contains("Lovelace"));

    let bib = doc
        .execute_command("zotero.insertBibliography".to_owned(), "{}".to_owned())
        .expect("insert bib");
    assert!(bib.contains("\"entryCount\":1"));

    let prefs = doc
        .execute_command(
            "zotero.setDocumentPrefs".to_owned(),
            r#"{"styleId":"http://www.zotero.org/styles/ieee","reformat":true}"#.to_owned(),
        )
        .expect("set prefs");
    assert!(prefs.contains("\"reformatted\":2"));

    let refreshed = doc
        .execute_command(
            "zotero.refresh".to_owned(),
            r#"{"offlineOnly":true}"#.to_owned(),
        )
        .expect("refresh offline");
    assert!(refreshed.contains("\"updatedCount\":2"));

    // Apply MDM block_external_network policy and confirm Web API status is blocked
    runtime
        .apply_policy(AndroidPolicyConfig {
            block_external_network: true,
            ..AndroidPolicyConfig::default()
        })
        .expect("apply policy");
    let blocked_doc = runtime.new_blank_document().expect("blocked doc");
    blocked_doc
        .execute_command(
            "zotero.configure".to_owned(),
            r#"{"enabled":true,"mode":"webApi","webUserId":"42"}"#.to_owned(),
        )
        .expect("configure blocked");
    let status = blocked_doc
        .execute_command("zotero.status".to_owned(), "{}".to_owned())
        .expect("status");
    assert!(status.contains("blockedByPolicy") || status.contains("BlockedByPolicy"));

    let _ = doc.execute_command("zotero.unlinkCitations".to_owned(), "{}".to_owned());
    let _ = std::fs::remove_dir_all(&dir);
}
