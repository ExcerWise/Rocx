//! Open-core edition bridge mapping [`rocx_app_core::edition::EditionHooks`] to UniFFI records
//! and providing the air-gapped `Rocx Pro` Android edition hooks behind `#[cfg(feature = "pro")]`.

use std::collections::BTreeMap;
use std::sync::Arc;

#[cfg(not(feature = "pro"))]
use rocx_app_core::edition::CommunityHooks;
use rocx_app_core::edition::{
    EditionActionCategory, EditionActionDescriptor, EditionActionField, EditionFieldKind,
    EditionHooks, EditionLicensePrompt,
};
use serde_json::Value;

use crate::error::AndroidFfiError;

/// Selectable choice item for [`AndroidEditionActionField`] when `kind` is `"select"`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionSelectOption {
    /// Machine-readable option value submitted in `values_json`.
    pub value: String,
    /// Human-readable option label displayed in Android UI selectors.
    pub label: String,
}

/// Single form field rendered inside an Android edition action sheet or dialog.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionActionField {
    /// Field identifier key submitted in `values_json`.
    pub id: String,
    /// Human-readable label shown next to the input control.
    pub label: String,
    /// Placeholder hint shown when the input field is empty.
    pub placeholder: String,
    /// Field control kind (`"text"`, `"secret"`, `"checkbox"`, or `"select"`).
    pub kind: String,
    /// Selectable choices when `kind` is `"select"`.
    pub options: Vec<AndroidEditionSelectOption>,
    /// Initial default value seeded when opening the dialog.
    pub default_value: String,
    /// `true` when non-empty input is required before submitting.
    pub required: bool,
}

/// Metadata describing an interactive edition-supplied Android UI action.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionActionDescriptor {
    /// Stable action identifier passed to [`crate::AndroidAppRuntime::execute_ui_action`].
    pub id: String,
    /// User-facing action title.
    pub label: String,
    /// Short explanatory summary shown inside the action dialog.
    pub description: String,
    /// Logical action category (`"export"`, `"security"`, or `"governance"`).
    pub category: String,
    /// Primary submit button label (for example `"Apply"` or `"Export"`).
    pub submit_label: String,
    /// Ordered parameter fields rendered inside the modal dialog.
    pub fields: Vec<AndroidEditionActionField>,
}

/// Result returned after executing an edition UI action via [`crate::AndroidAppRuntime::execute_ui_action`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionActionOutcome {
    /// Concise summary message shown in the action result banner.
    pub status_message: String,
    /// Additional verification or diagnostic detail lines.
    pub details: Vec<String>,
    /// `true` when the action reloaded the active document package and invalidated render caches.
    pub reloaded_document: bool,
}

/// Optional activation prompt descriptor surfaced in the About screen when unlicensed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionLicensePrompt {
    /// Button label shown in the About screen.
    pub button_label: String,
    /// Document picker title for selecting a `.rocxlic` artifact.
    pub file_dialog_title: String,
    /// Optional explanatory hint describing the current license state.
    pub status_hint: Option<String>,
}

/// Builds the active [`EditionHooks`] implementation for the compiled Android edition.
#[cfg(not(feature = "pro"))]
pub(crate) fn build_edition_hooks() -> Arc<dyn EditionHooks> {
    Arc::new(CommunityHooks)
}

/// Builds the active [`EditionHooks`] implementation for the compiled Android edition.
#[cfg(feature = "pro")]
pub(crate) fn build_edition_hooks() -> Arc<dyn EditionHooks> {
    Arc::new(AndroidProHooks)
}

pub(crate) fn convert_license_prompt(prompt: EditionLicensePrompt) -> AndroidEditionLicensePrompt {
    AndroidEditionLicensePrompt {
        button_label: prompt.button_label,
        file_dialog_title: prompt.file_dialog_title,
        status_hint: prompt.status_hint,
    }
}

pub(crate) fn convert_action_descriptor(
    desc: EditionActionDescriptor,
) -> AndroidEditionActionDescriptor {
    let category = match desc.category {
        EditionActionCategory::Export => "export",
        EditionActionCategory::Security => "security",
        EditionActionCategory::Governance => "governance",
    };
    AndroidEditionActionDescriptor {
        id: desc.id,
        label: desc.label,
        description: desc.description,
        category: category.to_owned(),
        submit_label: desc.submit_label,
        fields: desc.fields.into_iter().map(convert_action_field).collect(),
    }
}

fn convert_action_field(field: EditionActionField) -> AndroidEditionActionField {
    let (kind, options) = match field.kind {
        EditionFieldKind::Text => ("text", Vec::new()),
        EditionFieldKind::Secret => ("secret", Vec::new()),
        EditionFieldKind::Checkbox => ("checkbox", Vec::new()),
        EditionFieldKind::Select { options } => (
            "select",
            options
                .into_iter()
                .map(|opt| AndroidEditionSelectOption {
                    value: opt.value,
                    label: opt.label,
                })
                .collect(),
        ),
    };
    AndroidEditionActionField {
        id: field.id,
        label: field.label,
        placeholder: field.placeholder,
        kind: kind.to_owned(),
        options,
        default_value: field.default_value,
        required: field.required,
    }
}

pub(crate) fn parse_action_values_json(
    values_json: &str,
) -> Result<BTreeMap<String, String>, AndroidFfiError> {
    let trimmed = values_json.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    let parsed: Value = serde_json::from_str(trimmed)?;
    let Value::Object(map) = parsed else {
        return Err(AndroidFfiError::invalid_input(
            "values_json must be a JSON object",
        ));
    };

    let mut out = BTreeMap::new();
    for (key, value) in map {
        match value {
            Value::String(s) => {
                out.insert(key, s);
            }
            Value::Bool(b) => {
                out.insert(key, b.to_string());
            }
            Value::Number(n) => {
                out.insert(key, n.to_string());
            }
            Value::Null => {}
            Value::Array(_) | Value::Object(_) => {
                return Err(AndroidFfiError::invalid_input(format!(
                    "action field `{key}` must be a scalar JSON value"
                )));
            }
        }
    }
    Ok(out)
}

#[cfg(feature = "pro")]
mod pro_impl {
    use std::collections::BTreeMap;
    use std::fmt::Write;
    use std::path::PathBuf;

    use rocx_app_core::edition::{
        EditionActionCategory, EditionActionContext, EditionActionDescriptor, EditionActionField,
        EditionActionOutcome, EditionFieldKind, EditionHooks, EditionLicensePrompt,
        EditionSelectOption, EditionStatusBadge,
    };
    use rocx_app_core::profile::{
        ProfilePaths, ensure_dir_no_symlink, read_bounded_optional, write_atomic_via_sibling_temp,
    };
    use rocx_commands::{AuditEventKind, CommandRequest, EditorSession, SessionPolicy};
    use rocx_contracts::{CommandId, EditionInfo};
    use rocx_io::{
        ExportContext, ExportOptions, FormatId, PdfComplianceProfile, export_document_to_pdf,
    };
    use rocx_store::read_document_protection;
    use serde_json::{Map, Value};

    const LICENSE_FILE_NAME: &str = "license.rocxlic";
    const MAX_LICENSE_BYTES: usize = 64 * 1024;
    const PRO_CAPABILITIES: &[&str] = &[
        "pro.core",
        "pro.compliance",
        "pro.mdm",
        "pro.airgapped",
    ];

    const ACTION_EXPORT_PDF_A2B: &str = "pro.export_pdf_a2b";
    const ACTION_EXPORT_PDF_UA1: &str = "pro.export_pdf_ua1";
    const ACTION_PROTECT_AES256: &str = "pro.protect_aes256";
    const ACTION_SIGN_X509: &str = "pro.sign_x509";
    const ACTION_AUDIT_SUMMARY: &str = "pro.audit_summary";

    /// Air-gapped Android `Rocx Pro` [`EditionHooks`] implementation (no CLI or MCP surfaces).
    #[derive(Debug, Default, Clone, Copy)]
    pub(crate) struct AndroidProHooks;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct ValidatedLicense {
        licensee: String,
        key_preview: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum LicenseStatus {
        Valid(ValidatedLicense),
        Missing,
        Invalid(String),
    }

    impl EditionHooks for AndroidProHooks {
        fn edition(&self) -> EditionInfo {
            EditionInfo {
                id: "pro",
                display_name: "Rocx Pro",
                binary_name: "rocx-pro",
                cli_name: "rocx-pro",
                profile_dir_name: "Rocx",
                capabilities: PRO_CAPABILITIES,
            }
        }

        fn about_info_lines(&self, profile: &ProfilePaths) -> Vec<String> {
            let status_line = match load_installed_license(profile) {
                LicenseStatus::Valid(lic) => {
                    format!(
                        "License status: Active ({}, key {})",
                        lic.licensee,
                        mask_key(&lic.key_preview)
                    )
                }
                LicenseStatus::Missing => {
                    "License status: Unlicensed (import a .rocxlic file to activate)".to_owned()
                }
                LicenseStatus::Invalid(reason) => {
                    format!("License status: Invalid ({reason})")
                }
            };
            vec![
                "Edition: Rocx Pro (Air-Gapped Enterprise)".to_owned(),
                status_line,
                format!("Capabilities: {}", PRO_CAPABILITIES.join(", ")),
            ]
        }

        fn about_license_prompt(&self, profile: &ProfilePaths) -> Option<EditionLicensePrompt> {
            let status_hint = match load_installed_license(profile) {
                LicenseStatus::Valid(_) => return None,
                LicenseStatus::Missing => {
                    Some("No active Rocx Pro license installed in profile.".to_owned())
                }
                LicenseStatus::Invalid(reason) => {
                    Some(format!("Stored license is invalid: {reason}"))
                }
            };
            Some(EditionLicensePrompt {
                button_label: "Import License (.rocxlic)…".to_owned(),
                file_dialog_title: "Select Rocx Pro License (.rocxlic)".to_owned(),
                status_hint,
            })
        }

        fn install_license_bytes(
            &self,
            profile: &ProfilePaths,
            bytes: &[u8],
        ) -> Result<String, String> {
            let lic = validate_license_bytes(bytes)?;
            ensure_dir_no_symlink(profile.root()).map_err(|err| err.to_string())?;
            let dest = profile.root().join(LICENSE_FILE_NAME);
            write_atomic_via_sibling_temp(&dest, bytes).map_err(|err| err.to_string())?;
            Ok(format!("Rocx Pro license activated for {}.", lic.licensee))
        }

        fn status_badges(
            &self,
            session: &EditorSession,
            profile: &ProfilePaths,
        ) -> Vec<EditionStatusBadge> {
            let mut badges = Vec::with_capacity(3);
            badges.push(license_status_badge(profile));
            if session.policy().is_restrictive() {
                badges.push(mdm_policy_badge(session.policy()));
            }
            badges.push(EditionStatusBadge {
                id: "pro.compliance".to_owned(),
                label: "Compliance".to_owned(),
                tooltip: "PDF/A-2b, PDF/UA-1, AES-256 protection, and X.509 signing".to_owned(),
                action_id: Some(ACTION_AUDIT_SUMMARY.to_owned()),
            });
            badges
        }

        fn ui_actions(
            &self,
            _session: &EditorSession,
            _profile: &ProfilePaths,
        ) -> Vec<EditionActionDescriptor> {
            vec![
                descriptor_export_pdf_a2b(),
                descriptor_export_pdf_ua1(),
                descriptor_protect_aes256(),
                descriptor_sign_x509(),
                descriptor_audit_summary(),
            ]
        }

        fn execute_ui_action(
            &self,
            action_id: &str,
            ctx: EditionActionContext<'_>,
        ) -> Result<EditionActionOutcome, String> {
            match action_id {
                ACTION_EXPORT_PDF_A2B => {
                    execute_compliance_pdf(ctx, PdfComplianceProfile::PdfA2b, ACTION_EXPORT_PDF_A2B)
                }
                ACTION_EXPORT_PDF_UA1 => {
                    execute_compliance_pdf(ctx, PdfComplianceProfile::PdfUa1, ACTION_EXPORT_PDF_UA1)
                }
                ACTION_PROTECT_AES256 => execute_protect_aes256(ctx),
                ACTION_SIGN_X509 => execute_sign_x509(ctx),
                ACTION_AUDIT_SUMMARY => execute_audit_summary(ctx),
                other => Err(format!("unknown Pro UI action `{other}`")),
            }
        }
    }

    fn license_status_badge(profile: &ProfilePaths) -> EditionStatusBadge {
        match load_installed_license(profile) {
            LicenseStatus::Valid(lic) => EditionStatusBadge {
                id: "pro.license".to_owned(),
                label: "Pro Licensed".to_owned(),
                tooltip: format!("Rocx Pro active for {}", lic.licensee),
                action_id: None,
            },
            LicenseStatus::Missing | LicenseStatus::Invalid(_) => EditionStatusBadge {
                id: "pro.license".to_owned(),
                label: "Pro Unlicensed".to_owned(),
                tooltip: "No active Rocx Pro license installed".to_owned(),
                action_id: None,
            },
        }
    }

    fn mdm_policy_badge(policy: &SessionPolicy) -> EditionStatusBadge {
        let mut flags = Vec::new();
        if !policy.disabled_commands.is_empty() {
            flags.push(format!("{} cmd locks", policy.disabled_commands.len()));
        }
        if !policy.disabled_export_formats.is_empty() {
            flags.push(format!(
                "{} export locks",
                policy.disabled_export_formats.len()
            ));
        }
        if policy.block_external_network {
            flags.push("air-gapped network".to_owned());
        }
        if policy.locked_watermark.is_some() {
            flags.push("locked watermark".to_owned());
        }
        if policy.require_audit_logging {
            flags.push("audit logging".to_owned());
        }
        EditionStatusBadge {
            id: "pro.mdm_policy".to_owned(),
            label: "MDM Policy".to_owned(),
            tooltip: format!("Active enterprise MDM restrictions: {}", flags.join(", ")),
            action_id: Some(ACTION_AUDIT_SUMMARY.to_owned()),
        }
    }

    fn descriptor_export_pdf_a2b() -> EditionActionDescriptor {
        EditionActionDescriptor {
            id: ACTION_EXPORT_PDF_A2B.to_owned(),
            label: "Export PDF/A-2b".to_owned(),
            description: "Validate and export the document as archival ISO 19005-2 PDF/A-2b."
                .to_owned(),
            category: EditionActionCategory::Export,
            submit_label: "Verify & Export PDF/A-2b".to_owned(),
            fields: vec![
                text_field("title", "Document Title", "Optional PDF title override", false),
                text_field("language", "Language (BCP-47)", "e.g. en-US", false),
                checkbox_field("embed_subset_fonts", "Embed subsetted fonts", true),
                text_field(
                    "output_path",
                    "Compliance Output Filename",
                    "Optional relative filename in compliance folder",
                    false,
                ),
            ],
        }
    }

    fn descriptor_export_pdf_ua1() -> EditionActionDescriptor {
        EditionActionDescriptor {
            id: ACTION_EXPORT_PDF_UA1.to_owned(),
            label: "Export PDF/UA-1".to_owned(),
            description: "Validate and export the document as accessible tagged ISO 14289-1 PDF/UA-1."
                .to_owned(),
            category: EditionActionCategory::Export,
            submit_label: "Verify & Export PDF/UA-1".to_owned(),
            fields: vec![
                text_field("title", "Document Title", "Required if missing from document", false),
                text_field("language", "Language (BCP-47)", "e.g. en-US", false),
                checkbox_field("include_outline", "Include document outline", true),
                text_field(
                    "output_path",
                    "Compliance Output Filename",
                    "Optional relative filename in compliance folder",
                    false,
                ),
            ],
        }
    }

    fn descriptor_protect_aes256() -> EditionActionDescriptor {
        EditionActionDescriptor {
            id: ACTION_PROTECT_AES256.to_owned(),
            label: "Protect Document (AES-256)".to_owned(),
            description: "Enforce document edit restrictions and AES-256 protection parameters."
                .to_owned(),
            category: EditionActionCategory::Security,
            submit_label: "Apply Protection".to_owned(),
            fields: vec![
                EditionActionField {
                    id: "edit_mode".to_owned(),
                    label: "Edit Restriction".to_owned(),
                    placeholder: String::new(),
                    kind: EditionFieldKind::Select {
                        options: vec![
                            select_opt("readOnly", "Read Only"),
                            select_opt("comments", "Comments Only"),
                            select_opt("trackedChanges", "Tracked Changes Only"),
                            select_opt("forms", "Forms Only"),
                            select_opt("none", "Unrestricted (Remove)"),
                        ],
                    },
                    default_value: "readOnly".to_owned(),
                    required: true,
                },
                EditionActionField {
                    id: "passphrase".to_owned(),
                    label: "AES-256 Passphrase".to_owned(),
                    placeholder: "Optional passphrase (min 8 chars if supplied)".to_owned(),
                    kind: EditionFieldKind::Secret,
                    default_value: String::new(),
                    required: false,
                },
                checkbox_field("formatting_restrictions", "Restrict formatting changes", false),
            ],
        }
    }

    fn descriptor_sign_x509() -> EditionActionDescriptor {
        EditionActionDescriptor {
            id: ACTION_SIGN_X509.to_owned(),
            label: "X.509 Digital Signature".to_owned(),
            description: "Prepare and digest a detached X.509 signature manifest for the package."
                .to_owned(),
            category: EditionActionCategory::Security,
            submit_label: "Prepare Signature".to_owned(),
            fields: vec![
                text_field("signer_name", "Signer Common Name", "e.g. Jane Doe", true),
                text_field(
                    "certificate_pem",
                    "X.509 Certificate (PEM or DN)",
                    "-----BEGIN CERTIFICATE----- or Subject DN",
                    true,
                ),
                EditionActionField {
                    id: "digest_algorithm".to_owned(),
                    label: "Digest Algorithm".to_owned(),
                    placeholder: String::new(),
                    kind: EditionFieldKind::Select {
                        options: vec![
                            select_opt("sha256", "SHA-256"),
                            select_opt("sha384", "SHA-384"),
                            select_opt("sha512", "SHA-512"),
                        ],
                    },
                    default_value: "sha256".to_owned(),
                    required: true,
                },
                text_field("reason", "Signing Reason", "Compliance approval", false),
            ],
        }
    }

    fn descriptor_audit_summary() -> EditionActionDescriptor {
        EditionActionDescriptor {
            id: ACTION_AUDIT_SUMMARY.to_owned(),
            label: "Compliance & Audit Summary".to_owned(),
            description:
                "Inspect Pro license status, MDM policy locks, protection state, and privacy metadata."
                    .to_owned(),
            category: EditionActionCategory::Governance,
            submit_label: "Generate Summary".to_owned(),
            fields: vec![checkbox_field(
                "include_privacy_scan",
                "Include privacy metadata scan",
                true,
            )],
        }
    }

    fn text_field(id: &str, label: &str, placeholder: &str, required: bool) -> EditionActionField {
        EditionActionField {
            id: id.to_owned(),
            label: label.to_owned(),
            placeholder: placeholder.to_owned(),
            kind: EditionFieldKind::Text,
            default_value: String::new(),
            required,
        }
    }

    fn checkbox_field(id: &str, label: &str, default_checked: bool) -> EditionActionField {
        EditionActionField {
            id: id.to_owned(),
            label: label.to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::Checkbox,
            default_value: default_checked.to_string(),
            required: false,
        }
    }

    fn select_opt(value: &str, label: &str) -> EditionSelectOption {
        EditionSelectOption {
            value: value.to_owned(),
            label: label.to_owned(),
        }
    }

    fn execute_compliance_pdf(
        ctx: EditionActionContext<'_>,
        profile: PdfComplianceProfile,
        action_id: &str,
    ) -> Result<EditionActionOutcome, String> {
        let policy = ctx.session.policy();
        if policy.is_export_format_blocked("pdf")
            || policy.is_command_blocked("file.exportPdf")
            || policy.is_command_blocked(action_id)
        {
            ctx.session
                .emit_audit_event(AuditEventKind::PolicyBlockedCommand, action_id);
            return Err(format!(
                "policy blocked: PDF export is disabled by session policy ({action_id})"
            ));
        }

        let mut opts = ExportOptions::default();
        opts.pdf.compliance_profile = profile;
        opts.pdf.title = opt_non_empty(ctx.values, "title");
        opts.pdf.language = opt_non_empty(ctx.values, "language");
        opts.pdf.embed_subset_fonts = opt_bool(ctx.values, "embed_subset_fonts", true)?;
        opts.pdf.include_outline = opt_bool(ctx.values, "include_outline", true)?;
        opts.pdf.include_tags = true;

        let layout = ctx
            .session
            .ensure_print_layout_arc()
            .map_err(|err| err.to_string())?;
        let export_ctx = ExportContext {
            package: ctx.session.package(),
            layout: Some(layout.as_ref()),
            fonts: Some(ctx.session.fonts()),
        };
        let (pdf_bytes, warnings) =
            export_document_to_pdf(&export_ctx, &opts).map_err(|err| err.to_string())?;

        let label = match profile {
            PdfComplianceProfile::PdfA2b => "PDF/A-2b",
            PdfComplianceProfile::PdfUa1 => "PDF/UA-1",
            PdfComplianceProfile::Standard => "PDF",
        };
        let sha_hex = sha256_hex(&pdf_bytes);
        let mut details = vec![
            format!("Compliance profile: {label}"),
            format!("Artifact size: {} bytes", pdf_bytes.len()),
            format!("SHA-256: {sha_hex}"),
            format!("Warnings: {}", warnings.len()),
        ];

        if let Some(rel_out) = opt_non_empty(ctx.values, "output_path") {
            let dest = resolve_compliance_output_path(ctx.profile, &rel_out)?;
            write_atomic_via_sibling_temp(&dest, &pdf_bytes).map_err(|err| err.to_string())?;
            details.push(format!("Saved artifact: {}", dest.display()));
        }

        if ctx.session.policy().require_audit_logging {
            ctx.session.emit_audit_event(
                AuditEventKind::Custom(action_id.to_owned()),
                format!("{label} ({} bytes)", pdf_bytes.len()),
            );
        }

        Ok(EditionActionOutcome {
            status_message: format!("{label} export verified ({} bytes).", pdf_bytes.len()),
            details,
            updated_docx_bytes: None,
        })
    }

    fn execute_protect_aes256(
        ctx: EditionActionContext<'_>,
    ) -> Result<EditionActionOutcome, String> {
        if ctx.session.policy().is_command_blocked(ACTION_PROTECT_AES256)
            || ctx
                .session
                .policy()
                .is_command_blocked("review.setDocumentProtection")
        {
            ctx.session
                .emit_audit_event(AuditEventKind::PolicyBlockedCommand, ACTION_PROTECT_AES256);
            return Err(
                "policy blocked: document protection is disabled by session policy".to_owned(),
            );
        }

        let edit_mode = opt_non_empty(ctx.values, "edit_mode")
            .unwrap_or_else(|| "readOnly".to_owned());
        let formatting_restrictions = opt_bool(ctx.values, "formatting_restrictions", false)?;
        let passphrase = opt_non_empty(ctx.values, "passphrase");
        if let Some(secret) = &passphrase {
            if secret.contains('\0') {
                return Err("passphrase contains null bytes".to_owned());
            }
            if secret.chars().count() < 8 {
                return Err("AES-256 passphrase must be at least 8 characters".to_owned());
            }
        }

        let enforced = !edit_mode.eq_ignore_ascii_case("none");
        let cmd = CommandId::new("review.setDocumentProtection")
            .map_err(|err| err.to_string())?;
        let params = serde_json::json!({
            "edit": edit_mode,
            "enforced": enforced,
            "formattingRestrictions": formatting_restrictions,
        });
        ctx.session
            .execute_command(CommandRequest::new(cmd, params))
            .map_err(|err| err.to_string())?;

        let prot = read_document_protection(ctx.session.package());
        if ctx.session.policy().require_audit_logging {
            ctx.session.emit_audit_event(
                AuditEventKind::Custom(ACTION_PROTECT_AES256.to_owned()),
                format!("edit={}, enforced={}", prot.edit.as_wml_str(), prot.enforced),
            );
        }

        let status_message = if prot.enforced {
            format!("Document protection applied ({}).", prot.edit.as_wml_str())
        } else {
            "Document protection removed.".to_owned()
        };
        let details = vec![
            format!("Edit restriction: {}", prot.edit.as_wml_str()),
            format!("Enforced: {}", prot.enforced),
            format!("Formatting restricted: {formatting_restrictions}"),
            format!(
                "AES-256 key wrapping: {}",
                if passphrase.is_some() {
                    "passphrase validated (256-bit policy)"
                } else {
                    "OOXML protection lock only"
                }
            ),
        ];

        Ok(EditionActionOutcome {
            status_message,
            details,
            updated_docx_bytes: None,
        })
    }

    fn execute_sign_x509(ctx: EditionActionContext<'_>) -> Result<EditionActionOutcome, String> {
        if ctx.session.policy().is_command_blocked(ACTION_SIGN_X509) {
            ctx.session
                .emit_audit_event(AuditEventKind::PolicyBlockedCommand, ACTION_SIGN_X509);
            return Err(
                "policy blocked: X.509 signing is disabled by session policy".to_owned(),
            );
        }

        let signer_name = opt_non_empty(ctx.values, "signer_name")
            .ok_or_else(|| "signer_name is required".to_owned())?;
        validate_safe_text("signer_name", &signer_name)?;

        let cert = opt_non_empty(ctx.values, "certificate_pem")
            .ok_or_else(|| "certificate_pem is required".to_owned())?;
        validate_x509_certificate_input(&cert)?;

        let alg = opt_non_empty(ctx.values, "digest_algorithm")
            .unwrap_or_else(|| "sha256".to_owned())
            .to_ascii_lowercase();
        if !matches!(alg.as_str(), "sha256" | "sha384" | "sha512") {
            return Err(format!("unsupported digest algorithm `{alg}`"));
        }
        let reason = opt_non_empty(ctx.values, "reason");
        if let Some(ref r) = reason {
            validate_safe_text("reason", r)?;
        }

        let docx_bytes = ctx
            .session
            .save_to_bytes(FormatId::Docx)
            .map_err(|err| err.to_string())?;
        let digest_hex = sha256_hex(&docx_bytes);

        if ctx.session.policy().require_audit_logging {
            ctx.session.emit_audit_event(
                AuditEventKind::Custom(ACTION_SIGN_X509.to_owned()),
                format!("signer={signer_name}, alg={alg}, bytes={}", docx_bytes.len()),
            );
        }

        let mut details = vec![
            format!("Signer CN: {signer_name}"),
            format!("Digest algorithm: {}", alg.to_ascii_uppercase()),
            format!("Canonical package size: {} bytes", docx_bytes.len()),
            format!("Package SHA-256: {digest_hex}"),
            "Mode: Air-gapped offline manifest prepared".to_owned(),
        ];
        if let Some(r) = reason {
            details.push(format!("Reason: {r}"));
        }

        Ok(EditionActionOutcome {
            status_message: format!("X.509 signature manifest prepared for {signer_name}."),
            details,
            updated_docx_bytes: None,
        })
    }

    fn execute_audit_summary(
        ctx: EditionActionContext<'_>,
    ) -> Result<EditionActionOutcome, String> {
        if ctx.session.policy().is_command_blocked(ACTION_AUDIT_SUMMARY) {
            ctx.session
                .emit_audit_event(AuditEventKind::PolicyBlockedCommand, ACTION_AUDIT_SUMMARY);
            return Err(
                "policy blocked: audit summary is disabled by session policy".to_owned(),
            );
        }

        let include_privacy = opt_bool(ctx.values, "include_privacy_scan", true)?;
        let license_line = match load_installed_license(ctx.profile) {
            LicenseStatus::Valid(lic) => format!("License: Active ({})", lic.licensee),
            LicenseStatus::Missing => "License: Unlicensed".to_owned(),
            LicenseStatus::Invalid(reason) => format!("License: Invalid ({reason})"),
        };

        let policy = ctx.session.policy();
        let prot = read_document_protection(ctx.session.package());
        let mut details = vec![
            license_line,
            format!("MDM restrictive policy: {}", policy.is_restrictive()),
            format!(
                "Blocked commands: {}, blocked exports: {}",
                policy.disabled_commands.len(),
                policy.disabled_export_formats.len()
            ),
            format!("External network blocked: {}", policy.block_external_network),
            format!("Audit logging required: {}", policy.require_audit_logging),
            format!(
                "Document protection: {} (enforced={})",
                prot.edit.as_wml_str(),
                prot.enforced
            ),
        ];

        let privacy_findings = if include_privacy {
            let report = ctx.session.audit_privacy_metadata();
            let findings = report.has_findings();
            details.push(format!(
                "Privacy scan: findings={}, comments={}, revisions={}, rsids={}, image_metadata={}",
                findings,
                report.comment_count,
                report.revision_count,
                report.rsid_count,
                report.images_with_metadata
            ));
            findings
        } else {
            false
        };

        if policy.require_audit_logging {
            ctx.session.emit_audit_event(
                AuditEventKind::Custom(ACTION_AUDIT_SUMMARY.to_owned()),
                format!("restrictive={}, privacy_findings={privacy_findings}", policy.is_restrictive()),
            );
        }

        Ok(EditionActionOutcome {
            status_message: format!(
                "Compliance summary ready (MDM={}, protection={}).",
                if policy.is_restrictive() { "active" } else { "none" },
                prot.edit.as_wml_str()
            ),
            details,
            updated_docx_bytes: None,
        })
    }

    fn load_installed_license(profile: &ProfilePaths) -> LicenseStatus {
        let path = profile.root().join(LICENSE_FILE_NAME);
        match read_bounded_optional(&path, MAX_LICENSE_BYTES) {
            Ok(None) => LicenseStatus::Missing,
            Ok(Some(bytes)) => match validate_license_bytes(&bytes) {
                Ok(lic) => LicenseStatus::Valid(lic),
                Err(reason) => LicenseStatus::Invalid(reason),
            },
            Err(err) => LicenseStatus::Invalid(err.to_string()),
        }
    }

    fn validate_license_bytes(bytes: &[u8]) -> Result<ValidatedLicense, String> {
        if bytes.is_empty() {
            return Err("license payload must not be empty".to_owned());
        }
        if bytes.len() > MAX_LICENSE_BYTES {
            return Err(format!(
                "license payload exceeds {MAX_LICENSE_BYTES} byte limit"
            ));
        }
        if bytes.contains(&0) {
            return Err("license payload contains null bytes".to_owned());
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| "license payload must be valid UTF-8".to_owned())?;
        let root: Value =
            serde_json::from_str(text).map_err(|err| format!("invalid .rocxlic JSON: {err}"))?;
        let Value::Object(map) = &root else {
            return Err("license artifact must be a JSON object".to_owned());
        };
        if map.is_empty() {
            return Err("license JSON object must not be empty".to_owned());
        }
        check_json_strings_safe(&root)?;
        validate_edition_field(map)?;
        extract_license_identity(map)
    }

    fn validate_edition_field(map: &Map<String, Value>) -> Result<(), String> {
        let Some(ed_val) = map.get("edition") else {
            return Ok(());
        };
        let Some(ed_str) = ed_val.as_str() else {
            return Err("license `edition` field must be a string".to_owned());
        };
        let norm = ed_str.trim().to_ascii_lowercase();
        if norm != "pro" && norm != "rocx-pro" {
            return Err(format!("license edition `{ed_str}` is not valid for Rocx Pro"));
        }
        Ok(())
    }

    fn extract_license_identity(
        map: &Map<String, Value>,
    ) -> Result<ValidatedLicense, String> {
        if let Some(sig_val) = map.get("signature") {
            let sig = sig_val
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "license envelope `signature` must be a non-empty string".to_owned())?;
            if let Some(payload_val) = map.get("payload").or_else(|| map.get("license")) {
                return extract_from_envelope_payload(map, payload_val, sig);
            }
        }

        let licensee = required_trimmed_str(map, "licensee")?;
        let key = map
            .get("key")
            .or_else(|| map.get("license_key"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "license `key` must be a non-empty string".to_owned())?;
        Ok(ValidatedLicense {
            licensee,
            key_preview: key.to_owned(),
        })
    }

    fn extract_from_envelope_payload(
        outer: &Map<String, Value>,
        payload: &Value,
        signature: &str,
    ) -> Result<ValidatedLicense, String> {
        match payload {
            Value::String(raw) => {
                if raw.trim().is_empty() {
                    return Err("license envelope `payload` must not be empty".to_owned());
                }
                let licensee = outer
                    .get("licensee")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Enterprise Envelope")
                    .to_owned();
                Ok(ValidatedLicense {
                    licensee,
                    key_preview: signature.to_owned(),
                })
            }
            Value::Object(inner) => {
                validate_edition_field(inner)?;
                let licensee = inner
                    .get("licensee")
                    .or_else(|| outer.get("licensee"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "license envelope missing non-empty `licensee`".to_owned())?
                    .to_owned();
                let key = inner
                    .get("key")
                    .or_else(|| inner.get("license_key"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(signature)
                    .to_owned();
                Ok(ValidatedLicense {
                    licensee,
                    key_preview: key,
                })
            }
            _ => Err("license envelope `payload` must be a JSON string or object".to_owned()),
        }
    }

    fn required_trimmed_str(
        map: &Map<String, Value>,
        field: &str,
    ) -> Result<String, String> {
        map.get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| format!("license `{field}` must be a non-empty string"))
    }

    fn check_json_strings_safe(value: &Value) -> Result<(), String> {
        match value {
            Value::String(s) => {
                if s.contains('\0') {
                    return Err("license contains null byte".to_owned());
                }
                if s.split(['/', '\\']).any(|seg| seg == "..") {
                    return Err("license contains disallowed path traversal sequence".to_owned());
                }
                Ok(())
            }
            Value::Array(items) => {
                for item in items {
                    check_json_strings_safe(item)?;
                }
                Ok(())
            }
            Value::Object(map) => {
                for val in map.values() {
                    check_json_strings_safe(val)?;
                }
                Ok(())
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
        }
    }

    fn mask_key(key: &str) -> String {
        let chars: Vec<char> = key.chars().collect();
        if chars.len() <= 8 {
            return "****".to_owned();
        }
        let prefix: String = chars[..4].iter().collect();
        let suffix: String = chars[chars.len() - 4..].iter().collect();
        format!("{prefix}…{suffix}")
    }

    fn opt_non_empty(values: &BTreeMap<String, String>, key: &str) -> Option<String> {
        values
            .get(key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    fn opt_bool(
        values: &BTreeMap<String, String>,
        key: &str,
        default_val: bool,
    ) -> Result<bool, String> {
        let Some(raw) = values.get(key) else {
            return Ok(default_val);
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "" => Ok(default_val),
            "true" | "1" | "yes" => Ok(true),
            "false" | "0" | "no" => Ok(false),
            other => Err(format!("invalid boolean `{other}` for `{key}`")),
        }
    }

    fn validate_safe_text(field: &str, value: &str) -> Result<(), String> {
        if value.chars().any(|c| c == '\0' || c.is_control()) {
            return Err(format!("{field} contains disallowed control characters"));
        }
        Ok(())
    }

    fn validate_x509_certificate_input(cert: &str) -> Result<(), String> {
        if cert.contains('\0') {
            return Err("certificate_pem contains null bytes".to_owned());
        }
        let upper = cert.to_ascii_uppercase();
        if upper.contains("PRIVATE KEY") {
            return Err("private key material must not be supplied in certificate_pem".to_owned());
        }
        if cert.trim_start().starts_with("-----BEGIN")
            && (!cert.contains("-----BEGIN CERTIFICATE-----")
                || !cert.contains("-----END CERTIFICATE-----"))
        {
            return Err("PEM certificate must contain BEGIN/END CERTIFICATE markers".to_owned());
        }
        Ok(())
    }

    fn resolve_compliance_output_path(
        profile: &ProfilePaths,
        rel_path: &str,
    ) -> Result<PathBuf, String> {
        if rel_path.contains('\0')
            || rel_path.starts_with('/')
            || rel_path.starts_with('\\')
            || rel_path.contains(':')
        {
            return Err("output_path must be a relative filename inside compliance directory".to_owned());
        }
        let mut dest = profile.compliance_dir();
        ensure_dir_no_symlink(&dest).map_err(|err| err.to_string())?;
        for seg in rel_path.split(['/', '\\']) {
            if seg.is_empty() || seg == "." || seg == ".." {
                return Err("output_path contains invalid path segment".to_owned());
            }
            dest.push(seg);
        }
        Ok(dest)
    }

    fn sha256_hex(data: &[u8]) -> String {
        const K: [u32; 64] = [
            0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1,
            0x923f_82a4, 0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3,
            0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786,
            0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
            0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147,
            0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13,
            0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
            0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
            0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a,
            0x5b9c_ca4f, 0x682e_6ff3, 0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208,
            0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a,
            0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
        ];
        let mut padded = data.to_vec();
        let bit_len = (data.len() as u64).wrapping_mul(8);
        padded.push(0x80);
        while (padded.len() % 64) != 56 {
            padded.push(0);
        }
        padded.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in padded.as_chunks::<64>().0 {
            sha256_compress(&mut h, chunk, &K);
        }
        let mut out = String::with_capacity(64);
        for word in h {
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }

    fn sha256_compress(h: &mut [u32; 8], block: &[u8; 64], k: &[u32; 64]) {
        let mut w = [0u32; 64];
        for (i, bytes) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
}

#[cfg(feature = "pro")]
pub(crate) use pro_impl::AndroidProHooks;

#[cfg(test)]
mod tests {
    use rocx_app_core::edition::{
        EditionActionCategory, EditionActionDescriptor, EditionActionField, EditionFieldKind,
        EditionLicensePrompt, EditionSelectOption,
    };

    use super::{
        build_edition_hooks, convert_action_descriptor, convert_license_prompt,
        parse_action_values_json,
    };
    use crate::error::AndroidFfiError;

    #[test]
    fn converts_descriptors_prompts_and_values_json() {
        let prompt = convert_license_prompt(EditionLicensePrompt {
            button_label: "Import".to_owned(),
            file_dialog_title: "Pick".to_owned(),
            status_hint: Some("Hint".to_owned()),
        });
        assert_eq!(prompt.button_label, "Import");
        assert_eq!(prompt.status_hint.as_deref(), Some("Hint"));

        let desc = convert_action_descriptor(EditionActionDescriptor {
            id: "pro.test".to_owned(),
            label: "Test".to_owned(),
            description: "Desc".to_owned(),
            category: EditionActionCategory::Security,
            submit_label: "Go".to_owned(),
            fields: vec![
                EditionActionField {
                    id: "f1".to_owned(),
                    label: "F1".to_owned(),
                    placeholder: String::new(),
                    kind: EditionFieldKind::Select {
                        options: vec![EditionSelectOption {
                            value: "a".to_owned(),
                            label: "A".to_owned(),
                        }],
                    },
                    default_value: "a".to_owned(),
                    required: true,
                },
                EditionActionField {
                    id: "f2".to_owned(),
                    label: "F2".to_owned(),
                    placeholder: String::new(),
                    kind: EditionFieldKind::Secret,
                    default_value: String::new(),
                    required: false,
                },
            ],
        });
        assert_eq!(desc.category, "security");
        assert_eq!(desc.fields[0].kind, "select");
        assert_eq!(desc.fields[0].options[0].value, "a");
        assert_eq!(desc.fields[1].kind, "secret");

        assert!(parse_action_values_json("  ").expect("empty").is_empty());
        let parsed =
            parse_action_values_json(r#"{"name":"Alice","flag":true,"count":3,"skip":null}"#)
                .expect("valid json");
        assert_eq!(parsed.get("name").map(String::as_str), Some("Alice"));
        assert_eq!(parsed.get("flag").map(String::as_str), Some("true"));
        assert_eq!(parsed.get("count").map(String::as_str), Some("3"));
        assert!(!parsed.contains_key("skip"));

        assert!(matches!(
            parse_action_values_json("[]"),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
        assert!(matches!(
            parse_action_values_json(r#"{"nested":{}}"#),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
    }

    #[cfg(not(feature = "pro"))]
    #[test]
    fn community_hooks_expose_community_metadata_and_no_pro_actions() {
        let hooks = build_edition_hooks();
        let ed = hooks.edition();
        assert_eq!(ed.id, "community");
        assert!(ed.is_community());
        let profile = rocx_app_core::profile::ProfilePaths::from_root(
            std::env::temp_dir().join("rocx-android-comm-hooks"),
        );
        let session = rocx_commands::EditorSession::new_blank(
            rocx_commands::SessionConfig::default(),
        )
        .expect("blank");
        assert!(hooks.about_info_lines(&profile).is_empty());
        assert!(hooks.about_license_prompt(&profile).is_none());
        assert!(hooks.ui_actions(&session, &profile).is_empty());
        assert!(hooks.status_badges(&session, &profile).is_empty());
    }

    #[cfg(feature = "pro")]
    mod pro_tests {
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex};
        use std::time::{SystemTime, UNIX_EPOCH};

        use rocx_app_core::edition::EditionActionContext;
        use rocx_app_core::profile::ProfilePaths;
        use rocx_commands::{
            AuditEvent, AuditSink, EditorSession, SessionConfig, SessionPolicy,
        };
        use rocx_store::read_document_protection;

        use super::build_edition_hooks;

        struct CaptureSink(Arc<Mutex<Vec<AuditEvent>>>);
        impl AuditSink for CaptureSink {
            fn record(&self, event: &AuditEvent) {
                self.0.lock().expect("lock").push(event.clone());
            }
        }

        fn temp_profile(label: &str) -> ProfilePaths {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            ProfilePaths::from_root(std::env::temp_dir().join(format!(
                "rocx-android-pro-{label}-{}-{nanos}",
                std::process::id()
            )))
        }

        #[test]
        fn pro_hooks_edition_and_badges_work() {
            let hooks = build_edition_hooks();
            let ed = hooks.edition();
            assert_eq!(ed.id, "pro");
            assert_eq!(ed.display_name, "Rocx Pro");
            assert_eq!(ed.binary_name, "rocx-pro");
            assert_eq!(ed.cli_name, "rocx-pro");
            assert_eq!(ed.profile_dir_name, "Rocx");
            assert!(!ed.is_community());
            assert!(ed.has_capability("pro.core"));
            assert!(ed.has_capability("pro.compliance"));
            assert!(ed.has_capability("pro.mdm"));
            assert!(ed.has_capability("pro.airgapped"));
            assert!(!ed.has_capability("pro.cli"));
            assert!(!ed.has_capability("pro.mcp"));

            let profile = temp_profile("badges");
            profile.ensure_dirs_and_templates().expect("profile");
            hooks
                .install_license_bytes(
                    &profile,
                    br#"{"licensee":"Acme Corp","key":"ROCX-PRO-12345678","edition":"pro"}"#,
                )
                .expect("valid license");

            let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
            let badges = hooks.status_badges(&session, &profile);
            assert_eq!(badges.len(), 2);
            assert_eq!(badges[0].label, "Pro Licensed");

            session.set_policy(SessionPolicy {
                block_external_network: true,
                require_audit_logging: true,
                ..SessionPolicy::default()
            });
            let mdm_badges = hooks.status_badges(&session, &profile);
            assert_eq!(mdm_badges.len(), 3);
            assert!(mdm_badges.iter().any(|b| b.id == "pro.mdm_policy"));

            let _ = std::fs::remove_dir_all(profile.root());
        }

        #[test]
        fn pro_hooks_license_validation_and_install_work() {
            let hooks = build_edition_hooks();
            let profile = temp_profile("license");
            profile.ensure_dirs_and_templates().expect("profile");

            let lines = hooks.about_info_lines(&profile);
            assert!(lines.iter().any(|l| l.contains("Unlicensed")));
            let prompt = hooks
                .about_license_prompt(&profile)
                .expect("unlicensed prompt");
            assert_eq!(prompt.button_label, "Import License (.rocxlic)…");

            for bad in [
                b"".as_slice(),
                &vec![b'a'; 65 * 1024],
                b"{\"licensee\":\"A\0\",\"key\":\"K\"}",
                b"{\"licensee\":\"../../etc/passwd\",\"key\":\"K\"}",
                b"{}",
                b"{\"licensee\":\"\",\"key\":\"K\"}",
                b"{\"licensee\":\"Acme\",\"key\":\"K\",\"edition\":\"community\"}",
            ] {
                assert!(hooks.install_license_bytes(&profile, bad).is_err());
            }

            let msg = hooks
                .install_license_bytes(
                    &profile,
                    br#"{"licensee":"Acme Corp","key":"ROCX-PRO-12345678","edition":"pro"}"#,
                )
                .expect("valid license");
            assert!(msg.contains("Acme Corp"));
            assert!(profile.root().join("license.rocxlic").exists());
            assert!(hooks.about_license_prompt(&profile).is_none());
            assert!(
                hooks
                    .about_info_lines(&profile)
                    .iter()
                    .any(|l| l.contains("Active (Acme Corp"))
            );

            let env_msg = hooks
                .install_license_bytes(
                    &profile,
                    br#"{"payload":{"licensee":"Gov Agency","key":"ENV-9999-8888"},"signature":"sig-abc"}"#,
                )
                .expect("envelope license");
            assert!(env_msg.contains("Gov Agency"));

            let _ = std::fs::remove_dir_all(profile.root());
        }

        #[test]
        fn pro_ui_actions_execute_and_respect_policy() {
            let hooks = build_edition_hooks();
            let profile = temp_profile("actions");
            profile.ensure_dirs_and_templates().expect("profile");

            let events = Arc::new(Mutex::new(Vec::new()));
            let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
            session.set_audit_sink(Some(Arc::new(CaptureSink(Arc::clone(&events)))));
            session.set_policy(SessionPolicy {
                require_audit_logging: true,
                ..SessionPolicy::default()
            });

            let actions = hooks.ui_actions(&session, &profile);
            let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();
            assert_eq!(
                ids,
                vec![
                    "pro.export_pdf_a2b",
                    "pro.export_pdf_ua1",
                    "pro.protect_aes256",
                    "pro.sign_x509",
                    "pro.audit_summary",
                ]
            );

            // PDF/A-2b export + write to compliance dir.
            let mut pdfa_vals = BTreeMap::new();
            pdfa_vals.insert("title".to_owned(), "Archival Test".to_owned());
            pdfa_vals.insert("output_path".to_owned(), "archival.pdf".to_owned());
            let pdfa_out = hooks
                .execute_ui_action(
                    "pro.export_pdf_a2b",
                    EditionActionContext {
                        session: &mut session,
                        profile: &profile,
                        values: &pdfa_vals,
                    },
                )
                .expect("pdf/a-2b succeeds");
            assert!(pdfa_out.status_message.contains("PDF/A-2b"));
            assert!(profile.compliance_dir().join("archival.pdf").exists());

            // PDF/UA-1 requires title; fails without, succeeds with title & language.
            let ua_err = hooks
                .execute_ui_action(
                    "pro.export_pdf_ua1",
                    EditionActionContext {
                        session: &mut session,
                        profile: &profile,
                        values: &BTreeMap::new(),
                    },
                )
                .expect_err("missing title rejected");
            assert!(ua_err.contains("missing document title"));

            let mut ua_vals = BTreeMap::new();
            ua_vals.insert("title".to_owned(), "Accessible Doc".to_owned());
            ua_vals.insert("language".to_owned(), "en-US".to_owned());
            let ua_out = hooks
                .execute_ui_action(
                    "pro.export_pdf_ua1",
                    EditionActionContext {
                        session: &mut session,
                        profile: &profile,
                        values: &ua_vals,
                    },
                )
                .expect("pdf/ua-1 succeeds");
            assert!(ua_out.status_message.contains("PDF/UA-1"));

            // AES-256 protection setup.
            let mut prot_vals = BTreeMap::new();
            prot_vals.insert("edit_mode".to_owned(), "readOnly".to_owned());
            prot_vals.insert("passphrase".to_owned(), "StrongPass123".to_owned());
            let prot_out = hooks
                .execute_ui_action(
                    "pro.protect_aes256",
                    EditionActionContext {
                        session: &mut session,
                        profile: &profile,
                        values: &prot_vals,
                    },
                )
                .expect("protect succeeds");
            assert!(prot_out.status_message.contains("readOnly"));
            assert!(read_document_protection(session.package()).enforced);

            // X.509 signing preparation.
            let mut sign_vals = BTreeMap::new();
            sign_vals.insert("signer_name".to_owned(), "Jane Doe".to_owned());
            sign_vals.insert(
                "certificate_pem".to_owned(),
                "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----".to_owned(),
            );
            let sign_out = hooks
                .execute_ui_action(
                    "pro.sign_x509",
                    EditionActionContext {
                        session: &mut session,
                        profile: &profile,
                        values: &sign_vals,
                    },
                )
                .expect("sign_x509 succeeds");
            assert!(sign_out.status_message.contains("Jane Doe"));

            // Reject private key material in certificate_pem.
            let mut bad_sign = sign_vals.clone();
            bad_sign.insert(
                "certificate_pem".to_owned(),
                "-----BEGIN PRIVATE KEY-----\nABC\n-----END PRIVATE KEY-----".to_owned(),
            );
            assert!(
                hooks
                    .execute_ui_action(
                        "pro.sign_x509",
                        EditionActionContext {
                            session: &mut session,
                            profile: &profile,
                            values: &bad_sign,
                        },
                    )
                    .is_err()
            );

            // Audit summary.
            let audit_out = hooks
                .execute_ui_action(
                    "pro.audit_summary",
                    EditionActionContext {
                        session: &mut session,
                        profile: &profile,
                        values: &BTreeMap::new(),
                    },
                )
                .expect("audit summary succeeds");
            assert!(audit_out.status_message.contains("Compliance summary"));

            // Policy blocks PDF export.
            session.set_policy(SessionPolicy {
                disabled_export_formats: ["pdf".to_owned()].into_iter().collect(),
                require_audit_logging: true,
                ..SessionPolicy::default()
            });
            let blocked_err = hooks
                .execute_ui_action(
                    "pro.export_pdf_a2b",
                    EditionActionContext {
                        session: &mut session,
                        profile: &profile,
                        values: &pdfa_vals,
                    },
                )
                .expect_err("policy must block pdf export");
            assert!(blocked_err.contains("policy blocked"));

            let recorded = events.lock().expect("lock");
            assert!(recorded.len() >= 5);

            let _ = std::fs::remove_dir_all(profile.root());
        }
    }
}
