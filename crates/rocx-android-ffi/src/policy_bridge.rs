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
    /// When `true`, IT-managed compliance packs cannot be disabled or bypassed by users.
    pub lock_managed_compliance_packs: bool,
    /// When `true`, user-installed compliance pack mutations are blocked.
    pub block_user_compliance_packs: bool,
    /// Optional absolute paths to staged IT-managed compliance pack JSON files.
    pub managed_compliance_pack_paths: Vec<String>,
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
            lock_managed_compliance: self.lock_managed_compliance_packs,
            block_user_compliance_packs: self.block_user_compliance_packs,
        }
    }

    /// Returns trimmed, non-empty, deduplicated staged managed compliance pack paths.
    #[must_use]
    pub fn normalized_managed_compliance_paths(&self) -> Vec<PathBuf> {
        normalize_set(&self.managed_compliance_pack_paths)
            .into_iter()
            .map(PathBuf::from)
            .collect()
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
mod tests;
