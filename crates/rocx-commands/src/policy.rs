//! Runtime session policy locks and generic audit event sink traits.

use std::collections::BTreeSet;
use std::path::PathBuf;

/// Runtime policy constraints applied to an [`crate::EditorSession`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionPolicy {
    /// Command identifiers blocked from execution in this session (for example `"file.exportPdf"`).
    pub disabled_commands: BTreeSet<String>,
    /// Export format identifiers blocked in this session (for example `"pdf"` or `"html"`).
    pub disabled_export_formats: BTreeSet<String>,
    /// When `true`, external network endpoints (such as remote proofing) are disallowed.
    pub block_external_network: bool,
    /// Optional mandatory watermark text enforced for the session.
    pub locked_watermark: Option<String>,
    /// Optional mandatory template path enforced for new documents.
    pub mandatory_template_path: Option<PathBuf>,
    /// When `true`, compliance-relevant actions must emit events to the active [`AuditSink`].
    pub require_audit_logging: bool,
    /// When `true`, IT-managed compliance packs cannot be disabled by user toggles.
    pub lock_managed_compliance: bool,
    /// When `true`, installing or removing user compliance packs is blocked by policy.
    pub block_user_compliance_packs: bool,
}

impl SessionPolicy {
    /// Returns `true` when `command_id` is blocked by [`Self::disabled_commands`].
    #[must_use]
    pub fn is_command_blocked(&self, command_id: &str) -> bool {
        let candidate = command_id.trim();
        if self.locked_watermark.is_some() && candidate.eq_ignore_ascii_case("insert.watermark") {
            return true;
        }
        if self.block_user_compliance_packs
            && (candidate.eq_ignore_ascii_case("proof.installCompliancePack")
                || candidate.eq_ignore_ascii_case("proof.removeCompliancePack"))
        {
            return true;
        }
        !candidate.is_empty()
            && self
                .disabled_commands
                .iter()
                .any(|blocked| blocked.trim().eq_ignore_ascii_case(candidate))
    }

    /// Returns `true` when `format_id` is blocked by [`Self::disabled_export_formats`].
    #[must_use]
    pub fn is_export_format_blocked(&self, format_id: &str) -> bool {
        let candidate = format_id.trim();
        !candidate.is_empty()
            && self
                .disabled_export_formats
                .iter()
                .any(|blocked| blocked.trim().eq_ignore_ascii_case(candidate))
    }

    /// Returns `true` when any restriction or lock is configured on this policy.
    #[must_use]
    pub fn is_restrictive(&self) -> bool {
        !self.disabled_commands.is_empty()
            || !self.disabled_export_formats.is_empty()
            || self.block_external_network
            || self.locked_watermark.is_some()
            || self.mandatory_template_path.is_some()
            || self.require_audit_logging
            || self.lock_managed_compliance
            || self.block_user_compliance_packs
    }
}

/// Classification of auditable events emitted by [`crate::EditorSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditEventKind {
    /// Document redaction was applied.
    RedactionApplied,
    /// Privacy metadata scrub ran on the document.
    PrivacyScrubApplied,
    /// Document was exported to an external file or artifact.
    DocumentExported,
    /// Document protection or encryption state changed.
    ProtectionChanged,
    /// A command invocation was blocked by [`SessionPolicy`].
    PolicyBlockedCommand,
    /// Extension-defined custom audit category.
    Custom(String),
}

/// Structured audit record emitted to an [`AuditSink`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    /// Event category.
    pub kind: AuditEventKind,
    /// Session document identifier associated with the event.
    pub document_id: String,
    /// Concise non-secret detail string (for example command or format identifier).
    pub detail: String,
}

/// Sink receiving audit events emitted during an [`crate::EditorSession`].
pub trait AuditSink: Send + Sync {
    /// Records one [`AuditEvent`]. Implementations must never panic.
    fn record(&self, event: &AuditEvent);

    /// Confirms durable recording. Best-effort sinks cannot satisfy required logging.
    fn record_required(&self, _event: &AuditEvent) -> Result<(), String> {
        Err("audit sink cannot confirm persistence".to_owned())
    }
}
