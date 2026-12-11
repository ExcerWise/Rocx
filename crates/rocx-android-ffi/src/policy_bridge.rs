//! Enterprise policy configuration and audit-sink bridge for Android callers.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use rocx_commands::{AuditEvent, AuditEventKind, AuditSink, SessionPolicy};

/// Audit record emitted to the Android host callback when policy audit logging is active.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidAuditRecord {
    /// Stable event category identifier (for example `"document_exported"`).
    pub kind: String,
    /// Document identifier associated with the event.
    pub document_id: String,
    /// Non-secret contextual detail string (for example command or format identifier).
    pub detail: String,
}

/// Callback interface implemented in Kotlin to receive enterprise audit events.
#[uniffi::export(callback_interface)]
pub trait AndroidAuditSink: Send + Sync {
    /// Records one [`AndroidAuditRecord`]. Implementations must never throw or panic.
    fn record(&self, event: AndroidAuditRecord);
}

/// Runtime policy restrictions applied across documents created or opened by [`crate::AndroidAppRuntime`].
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct AndroidPolicyConfig {
    /// Command identifiers blocked from execution (for example `"file.exportPdf"`).
    pub disabled_commands: Vec<String>,
    /// Export format identifiers blocked from export (for example `"pdf"` or `"html"`).
    pub disabled_export_formats: Vec<String>,
    /// When `true`, external network endpoints are disallowed.
    pub block_external_network: bool,
    /// Optional mandatory watermark text enforced across documents.
    pub locked_watermark: Option<String>,
    /// Optional mandatory template path enforced for new documents.
    pub mandatory_template_path: Option<String>,
    /// When `true`, compliance-relevant actions emit records to [`AndroidAuditSink`].
    pub require_audit_logging: bool,
}

impl AndroidPolicyConfig {
    /// Converts this UniFFI policy record into an engine [`SessionPolicy`].
    #[must_use]
    pub fn to_session_policy(&self) -> SessionPolicy {
        let disabled_commands = normalize_set(&self.disabled_commands);
        let disabled_export_formats = normalize_set(&self.disabled_export_formats);
        let locked_watermark = self
            .locked_watermark
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let mandatory_template_path = self
            .mandatory_template_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        SessionPolicy {
            disabled_commands,
            disabled_export_formats,
            block_external_network: self.block_external_network,
            locked_watermark,
            mandatory_template_path,
            require_audit_logging: self.require_audit_logging,
        }
    }
}

fn normalize_set(items: &[String]) -> BTreeSet<String> {
    items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Adapter forwarding [`rocx_commands::AuditSink`] events into an [`AndroidAuditSink`] callback.
pub struct AndroidAuditSinkAdapter {
    inner: Arc<dyn AndroidAuditSink>,
}

impl AndroidAuditSinkAdapter {
    /// Wraps a Kotlin [`AndroidAuditSink`] callback as an engine [`AuditSink`].
    #[must_use]
    pub fn new(inner: Box<dyn AndroidAuditSink>) -> Self {
        Self {
            inner: Arc::from(inner),
        }
    }
}

impl AuditSink for AndroidAuditSinkAdapter {
    fn record(&self, event: &AuditEvent) {
        let record = AndroidAuditRecord {
            kind: audit_kind_label(&event.kind).to_owned(),
            document_id: event.document_id.clone(),
            detail: event.detail.clone(),
        };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.inner.record(record);
        }));
    }
}

fn audit_kind_label(kind: &AuditEventKind) -> &str {
    match kind {
        AuditEventKind::RedactionApplied => "redaction_applied",
        AuditEventKind::PrivacyScrubApplied => "privacy_scrub_applied",
        AuditEventKind::DocumentExported => "document_exported",
        AuditEventKind::ProtectionChanged => "protection_changed",
        AuditEventKind::PolicyBlockedCommand => "policy_blocked_command",
        AuditEventKind::Custom(label) => label.as_str(),
    }
}

#[cfg(test)]
mod tests {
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
        };
        let policy = cfg.to_session_policy();
        assert!(policy.is_command_blocked("file.exportPdf"));
        assert!(policy.is_export_format_blocked("PDF"));
        assert!(policy.block_external_network);
        assert_eq!(policy.locked_watermark.as_deref(), Some("CONFIDENTIAL"));
        assert!(policy.mandatory_template_path.is_none());
        assert!(policy.require_audit_logging);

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
}
