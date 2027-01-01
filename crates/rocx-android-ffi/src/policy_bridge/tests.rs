use std::sync::{Arc, Mutex};

use rocx_commands::{AuditEvent, AuditEventKind, AuditSink};

use super::{AndroidAuditRecord, AndroidAuditSink, AndroidAuditSinkAdapter, AndroidPolicyConfig};

struct CapturingSink {
    records: Arc<Mutex<Vec<AndroidAuditRecord>>>,
}

impl AndroidAuditSink for CapturingSink {
    fn record(&self, event: AndroidAuditRecord) {
        self.records.lock().expect("lock").push(event);
    }
}

#[test]
fn converts_policy_config_and_forwards_audit_events() {
    let cfg = AndroidPolicyConfig {
        disabled_commands: vec![" file.exportPdf ".to_owned(), String::new()],
        disabled_export_formats: vec!["pdf".to_owned(), "html".to_owned()],
        block_external_network: true,
        locked_watermark: Some("  CONFIDENTIAL  ".to_owned()),
        mandatory_template_path: Some("  ".to_owned()),
        require_audit_logging: true,
        lock_managed_compliance_packs: true,
        block_user_compliance_packs: true,
        managed_compliance_pack_paths: vec![
            " /data/managed/a.json ".to_owned(),
            String::new(),
            "/data/managed/a.json".to_owned(),
        ],
    };
    let policy = cfg.to_session_policy();
    assert!(policy.is_command_blocked("file.exportPdf"));
    assert!(policy.is_export_format_blocked("PDF"));
    assert!(policy.block_external_network);
    assert_eq!(policy.locked_watermark.as_deref(), Some("CONFIDENTIAL"));
    assert!(policy.mandatory_template_path.is_none());
    assert!(policy.require_audit_logging);
    assert!(policy.lock_managed_compliance);
    assert!(policy.block_user_compliance_packs);
    assert_eq!(
        cfg.normalized_managed_compliance_paths(),
        vec![std::path::PathBuf::from("/data/managed/a.json")]
    );

    let captured = Arc::new(Mutex::new(Vec::new()));
    let adapter = AndroidAuditSinkAdapter::new(Box::new(CapturingSink {
        records: Arc::clone(&captured),
    }));
    adapter.record(&AuditEvent {
        kind: AuditEventKind::DocumentExported,
        document_id: "doc-1".to_owned(),
        detail: "docx".to_owned(),
    });
    adapter.record(&AuditEvent {
        kind: AuditEventKind::Custom("custom.event".to_owned()),
        document_id: "doc-2".to_owned(),
        detail: "ok".to_owned(),
    });

    let list = captured.lock().expect("lock");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].kind, "document_exported");
    assert_eq!(list[1].kind, "custom.event");
}
