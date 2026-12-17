use super::{
    ACTION_AUDIT_SUMMARY, ACTION_EXPORT_PDF_A2B, ACTION_EXPORT_PDF_UA1, ACTION_PROTECT_AES256,
    ACTION_SIGN_X509, EditionActionCategory, EditionActionDescriptor, EditionActionField,
    EditionFieldKind, EditionSelectOption,
};

pub(super) fn descriptor_export_pdf_a2b() -> EditionActionDescriptor {
    EditionActionDescriptor {
        id: ACTION_EXPORT_PDF_A2B.to_owned(),
        label: "Export PDF/A-2b".to_owned(),
        description: "Validate and export the document as archival ISO 19005-2 PDF/A-2b."
            .to_owned(),
        category: EditionActionCategory::Export,
        submit_label: "Verify & Export PDF/A-2b".to_owned(),
        fields: vec![
            text_field(
                "title",
                "Document Title",
                "Optional PDF title override",
                false,
            ),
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

pub(super) fn descriptor_export_pdf_ua1() -> EditionActionDescriptor {
    EditionActionDescriptor {
        id: ACTION_EXPORT_PDF_UA1.to_owned(),
        label: "Export PDF/UA-1".to_owned(),
        description: "Validate and export the document as accessible tagged ISO 14289-1 PDF/UA-1."
            .to_owned(),
        category: EditionActionCategory::Export,
        submit_label: "Verify & Export PDF/UA-1".to_owned(),
        fields: vec![
            text_field(
                "title",
                "Document Title",
                "Required if missing from document",
                false,
            ),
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

pub(super) fn descriptor_protect_aes256() -> EditionActionDescriptor {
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
            checkbox_field(
                "formatting_restrictions",
                "Restrict formatting changes",
                false,
            ),
        ],
    }
}

pub(super) fn descriptor_sign_x509() -> EditionActionDescriptor {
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

pub(super) fn descriptor_audit_summary() -> EditionActionDescriptor {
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
