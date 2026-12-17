use super::*;

#[test]
fn next_session_document_id_is_unique_bounded_and_allows_concurrent_recovery() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..32 {
        let id = super::super::next_session_document_id().expect("valid session document id");
        assert!(id.as_str().starts_with("session-"));
        assert!(id.as_str().len() <= rocx_recovery::limits::MAX_DOCUMENT_ID_LEN);
        assert!(
            id.as_str()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert!(seen.insert(id.as_str().to_owned()));
    }

    let dir = std::env::temp_dir().join(format!(
        "rocx-new-window-recovery-{}",
        super::super::next_session_document_id()
            .expect("id")
            .as_str()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let store = rocx_recovery::RecoveryStore::with_defaults(dir.clone()).expect("store");
    let worker = rocx_recovery::RecoveryWorker::spawn(store).expect("worker");
    let cfg1 = SessionConfig {
        recovery: Some(worker.handle()),
        ..SessionConfig::default()
    };
    let cfg2 = SessionConfig {
        recovery: Some(worker.handle()),
        ..SessionConfig::default()
    };
    let s1 = EditorSession::new_blank(cfg1).expect("first session");
    let s2 = EditorSession::new_blank(cfg2).expect("second session");
    assert_ne!(s1.document_id(), s2.document_id());
    drop(s2);
    drop(s1);
    worker.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_policy_blocks_commands_and_emits_audit_events() {
    use std::sync::{Arc, Mutex};

    use rocx_contracts::CommandId;

    use crate::CommandRequest;
    use crate::error::CommandError;
    use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};

    struct RecordingSink(Mutex<Vec<AuditEvent>>);
    impl AuditSink for RecordingSink {
        fn record(&self, event: &AuditEvent) {
            self.0.lock().expect("lock sink").push(event.clone());
        }
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let sink = Arc::new(RecordingSink(Mutex::new(Vec::new())));
    session.set_audit_sink(Some(Arc::clone(&sink) as Arc<dyn AuditSink>));

    let mut policy = SessionPolicy::default();
    policy
        .disabled_commands
        .insert("edit.insertText".to_owned());
    policy.disabled_export_formats.insert("PDF".to_owned());
    assert!(policy.is_restrictive());
    assert!(policy.is_export_format_blocked("pdf"));
    assert!(!policy.is_export_format_blocked("docx"));

    session.set_policy(policy);
    assert!(session.policy().is_command_blocked("EDIT.INSERTTEXT"));

    let insert_id = CommandId::new("edit.insertText").expect("valid command id");
    let state = session.can_execute(&insert_id);
    assert!(!state.enabled);
    assert_eq!(state.reason, "disabled by policy");

    let err = session
        .execute_command(CommandRequest::new(
            insert_id,
            serde_json::json!({ "text": "blocked" }),
        ))
        .expect_err("blocked command must fail");
    assert!(matches!(
        err,
        CommandError::Engine(rocx_contracts::EngineError::SecurityViolation(_))
    ));

    let recorded = sink.0.lock().expect("read sink");
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].kind, AuditEventKind::PolicyBlockedCommand);
    assert_eq!(recorded[0].detail, "edit.insertText");
    assert_eq!(recorded[0].document_id, session.document_id().as_str());
    drop(recorded);

    // Unblocked commands still execute normally.
    let bold_id = CommandId::new("text.bold").expect("valid command id");
    assert!(session.can_execute(&bold_id).enabled);
    session
        .execute_command(CommandRequest::new(bold_id, serde_json::Value::Null))
        .expect("unblocked command executes");
}

#[test]
fn set_sandbox_loader_replaces_session_loader() {
    use std::sync::Arc;

    use rocx_sandbox::SandboxedDocumentLoader;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let custom_loader = Arc::new(SandboxedDocumentLoader::with_worker_exe(PathBuf::from(
        "custom-sandbox-worker.exe",
    )));
    session.set_sandbox_loader(Arc::clone(&custom_loader));
    assert!(Arc::ptr_eq(session.sandbox_loader(), &custom_loader));
}

#[test]
fn open_bytes_with_policy_loads_builtin_formats_without_binding_source_path() {
    use rocx_contracts::CommandId;
    use rocx_sandbox::SandboxPolicy;

    use crate::CommandRequest;

    let mut source = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    source
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Android SAF payload" }),
        ))
        .expect("insert text");

    let docx_bytes = source
        .save_to_bytes(FormatId::Docx)
        .expect("save docx bytes");
    let md_bytes = source
        .save_to_bytes(FormatId::Markdown)
        .expect("save md bytes");
    let odt_bytes = source.save_to_bytes(FormatId::Odt).expect("save odt bytes");
    let txt_bytes = source
        .export_to_bytes(FormatId::PlainText)
        .expect("export txt bytes");

    let mut target = EditorSession::new_blank(SessionConfig::default()).expect("target session");

    // .docx detected via magic bytes with display_name preserved and no source_path.
    target
        .open_bytes(&docx_bytes, Some("contract.docx"), None)
        .expect("open docx bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(
        target.lifecycle().display_name.as_deref(),
        Some("contract.docx")
    );
    assert_eq!(target.lifecycle().opened_format, FormatId::Docx);
    assert!(!target.lifecycle().lossy_source);
    assert!(!target.lifecycle().dirty);
    assert!(target.requires_save_as());

    // .md resolved from display_name extension when extension_hint is omitted.
    target
        .open_bytes_with_policy(
            &md_bytes,
            Some("notes.md"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect("open md bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(target.lifecycle().display_name.as_deref(), Some("notes.md"));
    assert_eq!(target.lifecycle().opened_format, FormatId::Markdown);
    assert!(!target.lifecycle().lossy_source);

    // .odt detected via magic bytes with explicit extension_hint.
    target
        .open_bytes_with_policy(&odt_bytes, None, Some("odt"), &SandboxPolicy::standard())
        .expect("open odt bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert!(target.lifecycle().display_name.is_none());
    assert_eq!(target.lifecycle().opened_format, FormatId::Odt);
    assert!(!target.lifecycle().lossy_source);

    // .txt detected via extension_hint is marked lossy.
    target
        .open_bytes_with_policy(
            &txt_bytes,
            Some("readme"),
            Some(".txt"),
            &SandboxPolicy::standard(),
        )
        .expect("open txt bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(target.lifecycle().display_name.as_deref(), Some("readme"));
    assert_eq!(target.lifecycle().opened_format, FormatId::PlainText);
    assert!(target.lifecycle().lossy_source);
}

#[test]
fn open_bytes_with_policy_converts_dotx_and_supports_custom_format() {
    use std::sync::Arc;

    use rocx_io::{DocumentImporter, ImportResult, IoError};
    use rocx_sandbox::SandboxPolicy;

    struct CustomNoteImporter;
    impl DocumentImporter for CustomNoteImporter {
        fn format(&self) -> FormatId {
            FormatId::Custom(Arc::from("xnote"))
        }

        fn is_lossy(&self) -> bool {
            true
        }

        fn extensions(&self) -> &[&str] {
            &["xnote"]
        }

        fn import(&self, bytes: &[u8], _opts: &ImportOptions) -> Result<ImportResult, IoError> {
            let text =
                std::str::from_utf8(bytes).map_err(|e| IoError::InvalidInput(e.to_string()))?;
            let mut store = rocx_store::TreePackageStore::new(OoxmlPackage::new_blank());
            let p0 = store.body().index().paragraphs()[0];
            store
                .transact_story(
                    StoryScope::Body,
                    &[TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: text.to_owned(),
                    }],
                    TransactionOptions::default(),
                )
                .map_err(|e| IoError::InvalidInput(e.to_string()))?;
            Ok(ImportResult {
                package: store.package().clone(),
                format: self.format(),
                warnings: Vec::new(),
                lossy_source: true,
            })
        }
    }

    let dotx_bytes = OoxmlPackage::new_blank_template()
        .to_bytes()
        .expect("template bytes");
    let mut registry = FormatRegistry::with_builtin_codecs();
    registry.register_importer(Box::new(CustomNoteImporter));
    let mut target = EditorSession::new_blank(SessionConfig {
        format_registry: Some(Arc::new(registry)),
        ..SessionConfig::default()
    })
    .expect("target session");

    // .dotx template converts to untitled .docx document (clearing display_name).
    target
        .open_bytes_with_policy(
            &dotx_bytes,
            Some("Template.dotx"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect("open dotx bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert!(target.lifecycle().display_name.is_none());
    assert_eq!(target.lifecycle().opened_format, FormatId::Docx);
    assert!(!target.lifecycle().lossy_source);

    // Custom codec imports directly without worker spawn.
    target
        .open_bytes_with_policy(
            b"Custom note body",
            Some("memo.xnote"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect("open custom bytes");
    assert!(target.lifecycle().source_path.is_none());
    assert_eq!(
        target.lifecycle().display_name.as_deref(),
        Some("memo.xnote")
    );
    assert_eq!(
        target.lifecycle().opened_format,
        FormatId::Custom(Arc::from("xnote"))
    );
    assert!(target.lifecycle().lossy_source);
}

#[test]
fn open_bytes_with_policy_rejects_oversized_and_unrecognized_payloads() {
    use rocx_contracts::EngineError;
    use rocx_sandbox::SandboxPolicy;

    use crate::error::CommandError;

    let mut bounded = EditorSession::new_blank(SessionConfig {
        resource_limits: ResourceLimits {
            max_package_bytes: 32,
            ..ResourceLimits::DEFAULT
        },
        ..SessionConfig::default()
    })
    .expect("bounded session");

    let oversized = vec![b'a'; 33];
    let size_err = bounded
        .open_bytes_with_policy(
            &oversized,
            Some("too_big.txt"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect_err("oversized payload must fail");
    assert!(matches!(
        size_err,
        CommandError::Engine(EngineError::ResourceLimitExceeded(_))
    ));

    let bad_err = bounded
        .open_bytes_with_policy(
            b"\x00\x01\x02\x03",
            Some("mystery.bin"),
            None,
            &SandboxPolicy::standard(),
        )
        .expect_err("unrecognized format must fail");
    assert!(matches!(bad_err, CommandError::BadRequest(_)));
}

#[test]
fn save_to_bytes_clears_dirty_and_preserves_source_path() {
    use rocx_contracts::CommandId;

    use crate::CommandRequest;
    use crate::error::CommandError;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Byte save body" }),
        ))
        .expect("insert text");
    assert!(session.lifecycle().dirty);
    assert!(session.lifecycle().source_path.is_none());

    let docx_bytes = session
        .save_to_bytes(FormatId::Docx)
        .expect("save_to_bytes docx");
    assert!(docx_bytes.starts_with(b"PK\x03\x04"));
    assert!(!session.lifecycle().dirty);
    assert_eq!(
        session.lifecycle().saved_revision,
        session.store().revision()
    );
    assert!(session.lifecycle().source_path.is_none());

    // Non-editable format must be rejected.
    let non_editable = session
        .save_to_bytes(FormatId::Pdf)
        .expect_err("pdf is not editable for save_to_bytes");
    assert!(matches!(non_editable, CommandError::BadRequest(_)));

    // Lossy-sync save_to_bytes with equation clears dirty without setting source_path.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").expect("cmd"),
            serde_json::json!({ "linearText": "x+y=z" }),
        ))
        .expect("insert equation");
    assert!(session.lifecycle().dirty);
    let odt_bytes = session
        .save_to_bytes(FormatId::Odt)
        .expect("save_to_bytes odt");
    assert!(odt_bytes.starts_with(b"PK\x03\x04"));
    assert!(!session.lifecycle().dirty);
    assert!(session.lifecycle().source_path.is_none());
}

#[test]
fn export_to_bytes_supports_formats_and_enforces_policy_with_audit_events() {
    use std::sync::{Arc, Mutex};

    use rocx_contracts::{CommandId, EngineError};

    use crate::CommandRequest;
    use crate::error::CommandError;
    use crate::policy::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};

    struct RecordingSink(Mutex<Vec<AuditEvent>>);
    impl AuditSink for RecordingSink {
        fn record(&self, event: &AuditEvent) {
            self.0.lock().expect("lock sink").push(event.clone());
        }
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Export byte stream test" }),
        ))
        .expect("insert text");
    assert!(session.lifecycle().dirty);

    let pdf_bytes = session
        .export_to_bytes(FormatId::Pdf)
        .expect("export pdf bytes");
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let docx_bytes = session
        .export_to_bytes(FormatId::Docx)
        .expect("export docx bytes");
    assert!(docx_bytes.starts_with(b"PK\x03\x04"));

    let md_bytes = session
        .export_to_bytes(FormatId::Markdown)
        .expect("export md bytes");
    assert!(
        std::str::from_utf8(&md_bytes)
            .expect("utf8 md")
            .contains("Export byte stream test")
    );

    let html_bytes = session
        .export_to_bytes(FormatId::Html)
        .expect("export html bytes");
    assert!(
        std::str::from_utf8(&html_bytes)
            .expect("utf8 html")
            .contains("Export byte stream test")
    );
    // Non-destructive export keeps dirty state unchanged.
    assert!(session.lifecycle().dirty);

    let sink = Arc::new(RecordingSink(Mutex::new(Vec::new())));
    session.set_audit_sink(Some(Arc::clone(&sink) as Arc<dyn AuditSink>));
    let mut policy = SessionPolicy {
        require_audit_logging: true,
        ..SessionPolicy::default()
    };
    policy.disabled_export_formats.insert("PDF".to_owned());
    session.set_policy(policy);

    let blocked = session
        .export_to_bytes(FormatId::Pdf)
        .expect_err("policy must block pdf export");
    assert!(matches!(
        blocked,
        CommandError::Engine(EngineError::SecurityViolation(_))
    ));

    let _ = session
        .export_to_bytes(FormatId::Html)
        .expect("unblocked html export succeeds");

    let events = sink.0.lock().expect("read sink");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, AuditEventKind::PolicyBlockedCommand);
    assert_eq!(events[0].detail, "pdf");
    assert_eq!(events[0].document_id, session.document_id().as_str());
    assert_eq!(events[1].kind, AuditEventKind::DocumentExported);
    assert_eq!(events[1].detail, "html");
    assert_eq!(events[1].document_id, session.document_id().as_str());
}
